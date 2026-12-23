//! `repo_paths`: a path written in a code span must be in the repo.
//!
//! A doc that names `src/tag/source.rs` sends its reader to a file that has since moved or gone.
//! This lint reads each code span of the prose that is one path, and fails the file when the path
//! was in the repo while the file was, and a commit removed it. In a repo that holds
//! `src/tag/origin.rs`, where a commit renamed `src/tag/source.rs`:
//!
//! | Code span                                   | Verdict                              |
//! |---------------------------------------------|--------------------------------------|
//! | `src/tag/origin.rs`, `src/tag/`             | passes: the tree has it              |
//! | `src/tag/source.rs`, `src/tag/source.rs:43` | fails: a commit renamed it           |
//! | `src/tag/target.rs`                         | passes: git never held it            |
//! | `src/Tag/origin.rs`                         | fails: the tree spells it `src/tag/` |
//!
//! [`read`] finds the spans that are one path, and needs only the document. It leaves out:
//!
//! - A code block, whose commands often make the paths they name, and the comments in one.
//! - A name alone, such as `origin.rs` or `docs/`: prose names a file by its last part, and a
//!   directory from wherever the paragraph is about.
//! - A path that is not relative, such as `/etc/hosts`, `~/.config/x` or `https://a.b/c`.
//! - Text with a character that paths in prose rarely hold, such as `src/*.rs`, `src/<name>.rs`,
//!   `$HOME/x` or `cat src/a.rs`: it is a pattern, a template or a command.
//!
//! [`check`] looks each up in the [`Tree`], from the root and from the directory of the file, since
//! docs write both. It passes a path that is there from either. A path in the wrong letter case
//! fails without the history. For any other it asks the [`History`], and is silent on:
//!
//! - A path that git never held, such as `src/go/parser.go` of another project, `docs/adr/NNN.md`
//!   that a reader fills in, or a file that a program writes or a plan has yet to make.
//! - A path that was removed before the file that names it was added. The writer did not have the
//!   path either, so it is the reader's repo or a package they mean: a template for a web site
//!   names `pages/index.tsx`, which this repo once had at its root too.
//! - A path in a sentence or a table row that says why it is not there: a word such as "removed",
//!   "missing" or "generated", as in "`src/old.rs` was removed in 2.0". This holds for the wrong
//!   letter case too.
//! - A path that starts at a hidden directory, such as `.github/dependabot.yml`. Every repo has the
//!   same ones, so a guide or a skill that names it may mean the reader's repo.
//! - A path the walk would not list: one that git ignores, such as `target/release/deslag`, or one
//!   behind a symbolic link.
//! - A path that leaves the root, such as `../other/README.md`.
//!
//! Without the whole history, as outside a git repository or in a shallow clone, the lint reports
//! the wrong case alone, and the run warns once. A path that is still in HEAD and gone from the
//! working tree counts as removed.
//!
//! The lint does not name an edit. A path the repo lacks is wrong in the text or wrong in the repo,
//! and only a writer knows which.

use crate::change::{History, Removal};
use crate::config::RepoPaths;
use crate::document::{BlockKind, Document, Location, PieceKind, Token, TokenKind};
use crate::glob::{Answer, Tree, parent, written_from};
use crate::lint::{Keep, Mark, MarkKind};

/// The line every report opens with.
pub const HEADING: &str = "ERROR: deslag detected a path the repository does not have!";

/// The most bytes a span may hold and be read as a path. The tree answers `Missing` for a path too
/// long to look up, which does not say that the repo lacks it.
const MAX_BYTES: usize = 1024;

/// A code span that is one relative path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// Where the span is, its backticks included.
    pub location: Location,
    /// The path as written, without the line number after it.
    pub path: String,
    /// Whether its sentence, or the row of its table, has a word that says why a path is not there.
    pub is_explained: bool,
}

/// A path that a code span names and the repo lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// Where the span is, its backticks included.
    pub location: Location,
    /// The path as written, without the line number after it.
    pub path: String,
    /// What became of it.
    pub fate: Fate,
}

/// Why the repo lacks a path that a file names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// The repo has it in another letter case.
    WrongCase {
        /// How the repo spells it.
        spelled: String,
    },
    /// It was in the repo and was removed.
    Removed(Removal),
}

