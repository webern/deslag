//! `profile`: what the sentences of each side ask of a reader, from [`deslag::profile`].
//!
//! Each file is read as deslag reads it, and the counts of its counted sentences are added up by
//! repository. A measure is a rate over those sums, so a repository weighs once however many files
//! it has. A repository with fewer than [`MIN_SENTENCES`] counted sentences on a side is left out
//! of that side: its rates are noise. The interval is the middle 95% of the ratio over
//! repositories drawn again with replacement.

use std::collections::BTreeMap;

use deslag::Document;
use deslag::ledger::Ledger;
use deslag::phrase::Phrases;
use deslag::profile::{Measures, Profile};
use serde::Serialize;

use crate::compare::{Comparison, Side, Sides};
use crate::load::Problem;
use crate::measure::{Corpus, Filters, Header};
use crate::stats::{REPLICATES, Rng, SEED, percentile};
use crate::table::{Table, fixed};
use crate::work::in_chunks;

/// The fewest counted sentences a repository needs on a side to be measured there.
pub const MIN_SENTENCES: usize = 8;

/// A rate over summed counts.
pub struct Rate {
    /// What it is called in a table.
    pub name: &'static str,
    /// `length`, `level` or `load`.
    pub family: &'static str,
    /// The rate of some sums.
    pub of: fn(&Measures) -> f64,
    /// How many decimals it is printed with.
    pub places: usize,
}

/// Every rate, in the order a table lists them.
pub const RATES: [Rate; 10] = [
    Rate {
        name: "words per sentence",
        family: "length",
        of: Measures::words_per_sentence,
        places: 1,
    },
    Rate {
        name: "particulars per 100 tokens",
        family: "level",
        of: Measures::particulars_per_100,
        places: 2,
    },
    Rate {
        name: "share of sentences with a particular",
        family: "level",
        of: Measures::share_with_particular,
        places: 3,
    },
    Rate {
        name: "share of sentences that are packed",
        family: "level",
        of: Measures::share_packed,
        places: 3,
    },
    Rate {
        name: "dropped terms per sentence",
        family: "load",
        of: Measures::dropped_terms_per_sentence,
        places: 2,
    },
    Rate {
        name: "new terms per sentence",
        family: "load",
        of: Measures::new_terms_per_sentence,
        places: 2,
    },
    Rate {
        name: "longest run per sentence",
        family: "load",
        of: Measures::run_per_sentence,
        places: 2,
    },
    Rate {
        name: "joints per sentence",
        family: "load",
        of: Measures::joints_per_sentence,
        places: 3,
    },
    Rate {
        name: "share of words that are function words",
        family: "load",
        of: Measures::function_share,
        places: 3,
    },
    Rate {
        name: "share of sentences that are stacked",
        family: "load",
        of: Measures::share_stacked,
        places: 3,
    },
];

/// One rate, on both sides.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The rate.
    pub measure: &'static str,
    /// `length`, `level` or `load`.
    pub family: &'static str,
    /// The mean over the focus side's repositories.
    pub focus: f64,
    /// The mean over the reference side's repositories.
    pub reference: f64,
    /// The focus mean over the reference mean.
    pub ratio: f64,
    /// The middle 95% of the ratio over the replicates.
    pub interval: [f64; 2],
    /// How many decimals the means are printed with.
    #[serde(skip)]
    places: usize,
}

/// What `profile` finds.
#[derive(Debug, Serialize)]
pub struct Profiled {
    /// What was measured.
    pub header: Header,
    /// What is compared with what.
    pub comparison: String,
    /// The repositories measured on the focus side, then on the reference side.
    pub repos: [usize; 2],
    /// The counted sentences on the focus side, then on the reference side.
    pub sentences: [usize; 2],
    /// Each rate.
    pub rows: Vec<Row>,
}

/// The counts of `text`, read as deslag reads Markdown, summed over the counted sentences that
/// `keep` keeps, each given as its bytes in `text`.
pub fn measure(text: &str, keep: impl Fn(&std::ops::Range<usize>) -> bool) -> Measures {
    let document = Document::markdown(text);
    let phrases = Phrases::of(&document);
    let ledger = Ledger::of(&document, &phrases);
    let profile = Profile::of(&document, &phrases, &ledger);
    let mut sum = Measures::default();
    for (at, sentence) in document.sentences.iter().enumerate() {
        if profile.counted[at] && keep(&sentence.range) {
            sum += profile.sentences[at];
        }
    }
    sum
}

