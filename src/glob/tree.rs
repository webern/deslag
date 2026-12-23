//! The tree: what a walk found, kept for the lints to ask whether a path is in the repo.
//!
//! [`Tree::lookup`] answers from the walk, not from the disk, so the answer is the one that every
//! checkout of the same commit gets. A disk that folds case finds `SRC/lib.rs` where the file is
//! `src/lib.rs`, and a build directory is on disk only where it has been built. The tree compares
//! spelling exactly, and it asks the ignore rules about a path whether or not the path exists.
//!
//! | Answer      | When                                                                          |
//! |-------------|-------------------------------------------------------------------------------|
//! | `File`      | the walk lists a file of this spelling                                        |
//! | `Directory` | the walk lists a file under a directory of this spelling                      |
//! | `Unlisted`  | the walk would not list it, for one of the reasons of [`Unlisted`]            |
//! | `WrongCase` | the path would have one of the answers above if its letters changed case      |
//! | `Missing`   | the other answers do not fit                                                  |
//! | `Outside`   | the path leaves the root, where the walk does not look                        |
//!
//! The ignore rules are those the walk applied, so where the root is below the top of the git
//! repository, a `.gitignore` above the root does not count.
//!
//! A directory that is empty, or holds only files the walk does not list, is `Missing`: git does
//! not hold one, so another checkout lacks it.
//!
//! Two names that differ only in how Unicode composes a letter are one spelling. macOS can hand
//! back `e` and a combining accent for a name that git holds as one `é`.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ignore::IncrementalIgnore;
use unicode_normalization::UnicodeNormalization;

use super::walk::GIT_DIR;
use super::{RepoFile, Skipped};

/// The most links a lookup follows, so that a ring of links ends.
const MAX_LINKS: usize = 40;

/// What a walk found under a root. The default is the tree of a caller that did not walk: it
/// is empty and does not have ignore rules.
#[derive(Debug, Default)]
pub struct Tree {
    /// Every regular file under the root that is not ignored, sorted by relative path.
    pub files: Vec<RepoFile>,
    /// Each directory under the root that could not be read, in the order the walk met them.
    pub skipped: Vec<Skipped>,
    /// The directory the walk began in.
    pub(super) root: PathBuf,
    /// Each directory that the walk entered, whatever it holds. The root is the empty path.
    pub(super) entered: HashSet<String>,
    /// Each symbolic link that is not ignored. The walk does not follow one.
    pub(super) links: HashSet<String>,
    /// The ignore rules the walk applied.
    pub(super) rules: Option<Mutex<IncrementalIgnore>>,
    /// Each path of the tree under its [`fold`], sorted. Built the first time a path is not found.
    pub(super) folded: OnceLock<Vec<(String, String)>>,
}

/// What a [`Tree`] says of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It is a file of the repo.
    File,
    /// It is a directory that holds a file of the repo.
    Directory,
    /// It is not in the repo as written, and is with its letters in another case.
    WrongCase {
        /// The path from the root, as the repo spells it.
        spelled: String,
    },
    /// The walk would not list it, so the tree cannot say whether it exists.
    Unlisted(Unlisted),
    /// It is not in the repo.
    Missing,
    /// It leaves the root.
    Outside,
}

/// Why a walk would not list a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlisted {
    /// The ignore rules cover it or a directory it is in, or it is git's directory.
    Ignored,
    /// It is a symbolic link, or is reached through one, and the link leads somewhere.
    Link {
        /// Whether it leads to a directory.
        directory: bool,
    },
    /// It is, or is in, a directory that could not be read.
    Unreadable,
}

impl Tree {
    /// Whether the walk listed a file at `path`, relative to the root and spelled exactly.
    pub fn has_file(&self, path: &str) -> bool {
        self.files
            .binary_search_by(|file| file.relative.as_str().cmp(path))
            .is_ok()
    }

    /// What the tree says of `path` as a file in `dir` writes it. `dir` is relative to the root,
    /// and empty for the root. Both are `/`-separated. A `/` that ends `path` says that it is meant
    /// as a directory, which some ignore rules ask; the answer for a file is `File` all the same.
    ///
    /// A `..` takes off the component before it, even where that component is a link.
    pub fn lookup(&self, dir: &str, path: &str) -> Answer {
        if path.starts_with('/') {
            return Answer::Outside;
        }
        match resolve(dir, path) {
            Some(resolved) => self.find(&resolved, path.ends_with('/'), 0),
            None => Answer::Outside,
        }
    }

