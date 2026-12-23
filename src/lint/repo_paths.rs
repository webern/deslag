//! `repo_paths`: a path written in a code span must be in the repo.
//!
//! A doc that names `src/tag/source.rs` sends its reader to a file that was renamed, deleted or
//! never written. This lint reads each code span of the prose that is one path, and fails the file
//! when the repo lacks the path and the directory it is in holds files of its kind.
//!
//! Most spans that look like a path are not about this repo, so the lint speaks only where the
//! repo gives it a reason to. In a repo that holds `src/tag/origin.rs`:
//!
//! | Code span                                   | Verdict                                    |
//! |---------------------------------------------|--------------------------------------------|
//! | `src/tag/origin.rs`, `src/tag/`             | passes: the tree has it                    |
//! | `src/tag/source.rs`, `src/tag/source.rs:43` | fails: `src/tag/` holds another `.rs` file |
//! | `src/Tag/origin.rs`                         | fails: the tree spells it `src/tag/`       |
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
//! docs write both. It passes a path that is there from either. It is silent on:
//!
//! - A path that is not **anchored**: the directory it is in does not hold a file with its
//!   extension. So `src/go/parser.go` is a path of another project, `docs/health.json` under a
//!   `docs/` of Markdown is what a program writes, and `src/tag.Reader` is a symbol. A path with
//!   no extension is never anchored. `docs/fix-typos` is as likely a git branch, and
//!   `docs/decisions/` may be a directory to come, which git does not hold while it is empty.
//! - Each missing path of a file that does not name one file the repo has. Such a file is likely
//!   about another repo, as a skill or a template for the reader's repo is. So a short file that
//!   names one path, which is missing, passes.
//! - A missing path that starts at a hidden directory, such as `.github/dependabot.yml`. Every
//!   repo has the same ones, so a guide or a skill that names it may mean the reader's repo.
//! - A missing path in a sentence that speaks of creating, as in "Create `src/tag/rules.rs`": the
//!   file is to come.
//! - A path that another directory of the repo holds. A doc of a package writes `scripts/run.sh`
//!   from the top of the package, wherever the doc is, and the root may have a `scripts/` too. So
//!   a file that moved and kept the end of its path, as from `src/a.rs` to `core/src/a.rs`, is not
//!   found.
//! - A path the walk would not list: one that git ignores, such as `target/release/deslag`, or one
//!   behind a symbolic link.
//! - A path that leaves the root, such as `../other/README.md`.
//! - A missing path that is a placeholder, such as `docs/NAME.md` or `docs/adr/ADR-NNN.md`.
//!
//! The lint does not name an edit. A path the repo lacks is wrong in the text or wrong in the repo,
//! and only a writer knows which.

use std::path::Path;

use crate::config::RepoPaths;
use crate::document::{BlockKind, Document, Location, PieceKind, Sentence, TokenKind};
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
    /// Whether its sentence speaks of creating something, so the file may be one to come.
    pub is_to_come: bool,
}

/// A path that a code span names and the repo lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// Where the span is, its backticks included.
    pub location: Location,
    /// The path as written, without the line number after it.
    pub path: String,
    /// The path as the repo spells it, when only the case of its letters differs.
    pub spelled: Option<String>,
}