/// The summed counts of each repository of `side` that has enough counted sentences, in the order
/// of [`Side::repos`].
fn by_repo(corpus: &Corpus, side: &Side<'_>) -> Result<Vec<Measures>, Problem> {
    let totals = in_chunks(&side.docs, 16, |docs| {
        docs.iter()
            .map(|doc| Ok(measure(&corpus.text_of(doc)?, |_| true)))
            .collect::<Result<Vec<Measures>, Problem>>()
    });
    let mut sums: BTreeMap<usize, Measures> = BTreeMap::new();
    let mut at = 0;
    for chunk in totals {
        for total in chunk? {
            *sums.entry(side.repo_of[at]).or_default() += total;
            at += 1;
        }
    }
    Ok(sums
        .into_values()
        .filter(|sum| sum.sentences >= MIN_SENTENCES)
        .collect())
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

/// Runs `profile`.
pub fn profile(corpus: &Corpus, filters: &Filters, sides: &Sides) -> Result<Profiled, Problem> {
    let comparison = Comparison::new(corpus, filters, sides)?;
    let measured = [
        by_repo(corpus, &comparison.sides[0])?,
        by_repo(corpus, &comparison.sides[1])?,
    ];
    for (side, name) in measured.iter().zip(["focus", "reference"]) {
        if side.is_empty() {
            return Err(Problem(format!(
                "no repository of the {name} side has {MIN_SENTENCES} counted sentences"
            )));
        }
    }
    // The repositories each replicate draws, the same for every rate.
    let mut rng = Rng::new(SEED);
    let draws: Vec<[Vec<usize>; 2]> = (0..REPLICATES)
        .map(|_| {
            [0, 1].map(|at| {
                let repos = measured[at].len();
                (0..repos).map(|_| rng.below(repos)).collect()
            })
        })
        .collect();
    let rows = RATES
        .iter()
        .map(|rate| {
            let values = [0, 1].map(|at| measured[at].iter().map(rate.of).collect::<Vec<f64>>());
            let (focus, reference) = (mean(&values[0]), mean(&values[1]));
            let over = |focus: f64, reference: f64| {
                if reference == 0.0 {
                    f64::NAN
                } else {
                    focus / reference
                }
            };
            let mut ratios: Vec<f64> = draws
                .iter()
                .map(|drawn| {
                    let [focus, reference] = [0, 1].map(|at| {
                        let picked: Vec<f64> =
                            drawn[at].iter().map(|repo| values[at][*repo]).collect();
                        mean(&picked)
                    });
                    over(focus, reference)
                })
                .filter(|ratio| ratio.is_finite())
                .collect();
            ratios.sort_by(f64::total_cmp);
            Row {
                measure: rate.name,
                family: rate.family,
                focus,
                reference,
                ratio: over(focus, reference),
                interval: [percentile(&ratios, 0.025), percentile(&ratios, 0.975)],
                places: rate.places,
            }
        })
        .collect();
    Ok(Profiled {
        header: Header::new("profile", corpus, filters),
        comparison: comparison.title,
        repos: [measured[0].len(), measured[1].len()],
        sentences: [0, 1].map(|at| measured[at].iter().map(|sum| sum.sentences).sum()),
        rows,
    })
}

/// The rates of some files outside the corpus, one row each.
#[derive(Debug, Serialize)]
pub struct Measured {
    /// Each file, as given, with its counted sentences and each of [`RATES`] in order.
    pub files: Vec<(String, usize, Vec<f64>)>,
}

/// Measures the Markdown files at `paths`.
pub fn measured(paths: &[std::path::PathBuf]) -> Result<Measured, Problem> {
    let files = paths
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path)
                .map_err(|error| Problem(format!("{}: {error}", path.display())))?;
            let sum = measure(&text, |_| true);
            let rates = RATES.iter().map(|rate| (rate.of)(&sum)).collect();
            Ok((path.display().to_string(), sum.sentences, rates))
        })
        .collect::<Result<_, Problem>>()?;
    Ok(Measured { files })
}

impl Measured {
    /// A row for each rate and a column for each file, so that many rates fit a terminal.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (at, (path, _, _)) in self.files.iter().enumerate() {
            out.push_str(&format!("{}: {path}\n", at + 1));
        }
        let numbers: Vec<String> = (1..=self.files.len()).map(|at| at.to_string()).collect();
        let mut header = vec!["measure", "family"];
        header.extend(numbers.iter().map(String::as_str));
        let mut table = Table::new("rates over each file's counted sentences", &header);
        let mut sentences = vec!["counted sentences".to_string(), "-".to_string()];
        sentences.extend(self.files.iter().map(|(_, count, _)| count.to_string()));
        table.row(sentences);
        for (at, rate) in RATES.iter().enumerate() {
            let mut cells = vec![rate.name.to_string(), rate.family.to_string()];
            cells.extend(
                self.files
                    .iter()
                    .map(|(_, _, rates)| fixed(rates[at], rate.places)),
            );
            table.row(cells);
        }
        out + &table.render()
    }
}

impl Profiled {
    /// The rates as a table.
    pub fn table(&self) -> Table {
        let mut table = Table::new(
            "rates over each repository's counted sentences, each repository weighing once",
            &[
                "measure",
                "family",
                "focus",
                "reference",
                "ratio",
                "95% low",
                "95% high",
            ],
        );
        for row in &self.rows {
            table.row(vec![
                row.measure.to_string(),
                row.family.to_string(),
                fixed(row.focus, row.places),
                fixed(row.reference, row.places),
                fixed(row.ratio, 2),
                fixed(row.interval[0], 2),
                fixed(row.interval[1], 2),
            ]);
        }
        table
    }

    /// The header, the sides and the table.
    pub fn render(&self) -> String {
        format!(
            "{}{}\nfocus: {} repositories, {} sentences; reference: {} repositories, {} sentences\n{}",
            self.header.render(),
            self.comparison,
            self.repos[0],
            self.sentences[0],
            self.repos[1],
            self.sentences[1],
            self.table().render()
        )
    }
}