impl Missing {
    /// What the report says of it.
    fn note(&self) -> String {
        let path = &self.path;
        let removal = match &self.fate {
            Fate::WrongCase { spelled } => {
                return format!("{path} is in the wrong letter case; the repo spells it {spelled}");
            }
            Fate::Removed(removal) => removal,
        };
        let when = match &removal.commit {
            Some(commit) => format!("in commit {} on {}", commit.hash, commit.date),
            None => "since the last commit".to_string(),
        };
        match &removal.moved_to {
            Some(new) => format!("{path} was moved {when}, and is now {new}"),
            None => format!("{path} was removed {when}"),
        }
    }
}

/// A file that names paths the repo lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    /// The paths, in the order of the file.
    pub missing: Vec<Missing>,
    /// The config's replacement for the default advice, if it has one for this file.
    pub message: Option<String>,
}

/// Checks one file, read into `document`, which is at `relative` in `tree`. `history` is asked only
/// about a path that is not there. A file with no settings is not checked.
pub fn check(
    document: &Document<'_>,
    tree: &Tree,
    history: &History,
    relative: &str,
    settings: Option<&RepoPaths>,
) -> Option<Over> {
    let settings = settings?;
    let missing: Vec<Missing> = read(document)
        .into_iter()
        .filter_map(|named| named.find(tree, history, relative))
        .collect();
    (!missing.is_empty()).then(|| Over {
        missing,
        message: settings.message.clone(),
    })
}

/// Every code span in the prose of `document` that is one relative path, in the order of the file.
pub fn read(document: &Document<'_>) -> Vec<Named> {
    let mut named = Vec::new();
    for (block, ancestors) in document.walk() {
        // The comments of a fence are read as prose, and are still in a code block.
        if ancestors
            .iter()
            .any(|ancestor| matches!(ancestor.kind, BlockKind::Code { .. }))
        {
            continue;
        }
        let row = ancestors
            .iter()
            .find(|ancestor| ancestor.kind == BlockKind::TableRow);
        for piece in document.pieces_of(block) {
            if piece.kind != PieceKind::Code {
                continue;
            }
            let Some(path) = path_in(&piece.text) else {
                continue;
            };
            let said = match row {
                Some(row) => document.tokens_in(row.range.clone()),
                None => document
                    .sentences_of(block)
                    .iter()
                    .find(|sentence| sentence.range.contains(&piece.range.start))
                    .map_or(&[][..], |sentence| {
                        &document.tokens[sentence.tokens.clone()]
                    }),
            };
            named.push(Named {
                location: document.locate(piece.range.clone()),
                path: path.to_string(),
                is_explained: said.iter().any(explains_absence),
            });
        }
    }
    named
}

/// The words that tell a reader why a path is not there: it left, or a program writes it.
const ABSENT: &[&str] = &[
    "removed",
    "deleted",
    "moved",
    "renamed",
    "replaced",
    "retired",
    "former",
    "formerly",
    "previously",
    "legacy",
    "obsolete",
    "old",
    "gone",
    "missing",
    "exist",
    "exists",
    "existed",
    "generate",
    "generates",
    "generated",
];

/// Whether `token` is one of the words of [`ABSENT`].
fn explains_absence(token: &Token<'_>) -> bool {
    token.kind == TokenKind::Word
        && ABSENT
            .iter()
            .any(|word| token.text.eq_ignore_ascii_case(word))
}

/// The path that `span`, the text of a code span, is, without a line number after it, or `None`
/// when it is not one relative path of two components or more. The dots that lead it, as in
/// `../a/b.rs`, are not among the two.
fn path_in(span: &str) -> Option<&str> {
    let path = without_line(span.trim());
    let rest = without_dots(path);
    let components: Vec<&str> = rest.strip_suffix('/').unwrap_or(rest).split('/').collect();
    let is_name = |component: &str| {
        component.contains(|c: char| c != '.')
            && component
                .chars()
                .all(|c| c.is_alphanumeric() || "._-+@".contains(c))
    };
    (span.len() <= MAX_BYTES && components.len() >= 2 && components.iter().copied().all(is_name))
        .then_some(path)
}

/// `path` without each `./` and `../` that leads it.
fn without_dots(path: &str) -> &str {
    let mut rest = path;
    while let Some(after) = rest.strip_prefix("./").or_else(|| rest.strip_prefix("../")) {
        rest = after;
    }
    rest
}

/// `path` without the line, the line and column, or the range of lines that ends it, as in
/// `src/a.rs:43`, `src/a.rs:43:7` and `src/a.rs:43-50`.
fn without_line(path: &str) -> &str {
    let Some((bare, lines)) = path.split_once(':') else {
        return path;
    };
    let is_number = |number: &str| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    match lines.split([':', '-']).all(is_number) {
        true => bare,
        false => path,
    }
}

