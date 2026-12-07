//! `table_width`: a Markdown table must not be wider than its limit.
//!
//! A table is read raw, as a person reads it in an editor. Its **width** is the longest line it is
//! written on, counted in characters of the file: the indent and the markers around it, such as a
//! quote's `>` or a doc comment's `///`, are part of the line, since an editor wraps the whole
//! line. Every line of the table counts, the line of dashes under the header included. A character
//! counts as one whatever room it takes on screen, as a report's columns count them.
//!
//! A file fails when a table is wider than `max_chars`, by default
//! [`TableWidth::DEFAULT_MAX_CHARS`]. The report lists each table that is too wide with its line
//! and width.

use std::ops::Range;

use crate::config::TableWidth;
use crate::document::{BlockKind, Document, Location};
use crate::lint::{Keep, Mark, MarkKind};

/// The line every report opens with.
pub const HEADING: &str = "ERROR: deslag detected a wide table!";

/// One table that is too wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Where it is.
    pub location: Location,
    /// The characters on its longest line.
    pub chars: usize,
    /// The line, counted from 1, that holds the most characters, the first of them on a tie.
    pub widest_line: usize,
}

impl Table {
    /// What the report says of it: its width, and where it is widest.
    fn note(&self) -> String {
        let at = if self.widest_line == self.location.line {
            String::new()
        } else {
            format!(", widest on line {}", self.widest_line)
        };
        format!("a table {} characters wide{at}", self.chars)
    }
}

/// A file with tables wider than its settings allow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    /// The tables that are too wide, in the order of the file.
    pub tables: Vec<Table>,
    /// The widest a table may be.
    pub max_chars: u64,
    /// The config's replacement for the default advice, if it has one for this file.
    pub message: Option<String>,
}

/// Checks one file, read into `document`. A file with no settings is not checked.
pub fn check(document: &Document<'_>, settings: Option<&TableWidth>) -> Option<Over> {
    let settings = settings?;
    let max_chars = settings.max_chars();
    let tables: Vec<Table> = measure(document)
        .into_iter()
        .filter(|table| table.chars as u64 > max_chars)
        .collect();
    if tables.is_empty() {
        return None;
    }
    Some(Over {
        tables,
        max_chars,
        message: settings.message.clone(),
    })
}

/// Measures every table of `document`, in the order of the file.
pub fn measure(document: &Document<'_>) -> Vec<Table> {
    let lines = document.line_ranges();
    let mut tables = Vec::new();
    for (block, _) in document.walk() {
        if block.kind != BlockKind::Table {
            continue;
        }
        let Some((chars, widest_line)) = widest(document, &lines, &block.range) else {
            continue;
        };
        tables.push(Table {
            location: document.locate(block.range.clone()),
            chars,
            widest_line,
        });
    }
    tables
}

/// The characters on the longest line of `lines` that `range` is written on, with that line,
/// counted from 1. `None` when `range` is on no line, which a table never is.
fn widest(
    document: &Document<'_>,
    lines: &[Range<usize>],
    range: &Range<usize>,
) -> Option<(usize, usize)> {
    // A line ends before its line break, so a range that ends where the next line starts is not on
    // the next line.
    let first = lines.partition_point(|line| line.end < range.start);
    lines[first..]
        .iter()
        .enumerate()
        .take_while(|(_, line)| line.start < range.end)
        .map(|(at, line)| (document.line_text(line).chars().count(), first + at + 1))
        // The widest, and the first of the widest on a tie.
        .min_by_key(|(chars, line)| (std::cmp::Reverse(*chars), *line))
}

/// The names a `message` may put in braces, which the report fills.
pub const PLACEHOLDERS: &[&str] = &["path", "max_chars"];

/// The report for one file with wide tables at `path`, with no trailing newline.
pub fn render(path: &str, over: &Over) -> String {
    let too_wide = match over.tables.len() {
        1 => format!("1 table wider than {} characters", over.max_chars),
        count => format!("{count} tables wider than {} characters", over.max_chars),
    };
    let advice = match &over.message {
        Some(message) => super::fill(message, PLACEHOLDERS, |name| match name {
            "path" => path.to_string(),
            "max_chars" => over.max_chars.to_string(),
            _ => unreachable!("{name} is not in PLACEHOLDERS"),
        }),
        None => DEFAULT_ADVICE.replace("{max_chars}", &over.max_chars.to_string()),
    };
    let listed: String = over
        .tables
        .iter()
        .map(|table| format!("\n  line {}: {}", table.location.line, table.note()))
        .collect();

    format!(
        "{HEADING}\n\
         \n\
         {path} has {too_wide}.\n\
         \n\
         {advice}\n\
         \n\
         The wide tables:{listed}"
    )
}

/// The places the report lists: each table that is too wide.
pub fn marks(over: &Over) -> Vec<Mark> {
    over.tables
        .iter()
        .map(|table| Mark {
            kind: MarkKind::Occurrence,
            location: table.location,
            note: table.note(),
        })
        .collect()
}

/// The part of `over` that `keep` keeps: each table, an occurrence, that it keeps.
pub fn retain(over: &Over, keep: &dyn Keep) -> Option<Over> {
    let tables: Vec<Table> = over
        .tables
        .iter()
        .filter(|table| keep.occurrence(&table.location))
        .cloned()
        .collect();
    (!tables.is_empty()).then(|| Over {
        tables,
        ..over.clone()
    })
}

/// The advice for a file with wide tables. `{max_chars}` is filled with the limit.
const DEFAULT_ADVICE: &str = "The user reads Markdown tables as raw text, and wants no line of a \
    table wider than {max_chars} characters, so that it reads without scrolling and the editor \
    does not wrap it. Count the whole line, its indent and any comment or quote markers included. \
    Narrow each of these tables: shorten what a cell says, drop a column the reader does not \
    need, or pad less. Text that cannot fit belongs in the prose: pull it out of the table and \
    write it in a sentence or a list before or after it, and leave the table the short form.\n\
    \n\
    Do not turn the table into HTML or a code block to get past this check, and do not change the \
    limit. Only a human can tell you to do that, and I am a linter, not a human.";

#[cfg(test)]
mod tests {
    use super::measure;
    use crate::document::Document;

    /// Characters are counted, not bytes: the cases of `tests/cases/table_width` are ASCII.
    #[test]
    fn width_counts_characters() {
        let source = "| é | ü |\n| - | - |\n";
        let tables = measure(&Document::markdown(source));
        assert_eq!(tables[0].chars, 9);
    }
}
