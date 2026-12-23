//! What git history says of a path the tree lacks: the commit that removed it, and where it went.
//!
//! [`History`] reads the history of HEAD the first time it is asked, and once: a run that never
//! asks does not start git. The read is three commands, whatever the number of paths asked about:
//! whether the clone is shallow, the files each commit added, renamed or deleted, and the files of
//! HEAD that the working tree lacks. Only trees are compared, so a rename is found when the file
//! moved without an edit, and a partial clone holds all that is read. None of the three may fetch
//! from a remote.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Output;

use super::{failed, run, text};

/// The history of a repository, read when it is first asked.
#[derive(Debug, Default)]
pub struct History {
    /// The directory git runs in, which paths are relative to, or `None` when no question gets an
    /// answer.
    root: Option<PathBuf>,
    /// What git said, or why it could not say.
    log: OnceCell<Result<Log, String>>,
}

/// How a path left the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// The commit that removed it, or `None` when it is still in HEAD and gone from the working
    /// tree.
    pub commit: Option<Commit>,
    /// Where it went, when its files moved without an edit. The tree may lack this path too.
    pub moved_to: Option<String>,
}

/// A commit, as a report names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Its hash, as short as git makes it.
    pub hash: String,
    /// The day it was committed, such as `2026-03-09`.
    pub date: String,
}

/// The changes of every commit, the newest first. A commit is known by its place in that order,
/// which is 0 for the working tree.
#[derive(Debug, Default)]
struct Log {
    /// Each commit, by its place less one.
    commits: Vec<Commit>,
    /// The last thing that happened to each path that a commit added or removed.
    last: BTreeMap<String, Event>,
    /// Each time a file came to a path: the place of the commit, and the path it was renamed from.
    arrivals: HashMap<String, Vec<(usize, Option<String>)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Added,
    Removed { at: usize, to: Option<String> },
}

impl History {
    /// The history of the repository that `root` is in. Paths are relative to `root`.
    pub fn of(root: &Path) -> History {
        History {
            root: Some(root.to_path_buf()),
            log: OnceCell::new(),
        }
    }

    /// How `path`, a file or a directory, was removed, when the file `reader` was in the repository
    /// before that. A `reader` that came later never named a path that was there. `None` too when
    /// `path` was never there, or the history cannot be read, which [`History::problem`] tells.
    pub fn removal(&self, path: &str, reader: &str) -> Option<Removal> {
        let root = self.root.as_deref()?;
        let log = self.log.get_or_init(|| Log::read(root)).as_ref().ok()?;
        let (at, moved_to) = log.removed(path)?;
        (log.arrived(reader)? > at).then(|| Removal {
            commit: at.checked_sub(1).map(|place| log.commits[place].clone()),
            moved_to,
        })
    }

    /// Why the history could not be read, when it was asked and could not.
    pub fn problem(&self) -> Option<&str> {
        self.log.get()?.as_ref().err().map(String::as_str)
    }
}

impl Log {
    /// Reads the history of HEAD and what the working tree deletes from it.
    fn read(root: &Path) -> Result<Log, String> {
        let shallow = offline(root, &["rev-parse", "--is-shallow-repository"])?;
        if !shallow.status.success() {
            let is_outside = text(&shallow.stderr).contains("not a git repository");
            return Err(match is_outside {
                true => "this is not a git repository".to_string(),
                false => failed("rev-parse", &shallow),
            });
        }
        if text(&shallow.stdout) == "true" {
            return Err("this is a shallow clone".to_string());
        }
        let log = offline(
            root,
            &[
                "log",
                "-z",
                "--root",
                "--relative",
                "--name-status",
                "--diff-filter=ADR",
                "--find-renames=100%",
                "--no-diff-merges",
                "--no-ext-diff",
                "--no-color",
                "--no-notes",
                "--no-show-signature",
                "--format=%x01%h %cs",
                "HEAD",
            ],
        )?;
        if !log.status.success() {
            return Err(failed("log", &log));
        }
        let deleted = offline(
            root,
            &[
                "diff-index",
                "-z",
                "--relative",
                "--name-only",
                "--diff-filter=D",
                "--no-renames",
                "HEAD",
            ],
        )?;
        if !deleted.status.success() {
            return Err(failed("diff-index", &deleted));
        }
        Ok(Log::parse(
            &String::from_utf8_lossy(&deleted.stdout),
            &String::from_utf8_lossy(&log.stdout),
        ))
    }