impl Named {
    /// What is wrong with this path in `tree` as the file at `relative` writes it, or `None` when
    /// it is there, or when neither the tree nor `history` says it was.
    fn find(self, tree: &Tree, history: &History, relative: &str) -> Option<Missing> {
        let Named {
            location,
            path,
            is_explained,
        } = self;
        let bare = path.trim_end_matches('/');
        let slash = &path[bare.len()..];
        let mut spelled = None;
        let mut asked = Vec::new();
        for from in ["", parent(relative)] {
            match tree.lookup(from, &path) {
                Answer::File | Answer::Directory | Answer::Unlisted(_) => return None,
                Answer::WrongCase { spelled: found } => {
                    spelled.get_or_insert_with(|| format!("{}{slash}", written_from(from, &found)));
                }
                Answer::Missing => asked.push(from),
                Answer::Outside => {}
            }
        }
        if is_explained {
            return None;
        }
        if let Some(spelled) = spelled {
            return Some(Missing {
                location,
                path,
                fate: Fate::WrongCase { spelled },
            });
        }
        if without_dots(&path).starts_with('.') {
            return None;
        }
        let removal = asked.into_iter().find_map(|from| {
            let removal = history.removal(&joined(from, bare)?, relative)?;
            let moved_to = removal
                .moved_to
                .filter(|new| matches!(tree.lookup("", new), Answer::File | Answer::Directory))
                .map(|new| format!("{}{slash}", written_from(from, &new)));
            Some(Removal {
                moved_to,
                ..removal
            })
        })?;
        Some(Missing {
            location,
            path,
            fate: Fate::Removed(removal),
        })
    }
}

/// The path from the root that `path` is, as a file in `from` writes it, or `None` when it leaves
/// the root.
fn joined(from: &str, path: &str) -> Option<String> {
    let mut components: Vec<&str> = Vec::new();
    for component in from.split('/').chain(path.split('/')) {
        match component {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            name => components.push(name),
        }
    }
    Some(components.join("/"))
}

/// The names a `message` may put in braces, which the report fills.
pub const PLACEHOLDERS: &[&str] = &["path"];

/// The report for one file at `path` that names paths the repo lacks, with no trailing newline.
pub fn render(path: &str, over: &Over) -> String {
    let count = match over.missing.len() {
        1 => "1 path".to_string(),
        count => format!("{count} paths"),
    };
    let advice = match &over.message {
        Some(message) => super::fill(message, PLACEHOLDERS, |_| path.to_string()),
        None => DEFAULT_ADVICE.to_string(),
    };
    let listed: String = over
        .missing
        .iter()
        .map(|missing| format!("\n  line {}: {}", missing.location.line, missing.note()))
        .collect();

    format!(
        "{HEADING}\n\
         \n\
         {path} names {count} that the repository does not have.\n\
         \n\
         {advice}\n\
         \n\
         The paths:{listed}"
    )
}

/// The places the report lists: each code span that names a path the repo lacks.
pub fn marks(over: &Over) -> Vec<Mark> {
    over.missing
        .iter()
        .map(|missing| Mark {
            kind: MarkKind::Occurrence,
            location: missing.location,
            note: missing.note(),
        })
        .collect()
}

/// The part of `over` that `keep` keeps: each path, an occurrence, that it keeps.
pub fn retain(over: &Over, keep: &dyn Keep) -> Option<Over> {
    let missing: Vec<Missing> = over
        .missing
        .iter()
        .filter(|missing| keep.occurrence(&missing.location))
        .cloned()
        .collect();
    (!missing.is_empty()).then(|| Over {
        missing,
        ..over.clone()
    })
}

/// The advice for a file that names paths the repo lacks.
const DEFAULT_ADVICE: &str = "A reader follows a path in a code span, and an agent goes looking \
    for the file. The repository had each path below, or spells it another way, and the text was \
    not updated. Where a commit is named, read it to learn what took the place of the path. Then \
    fix the side that is wrong: write the path the file has now, say what does its work now, or \
    restore the file.\n\
    \n\
    Do not take a path out of its code span, or cut it short, to get past this check.";

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, path_in};

    #[test]
    fn a_span_too_long_to_look_up_is_not_a_path() {
        let long = format!("docs/{}.md", "a/".repeat(MAX_BYTES));
        assert_eq!(path_in(&long), None);
        assert_eq!(path_in("docs/a.md:4"), Some("docs/a.md"));
    }
}