    /// The answer for `path`, relative to the root and free of `.` and `..`, once `hops` links have
    /// been followed. `slash` says that it was written with a `/` after it.
    fn find(&self, path: &str, slash: bool, hops: usize) -> Answer {
        if self.has_file(path) {
            return Answer::File;
        }
        if self.has_directory(path) {
            return Answer::Directory;
        }
        if path.split('/').any(|name| name == GIT_DIR) {
            return Answer::Unlisted(Unlisted::Ignored);
        }
        for prefix in prefixes(path) {
            if self.links.contains(prefix) {
                return self.follow(prefix, &path[prefix.len()..], slash, hops);
            }
            if self.skipped.iter().any(|skipped| skipped.path == prefix) {
                return Answer::Unlisted(Unlisted::Unreadable);
            }
        }
        if self.is_ignored(path, slash) {
            return Answer::Unlisted(Unlisted::Ignored);
        }
        self.respell(path, slash, hops)
    }

    /// Whether the walk listed a file under `path`. The root is a directory even when it is empty.
    fn has_directory(&self, path: &str) -> bool {
        if path.is_empty() {
            return true;
        }
        let under = format!("{path}/");
        let first = self
            .files
            .partition_point(|file| file.relative.as_str() < under.as_str());
        self.files
            .get(first)
            .is_some_and(|file| file.relative.starts_with(&under))
    }

    /// Whether the ignore rules cover `path` or a directory it is in. A path that is not on disk
    /// may be meant as a file or as a directory, so without a `slash` a rule for either covers it.
    fn is_ignored(&self, path: &str, slash: bool) -> bool {
        let Some(rules) = &self.rules else {
            return false;
        };
        let Some(unentered) = prefixes(path).find(|prefix| !self.entered.contains(*prefix)) else {
            return false;
        };
        let mut rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
        if unentered != path {
            if rules.matched(unentered, true).is_ignore() {
                return true;
            }
            // Past a directory in the wrong case, a disk that folds case would read the ignore
            // files of the right one, and another disk would not.
            if !self.spellings(unentered).is_empty() {
                return false;
            }
        }
        rules.matched(path, true).is_ignore() || (!slash && rules.matched(path, false).is_ignore())
    }

    /// The answer for `path`, which starts with `link`, a link of the tree, and goes on with
    /// `rest`, empty or from its `/`. A link to a path under the root is looked up there, so that
    /// one leading to a missing file or to a wrong case is told from one that is sound.
    fn follow(&self, link: &str, rest: &str, slash: bool, hops: usize) -> Answer {
        let on_disk = self.root.join(link);
        let Ok(target) = fs::read_link(&on_disk) else {
            return Answer::Missing;
        };
        if hops == MAX_LINKS {
            return Answer::Missing;
        }
        let Some(target) = self.under_root(link, &target) else {
            let whole = match rest.strip_prefix('/') {
                Some(rest) => on_disk.join(rest),
                None => on_disk,
            };
            return match fs::metadata(whole) {
                Ok(found) => Answer::Unlisted(Unlisted::Link {
                    directory: found.is_dir(),
                }),
                Err(_) => Answer::Missing,
            };
        };
        let path = match target.is_empty() {
            true => rest.trim_start_matches('/').to_string(),
            false => format!("{target}{rest}"),
        };
        match self.find(&path, slash, hops + 1) {
            Answer::File => Answer::Unlisted(Unlisted::Link { directory: false }),
            Answer::Directory => Answer::Unlisted(Unlisted::Link { directory: true }),
            // Where the link itself has the wrong case, it leads nowhere on a disk that is exact.
            Answer::WrongCase { spelled } => match spelled.strip_prefix(&target) {
                Some(rest) => Answer::WrongCase {
                    spelled: format!("{link}/{}", rest.trim_start_matches('/')),
                },
                None => Answer::Missing,
            },
            answer => answer,
        }
    }

    /// Where `target`, as the link at `link` holds it, is under the root, or `None` when it is not.
    fn under_root(&self, link: &str, target: &Path) -> Option<String> {
        let (dir, target) = if target.is_absolute() {
            let under = match target.strip_prefix(&self.root) {
                Ok(under) => under.to_path_buf(),
                Err(_) => {
                    let root = self.root.canonicalize().ok()?;
                    target.strip_prefix(root).ok()?.to_path_buf()
                }
            };
            ("", under)
        } else {
            (parent(link), target.to_path_buf())
        };
        let names: Option<Vec<&str>> = target
            .components()
            .map(|component| match component {
                Component::Normal(name) => name.to_str(),
                Component::ParentDir => Some(".."),
                Component::CurDir => Some("."),
                Component::RootDir | Component::Prefix(_) => None,
            })
            .collect();
        resolve(dir, &names?.join("/"))
    }