    /// Reads `deleted`, what `git diff-index -z --name-only` printed, and `log`, what
    /// `git log -z --name-status` printed with a control character before each commit.
    fn parse(deleted: &str, log: &str) -> Log {
        let mut read = Log::default();
        for path in deleted.split_terminator('\0') {
            read.remove(path, None);
        }
        // Git puts a line break between a commit and its files, which are in the same field.
        let mut fields = log.split('\0').map(|field| field.trim_start_matches('\n'));
        while let Some(field) = fields.next() {
            if let Some(commit) = field.strip_prefix('\u{1}') {
                let (hash, date) = commit.split_once(' ').unwrap_or((commit, ""));
                read.commits.push(Commit {
                    hash: hash.to_string(),
                    date: date.to_string(),
                });
                continue;
            }
            let Some(path) = (!field.is_empty()).then(|| fields.next()).flatten() else {
                continue;
            };
            match field.as_bytes()[0] {
                b'A' => read.add(path, None),
                b'D' => read.remove(path, None),
                _ => {
                    if let Some(to) = fields.next() {
                        read.add(to, Some(path));
                        read.remove(path, Some(to));
                    }
                }
            }
        }
        read
    }

    /// Records that the commit being read added `path`, or renamed `from` to it.
    fn add(&mut self, path: &str, from: Option<&str>) {
        let at = self.commits.len();
        let arrivals = self.arrivals.entry(path.to_string()).or_default();
        arrivals.push((at, from.map(str::to_string)));
        self.last.entry(path.to_string()).or_insert(Event::Added);
    }

    /// Records that the commit being read removed `path`, or renamed it to `to`.
    fn remove(&mut self, path: &str, to: Option<&str>) {
        let at = self.commits.len();
        self.last
            .entry(path.to_string())
            .or_insert_with(|| Event::Removed {
                at,
                to: to.map(str::to_string),
            });
    }

    /// The place of the commit that removed the last of `path`, a file or every file of a
    /// directory, and where that commit moved it.
    fn removed(&self, path: &str) -> Option<(usize, Option<String>)> {
        if let Some(event) = self.last.get(path) {
            let Event::Removed { at, to } = event else {
                return None;
            };
            return Some((*at, to.as_ref().map(|to| self.settled(to))));
        }
        let inside = format!("{path}/");
        let mut last: Option<usize> = None;
        let mut moved: Vec<Option<&str>> = Vec::new();
        for (held, event) in self
            .last
            .range(inside.clone()..)
            .take_while(|(held, _)| held.starts_with(&inside))
        {
            let Event::Removed { at, to } = event else {
                return None;
            };
            if last.is_none_or(|last| *at < last) {
                last = Some(*at);
                moved.clear();
            }
            if last == Some(*at) {
                // The directory it went to, when it kept its path below this one.
                let below = &held[path.len()..];
                moved.push(to.as_deref().and_then(|to| to.strip_suffix(below)));
            }
        }
        let to = moved
            .first()
            .copied()
            .flatten()
            .filter(|to| moved.iter().all(|other| *other == Some(*to)));
        last.map(|at| (at, to.map(str::to_string)))
    }

    /// Where the file that went to `path` is after every later rename.
    fn settled(&self, path: &str) -> String {
        let mut path = path;
        // A file cannot be renamed more often than there are commits, so two paths that were
        // renamed to each other end here.
        for _ in 0..self.commits.len() {
            match self.last.get(path) {
                Some(Event::Removed { to: Some(to), .. }) => path = to,
                _ => break,
            }
        }
        path.to_string()
    }

    /// The place of the commit that first added the file now at `path`, under whatever name.
    fn arrived(&self, path: &str) -> Option<usize> {
        let mut found = None;
        let mut path = path;
        while let Some((at, from)) = self
            .arrivals
            .get(path)
            .into_iter()
            .flatten()
            .find(|(at, _)| found.is_none_or(|found| *at > found))
        {
            found = Some(*at);
            match from {
                Some(from) => path = from,
                None => break,
            }
        }
        found
    }
}

/// Runs git with `args` in `root`, without a way to reach a remote: a partial clone would fetch
/// what it lacks. `GIT_NO_LAZY_FETCH` is newer than the setting, and stops before the attempt. Its
/// messages are in English, for [`Log::read`] to tell one from another.
fn offline(root: &Path, args: &[&str]) -> Result<Output, String> {
    run(root, |command| {
        command
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("LC_ALL", "C")
            .args(["-c", "protocol.allow=never"])
            .args(args)
    })
}

#[cfg(test)]
mod tests {
    use super::Log;

    #[test]
    fn a_path_that_came_back_is_not_removed() {
        // Such a path is in HEAD, and a sparse checkout leaves it out of the working tree.
        let log = Log::parse(
            "",
            "\u{1}c 3\0\nA\0a.md\0\u{1}b 2\0\nD\0a.md\0\u{1}a 1\0\nA\0a.md\0",
        );
        assert_eq!(log.commits.len(), 3);
        assert_eq!(log.removed("a.md"), None);
        assert_eq!(log.arrived("a.md"), Some(1));
    }

    #[test]
    fn a_directory_moved_only_when_all_that_left_with_it_went_to_one_place() {
        let log = |to: &str| {
            let text = format!("\u{1}b 2\0\nR100\0d/a\0e/a\0R100\0d/b\0{to}\0\u{1}a 1\0\nD\0d/c\0");
            Log::parse("", &text).removed("d")
        };
        assert_eq!(log("e/b"), Some((1, Some("e".to_string()))));
        assert_eq!(log("f/b"), Some((1, None)));
    }
}
