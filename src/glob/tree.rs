//! The tree: what a walk found, kept for the lints to ask whether a path is in the repo.
//!
//! [`Tree::lookup`] answers from the walk and the ignore rules, not from the disk. A disk that folds
//! case finds `SRC/lib.rs` where the file is `src/lib.rs`, and a build directory is on disk only
//! where it has been built. The tree compares spelling exactly, and it asks the ignore rules about
//! a path whether or not the path exists, so neither changes the answer.
//!
//! | Answer      | When                                                                          |
//! |-------------|-------------------------------------------------------------------------------|
//! | `File`      | the walk lists a file of this spelling                                        |
//! | `Directory` | a directory of this spelling holds a listed file or a [`Node`]                |
//! | `Unlisted`  | the walk would not list it, for one of the reasons of [`Unlisted`]            |
//! | `WrongCase` | the path would have one of the answers above if its letters changed case      |
//! | `Missing`   | the other answers do not fit, or the path is longer than [`MAX_BYTES`]        |
//! | `Outside`   | the path leaves the root, where the walk does not look                        |
//!
//! Two names that differ only in how Unicode composes a letter are one spelling. macOS can hand
//! back `e` and a combining accent for a name that git holds as one `é`.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::ops::Bound;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ignore::IncrementalIgnore;
use unicode_normalization::UnicodeNormalization;

use super::walk::GIT_DIR;
use super::{RepoFile, Skipped};

/// The longest path the tree looks for, in bytes, which is the longest that Linux opens.
const MAX_BYTES: usize = 4096;

/// The most paths one lookup tries. Each link it follows and each other case it tries is one more,
/// so a ring of links ends, and so do links that each have two spellings.
const MAX_STEPS: usize = 100;

/// What a walk found under a root. The default is the tree of a caller that did not walk: it
/// is empty and does not have ignore rules.
///
/// The tree is not git's index, so two checkouts of one commit can still differ:
///
/// - A file that git tracks in spite of an ignore rule, as `git add -f` makes it, is `Unlisted`,
///   and a directory that holds only such files is `Missing`, as an empty one is.
/// - After a rename that changes only the case of a name, a disk that folds case can keep the old
///   spelling. The tree has the spelling of the disk.
/// - The ignore rules are all those the walk applies, and two sources of them are not in the repo:
///   `.git/info/exclude` and the user's global excludes file.
/// - Where the root is below the top of the git repository, a `.gitignore` or a `.gitmodules` above
///   the root is not read.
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
    /// Each path that git may hold and that is not a listed file, sorted.
    pub(super) nodes: BTreeMap<String, Node>,
    /// The ignore rules the walk applied.
    pub(super) rules: Option<Mutex<IncrementalIgnore>>,
    /// Each path of the tree under its [`fold`], sorted. Built the first time a path is not found.
    pub(super) folded: OnceLock<Vec<(String, String)>>,
}

/// What a path is that git may hold and that is not a listed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Node {
    /// A symbolic link that is not ignored, with what it holds.
    Link(PathBuf),
    /// A directory that could not be read.
    Unreadable,
    /// The directory of a submodule, checked out or not.
    Submodule,
}

/// What a [`Tree`] says of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It is a file of the repo.
    File,
    /// It is a directory that holds something of the repo.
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
    /// It is a submodule, or is in one and the walk did not find it there. Whether the submodule is
    /// checked out does not matter.
    Submodule,
}