    /// The answer for `path`, which is not in the tree as written: `WrongCase` when a part of it
    /// is in the tree in another case and the whole has an answer with that part put right.
    fn respell(&self, path: &str, slash: bool, hops: usize) -> Answer {
        let prefixes: Vec<&str> = prefixes(path).collect();
        for prefix in prefixes.into_iter().rev() {
            let spellings = self.spellings(prefix);
            if spellings.is_empty() {
                continue;
            }
            for (_, spelled) in spellings {
                if spelled == prefix {
                    continue;
                }
                let whole = format!("{spelled}{}", &path[prefix.len()..]);
                match self.find(&whole, slash, hops) {
                    Answer::Missing => {}
                    answer if composed(spelled).eq(composed(prefix)) => return answer,
                    Answer::WrongCase { spelled } => return Answer::WrongCase { spelled },
                    _ => return Answer::WrongCase { spelled: whole },
                }
            }
            break;
        }
        Answer::Missing
    }

    /// Each path of the tree that has the letters of `path`, whatever their case, with its fold.
    fn spellings(&self, path: &str) -> &[(String, String)] {
        let folded = self.folded.get_or_init(|| {
            let mut folded: Vec<(String, String)> = self
                .files
                .iter()
                .map(|file| &file.relative)
                .chain(&self.entered)
                .chain(&self.links)
                .map(|path| (fold(path), path.clone()))
                .collect();
            folded.sort_unstable();
            folded
        });
        let wanted = fold(path);
        let start = folded.partition_point(|(fold, _)| *fold < wanted);
        let count = folded[start..].partition_point(|(fold, _)| *fold == wanted);
        &folded[start..start + count]
    }
}

/// The directory that holds `path`, both relative to the root and `/`-separated. The root is empty.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// How a file in `dir` writes `path`, both relative to the root and `/`-separated. `dir` itself is
/// `.`.
pub fn written_from(dir: &str, path: &str) -> String {
    let dirs: Vec<&str> = dir.split('/').filter(|name| !name.is_empty()).collect();
    let names: Vec<&str> = path.split('/').collect();
    let shared = dirs
        .iter()
        .zip(&names)
        .take_while(|(dir, name)| dir == name)
        .count();
    let up = dirs[shared..].iter().map(|_| "..");
    let written: Vec<&str> = up.chain(names[shared..].iter().copied()).collect();
    match written.is_empty() {
        true => ".".to_string(),
        false => written.join("/"),
    }
}

/// `path` as `dir` sees it, from the root and without `.`, `..` and empty components, or `None`
/// when it leaves the root.
fn resolve(dir: &str, path: &str) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for name in dir.split('/').chain(path.split('/')) {
        match name {
            "" | "." => {}
            ".." => {
                names.pop()?;
            }
            name => names.push(name),
        }
    }
    Some(names.join("/"))
}

/// `path` cut after each of its components in turn, the shortest first and `path` last.
fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(end, _)| &path[..end])
        .chain(std::iter::once(path))
}

/// `path` with its letters in one case and one Unicode form, equal for any two spellings of it.
fn fold(path: &str) -> String {
    match path.is_ascii() {
        true => path.to_ascii_lowercase(),
        false => composed(&path.to_lowercase()).collect(),
    }
}

/// The characters of `path` with each letter and its accents composed.
fn composed(path: &str) -> impl Iterator<Item = char> {
    path.nfc()
}

#[cfg(test)]
mod tests {
    use super::{resolve, written_from};

    #[test]
    fn resolve_goes_from_the_directory_and_stops_at_the_root() {
        let cases = [
            ("", "src/lib.rs", Some("src/lib.rs")),
            ("src", "lib.rs", Some("src/lib.rs")),
            ("src/tag", "../../docs/", Some("docs")),
            ("src", "./a//b/./c", Some("src/a/b/c")),
            ("src", "..", Some("")),
            ("src", "../..", None),
            ("", "../deslag/src", None),
        ];
        for (dir, path, expected) in cases {
            assert_eq!(resolve(dir, path).as_deref(), expected, "{path} in {dir:?}");
        }
    }

    #[test]
    fn a_path_is_written_from_the_directory_it_is_read_in() {
        let cases = [
            ("", "src/lib.rs", "src/lib.rs"),
            ("src", "src/lib.rs", "lib.rs"),
            ("src/tag", "docs/a.md", "../../docs/a.md"),
            ("src/tag", "src/lint/mod.rs", "../lint/mod.rs"),
            ("src", "src2/a.rs", "../src2/a.rs"),
            ("src", "src", "."),
        ];
        for (dir, path, expected) in cases {
            assert_eq!(written_from(dir, path), expected, "{path} in {dir:?}");
        }
    }
}