impl Missing {
    /// What the report says of it.
    fn note(&self) -> String {
        let path = &self.path;
        match &self.spelled {
            Some(spelled) => {
                format!("{path} is in the wrong letter case; the repo spells it {spelled}")
            }
            None => format!("{path} does not exist; {}/ does", parent(path)),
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

/// Checks one file, read into `document`, which sits in `dir`, a directory of `tree` relative to the
/// root. A file with no settings is not checked.
pub fn check(
    document: &Document<'_>,
    tree: &Tree,
    dir: &str,
    settings: Option<&RepoPaths>,
) -> Option<Over> {
    let settings = settings?;
    let named = read(document);
    let is_about_tree = named.iter().any(|named| named.is_file(tree, dir));
    let missing: Vec<Missing> = named
        .into_iter()
        .filter_map(|named| named.find(tree, dir))
        .filter(|missing| is_about_tree || missing.spelled.is_some())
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
        for piece in document.pieces_of(block) {
            if piece.kind != PieceKind::Code {
                continue;
            }
            if let Some(path) = path_in(&piece.text) {
                named.push(Named {
                    location: document.locate(piece.range.clone()),
                    path: path.to_string(),
                    is_to_come: document
                        .sentences_of(block)
                        .iter()
                        .filter(|sentence| sentence.range.contains(&piece.range.start))
                        .any(|sentence| speaks_of_creating(document, sentence)),
                });
            }
        }
    }
    named
}

/// Whether a form of "create" is a word of `sentence`.
fn speaks_of_creating(document: &Document<'_>, sentence: &Sentence) -> bool {
    document.tokens[sentence.tokens.clone()]
        .iter()
        .any(|token| {
            token.kind == TokenKind::Word
                && ["create", "creates", "created", "creating"]
                    .iter()
                    .any(|form| token.text.eq_ignore_ascii_case(form))
        })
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
    /// Whether `tree` has a file at this path, as a file in `dir` writes it.
    fn is_file(&self, tree: &Tree, dir: &str) -> bool {
        ["", dir]
            .iter()
            .any(|from| tree.lookup(from, &self.path) == Answer::File)
    }

    /// What is wrong with this path in `tree` as a file in `dir` writes it, or `None` when it is
    /// there or the tree cannot say.
    fn find(self, tree: &Tree, dir: &str) -> Option<Missing> {
        let Named {
            location,
            path,
            is_to_come,
        } = self;
        let bare = path.trim_end_matches('/');
        let mut anchored = false;
        let mut spelled = None;
        for from in ["", dir] {
            match tree.lookup(from, &path) {
                Answer::File | Answer::Directory | Answer::Unlisted(_) => return None,
                Answer::WrongCase { spelled: found } => {
                    let slash = &path[bare.len()..];
                    spelled.get_or_insert_with(|| format!("{}{slash}", written_from(from, &found)));
                }
                Answer::Missing => anchored |= has_sibling(tree, from, &path),
                Answer::Outside => {}
            }
        }
        let is_hidden = without_dots(&path).starts_with('.');
        let fails =
            spelled.is_some() || (anchored && !is_hidden && !is_to_come && !is_placeholder(&path));
        (fails && !is_held_elsewhere(tree, without_dots(bare))).then_some(Missing {
            location,
            path,
            spelled,
        })
    }
}

/// Whether the directory that holds `path`, as a file in `from` writes it, holds a file of `tree`
/// with the same extension. A path without an extension, or with a `/` after it, does not have one.
fn has_sibling(tree: &Tree, from: &str, path: &str) -> bool {
    let path = path.strip_prefix("./").unwrap_or(path);
    let extension = Path::new(path).extension();
    extension.is_some()
        && !path.ends_with('/')
        && tree.files.iter().any(|file| {
            Path::new(&file.relative).extension() == extension
                && parent(&written_from(from, &file.relative)) == parent(path)
        })
}

/// Whether the last component of `path` stands for a name the reader fills in. The components
/// before it are directories of the repo, so none of them is a placeholder. It is one when:
///
/// - Its stem, up to the first dot, is capitals, digits and underscores alone, as in `NAME.md`. The
///   repo lacks the file, so this is not its `README.md`.
/// - A word of it is one letter repeated, as in `ADR-NNN.md` and `YYYY-MM-DD-title.md`, or a letter
///   that stands for a number, as in `v1.x.md` and `task-X.Y.md`.
/// - A word of it is `example`, `my` or `your`, as in `my-data.csv` and `Example.tsx`, or it starts
///   with `My`, as in `MyProvider.ts`.
fn is_placeholder(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().unwrap_or(name);
    let is_capitals = stem.contains(|c: char| c.is_ascii_uppercase())
        && stem
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    let is_template = |word: &str| match word.as_bytes() {
        [letter] => letter.is_ascii_uppercase() || matches!(letter, b'n' | b'x'),
        [first, rest @ ..] if first.is_ascii_alphabetic() => {
            rest.iter().all(|letter| letter == first)
                || ["example", "my", "your"]
                    .iter()
                    .any(|stand_in| word.eq_ignore_ascii_case(stand_in))
        }
        _ => false,
    };
    // The extension is no word of the name: `main.C` and `notes.mm` name files.
    let words = name.rsplit_once('.').map_or(name, |(words, _)| words);
    let is_my_type = stem
        .strip_prefix("My")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()));
    is_capitals || is_my_type || words.split(['-', '_', '.']).any(is_template)
}

/// Whether a directory of `tree` other than the root holds `path`: a path of the tree ends with it.
fn is_held_elsewhere(tree: &Tree, path: &str) -> bool {
    let (file, directory) = (format!("/{path}"), format!("/{path}/"));
    tree.files
        .iter()
        .any(|held| held.relative.ends_with(&file) || held.relative.contains(&directory))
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
    for the file. Each of these was renamed, moved, deleted or never written. Find out which: \
    search the repository for the file name, and the git history for where the file went. Then fix \
    the side that is wrong. Write the path the file has now, say what took its place, or restore \
    the file.\n\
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
