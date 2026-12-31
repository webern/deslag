//! `rated`: how each measure of [`deslag::profile`] moves with what readers said of a paragraph.
//!
//! `tools/corpus/rated.tsv` lists paragraphs of the corpus tree, each with three readers' ratings
//! of the effort it takes to read and of the level it is written at. The command measures each
//! paragraph in its file, so a term its file introduced earlier is not new in it, and prints the
//! rank correlation of every rate with the mean rating. A measure that does not move with the
//! ratings is not evidence of what the ratings name, however far it separates the labels.

use std::path::Path;

use deslag::profile::Measures;
use serde::Serialize;

use crate::load::Problem;
use crate::profile::{RATES, measure};
use crate::stats::spearman;
use crate::table::{Table, fixed};

/// The ratings, under the repository's root.
pub const RATINGS: &str = "tools/corpus/rated.tsv";

/// The corpus tree, under the repository's root.
const TREE: &str = "tests/corpus";

/// One rated paragraph.
struct Paragraph {
    /// Whether its file is one of the `llm` files.
    llm: bool,
    /// The mean of the readers' effort ratings.
    effort: f64,
    /// The mean of their level ratings.
    level: f64,
    /// Its counts.
    measures: Measures,
}

/// One rate against the ratings.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The rate.
    pub measure: &'static str,
    /// `length`, `level` or `load`.
    pub family: &'static str,
    /// Its rank correlation with effort over every paragraph, the human ones, then the llm ones.
    pub effort: [f64; 3],
    /// Its rank correlation with level, likewise.
    pub level: [f64; 3],
}

/// What `rated` finds.
#[derive(Debug, Serialize)]
pub struct Rated {
    /// The rated paragraphs: all, the human ones, the llm ones.
    pub paragraphs: [usize; 3],
    /// The mean effort of each of those.
    pub effort: [f64; 3],
    /// The mean level of each of those.
    pub level: [f64; 3],
    /// Each rate.
    pub rows: Vec<Row>,
}

/// The mean of a cell such as `2,3,3`.
fn mean_of(cell: &str, line: usize) -> Result<f64, Problem> {
    let ratings = cell
        .split(',')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<f64>, _>>()
        .map_err(|error| Problem(format!("{RATINGS}:{line}: {cell}: {error}")))?;
    Ok(ratings.iter().sum::<f64>() / ratings.len() as f64)
}

/// Reads the rated paragraphs under `root`, the deslag repository, and measures each.
fn paragraphs(root: &Path) -> Result<Vec<Paragraph>, Problem> {
    let path = root.join(RATINGS);
    let table = std::fs::read_to_string(&path)
        .map_err(|error| Problem(format!("{}: {error}", path.display())))?;
    let mut found = Vec::new();
    for (at, row) in table.lines().enumerate() {
        let line = at + 1;
        if row.starts_with('#') || row.starts_with("path\t") || row.is_empty() {
            continue;
        }
        let cells: Vec<&str> = row.split('\t').collect();
        let [file, start, end, effort, level, _mixed] = cells[..] else {
            return Err(Problem(format!("{RATINGS}:{line}: expected 6 cells")));
        };
        let number = |cell: &str| {
            cell.parse::<usize>()
                .map_err(|error| Problem(format!("{RATINGS}:{line}: {cell}: {error}")))
        };
        let (start, end) = (number(start)?, number(end)?);
        let fixture = root.join(TREE).join(file);
        let text = std::fs::read(&fixture)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|error| Problem(format!("{}: {error}", fixture.display())))?;
        let measures = measure(&text, |range| start <= range.start && range.end <= end);
        if measures.sentences == 0 {
            return Err(Problem(format!(
                "{RATINGS}:{line}: no counted sentence in bytes {start} to {end} of {file}"
            )));
        }
        found.push(Paragraph {
            llm: file.starts_with("llm/"),
            effort: mean_of(effort, line)?,
            level: mean_of(level, line)?,
            measures,
        });
    }
    Ok(found)
}

/// Runs `rated` in the deslag repository at `root`.
pub fn rated(root: &Path) -> Result<Rated, Problem> {
    let paragraphs = paragraphs(root)?;
    let groups: [Vec<&Paragraph>; 3] = [
        paragraphs.iter().collect(),
        paragraphs
            .iter()
            .filter(|paragraph| !paragraph.llm)
            .collect(),
        paragraphs
            .iter()
            .filter(|paragraph| paragraph.llm)
            .collect(),
    ];
    let mean = |group: &[&Paragraph], of: fn(&Paragraph) -> f64| {
        group.iter().map(|paragraph| of(paragraph)).sum::<f64>() / group.len().max(1) as f64
    };
    let rows = RATES
        .iter()
        .map(|rate| {
            let against = |of: fn(&Paragraph) -> f64| {
                [0, 1, 2].map(|at| {
                    let rates: Vec<f64> = groups[at]
                        .iter()
                        .map(|paragraph| (rate.of)(&paragraph.measures))
                        .collect();
                    let ratings: Vec<f64> =
                        groups[at].iter().map(|paragraph| of(paragraph)).collect();
                    spearman(&rates, &ratings)
                })
            };
            Row {
                measure: rate.name,
                family: rate.family,
                effort: against(|paragraph| paragraph.effort),
                level: against(|paragraph| paragraph.level),
            }
        })
        .collect();
    Ok(Rated {
        paragraphs: [0, 1, 2].map(|at| groups[at].len()),
        effort: [0, 1, 2].map(|at| mean(&groups[at], |paragraph| paragraph.effort)),
        level: [0, 1, 2].map(|at| mean(&groups[at], |paragraph| paragraph.level)),
        rows,
    })
}

impl Rated {
    /// The correlations as a table.
    pub fn table(&self) -> Table {
        let mut table = Table::new(
            "rank correlation of each rate with the mean rating of a paragraph",
            &[
                "measure",
                "family",
                "effort",
                "effort, human",
                "effort, llm",
                "level",
                "level, human",
                "level, llm",
            ],
        );
        for row in &self.rows {
            let mut cells = vec![row.measure.to_string(), row.family.to_string()];
            cells.extend(row.effort.iter().chain(&row.level).map(|r| fixed(*r, 2)));
            table.row(cells);
        }
        table
    }

    /// The paragraphs, their mean ratings and the table.
    pub fn render(&self) -> String {
        let mut out = format!("deslag-corpus rated: {RATINGS}\n");
        for (at, name) in ["all", "human", "llm"].iter().enumerate() {
            out.push_str(&format!(
                "{name}: {} paragraphs, mean effort {}, mean level {}\n",
                self.paragraphs[at],
                fixed(self.effort[at], 2),
                fixed(self.level[at], 2)
            ));
        }
        out + &self.table().render()
    }
}