/// One lookup under way.
struct Search {
    /// Whether the path was written with a `/` after it.
    slash: bool,
    /// How many more paths it may try.
    steps: usize,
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
        let mut search = Search {
            slash: path.ends_with('/'),
            steps: MAX_STEPS,
        };
        match resolve(dir, path) {
            Some(resolved) => self.find(&resolved, &mut search),
            None => Answer::Outside,
        }
    }

    /// The answer for `path`, relative to the root and free of `.` and `..`.
    fn find(&self, path: &str, search: &mut Search) -> Answer {
        if path.len() > MAX_BYTES || search.steps == 0 {
            return Answer::Missing;
        }
        search.steps -= 1;
        if self.has_file(path) {
            return Answer::File;
        }
        for prefix in prefixes(path) {
            match self.nodes.get(prefix) {
                Some(Node::Link(target)) => {
                    return self.follow(prefix, target, &path[prefix.len()..], search);
                }
                Some(Node::Unreadable) => return Answer::Unlisted(Unlisted::Unreadable),
                Some(Node::Submodule) if prefix == path || !self.has_directory(path) => {
                    return Answer::Unlisted(Unlisted::Submodule);
                }
                Some(Node::Submodule) | None => {}
            }
        }
        if self.has_directory(path) {
            return Answer::Directory;
        }
        if path.split('/').any(|name| name == GIT_DIR) || self.is_ignored(path, search.slash) {
            return Answer::Unlisted(Unlisted::Ignored);
        }
        self.respell(path, search)
    }

    /// Whether a listed file or a node is under `path`. The root is a directory even when it is
    /// empty.
    fn has_directory(&self, path: &str) -> bool {
        if path.is_empty() {
            return true;
        }
        let under = format!("{path}/");
        let first = self
            .files
            .partition_point(|file| file.relative.as_str() < under.as_str());
        let file = self.files.get(first).map(|file| &file.relative);
        let node = self
            .nodes
            .range::<str, _>((Bound::Included(under.as_str()), Bound::Unbounded))
            .next()
            .map(|(path, _)| path);
        file.into_iter()
            .chain(node)
            .any(|held| held.starts_with(&under))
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

    /// The answer for a path that starts with `link`, a link of the tree that holds `target`, and
    /// goes on with `rest`, empty or from its `/`. A link to a path under the root is looked up
    /// there, so that one leading to a missing file or to a wrong case is told from one that is
    /// sound.
    fn follow(&self, link: &str, target: &Path, rest: &str, search: &mut Search) -> Answer {
        let Some(target) = self.under_root(link, target) else {
            let on_disk = self.root.join(link);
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
        match self.find(&path, search) {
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
    fn respell(&self, path: &str, search: &mut Search) -> Answer {
        let prefixes: Vec<&str> = prefixes(path).collect();
        let Some((prefix, spellings)) = prefixes
            .into_iter()
            .rev()
            .map(|prefix| (prefix, self.spellings(prefix)))
            .find(|(_, spellings)| !spellings.is_empty())
        else {
            return Answer::Missing;
        };
        // The part is spelled right, so what is missing is after it. Trying the part's other
        // spellings here would come back to this one.
        if spellings.iter().any(|(_, spelled)| spelled == prefix) {
            return Answer::Missing;
        }
        for (_, spelled) in spellings {
            let whole = format!("{spelled}{}", &path[prefix.len()..]);
            match self.find(&whole, search) {
                Answer::Missing => {}
                answer if spelled.nfc().eq(prefix.nfc()) => return answer,
                Answer::WrongCase { spelled } => return Answer::WrongCase { spelled },
                _ => return Answer::WrongCase { spelled: whole },
            }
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
                .chain(self.nodes.keys())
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
pub(super) fn resolve(dir: &str, path: &str) -> Option<String> {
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
        false => path.to_lowercase().nfc().collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Answer, MAX_BYTES, Node, Tree, Unlisted, parent, resolve, written_from};
    use crate::glob::RepoFile;

    /// A tree of `files` and `links`, each a path and what it holds, that is not on any disk, so
    /// that it can hold two paths a disk that folds case cannot.
    fn tree(files: &[&str], links: &[(&str, &str)]) -> Tree {
        let mut tree = Tree::default();
        for file in files {
            tree.files.push(RepoFile {
                absolute: PathBuf::new(),
                relative: file.to_string(),
            });
        }
        tree.files
            .sort_by(|left, right| left.relative.cmp(&right.relative));
        for (link, target) in links {
            tree.nodes
                .insert(link.to_string(), Node::Link(PathBuf::from(target)));
        }
        for path in files.iter().chain(links.iter().map(|(link, _)| link)) {
            let mut dir = parent(path);
            while !dir.is_empty() {
                tree.entered.insert(dir.to_string());
                dir = parent(dir);
            }
        }
        tree
    }

    fn wrong_case(spelled: &str) -> Answer {
        Answer::WrongCase {
            spelled: spelled.to_string(),
        }
    }

    #[test]
    fn two_paths_that_differ_only_in_case_are_told_apart() {
        let tree = tree(
            &["Docs/a", "docs/b", "README.md", "readme.md", "src/x/a"],
            &[],
        );
        let cases = [
            ("Docs/a", Answer::File),
            ("docs/", Answer::Directory),
            ("docs/a", wrong_case("Docs/a")),
            ("DOCS/b", wrong_case("docs/b")),
            ("docs/c", Answer::Missing),
            ("Docs/c", Answer::Missing),
            ("DOCS/c", Answer::Missing),
            ("README.md/x", Answer::Missing),
            ("Readme.md/x", Answer::Missing),
            ("Readme.md", wrong_case("README.md")),
        ];
        for (path, expected) in cases {
            assert_eq!(tree.lookup("", path), expected, "{path}");
        }
    }

    /// Each directory holds two links to the next, `Go` and `gO`, so a path of `GO`s can be put
    /// right in twice as many ways with each one.
    #[test]
    fn links_with_two_spellings_each_do_not_multiply_the_work() {
        let names: Vec<(String, String)> = (0..64)
            .flat_map(|at| {
                ["Go", "gO"].map(|name| (format!("d{at}/{name}"), format!("../d{}", at + 1)))
            })
            .collect();
        let links: Vec<(&str, &str)> = names
            .iter()
            .map(|(link, target)| (link.as_str(), target.as_str()))
            .collect();
        let tree = tree(&["d3/a"], &links);
        assert_eq!(
            tree.lookup("", "d0/Go/gO/Go/a"),
            Answer::Unlisted(Unlisted::Link { directory: false })
        );
        assert_eq!(tree.lookup("d0", "GO/GO/GO/a"), wrong_case("d0/Go/Go/Go/a"));
        let deep = format!("d0{}/gone", "/GO".repeat(60));
        assert_eq!(tree.lookup("", &deep), Answer::Missing);
    }

    #[test]
    fn a_path_longer_than_the_limit_is_missing() {
        let long = "a".repeat(MAX_BYTES);
        let tree = tree(&[&long, &format!("{long}b")], &[]);
        assert_eq!(tree.lookup("", &long), Answer::File);
        assert_eq!(tree.lookup("", &format!("{long}b")), Answer::Missing);
        // It is the path that is long, not how it is written.
        let around = "x/../".repeat(MAX_BYTES);
        assert_eq!(tree.lookup("", &format!("{around}{long}")), Answer::File);
    }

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
