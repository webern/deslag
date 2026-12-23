//! Walking the repo for files.
//!
//! Every regular file under the root counts, except what is inside a `.git` directory and what git
//! would ignore. The ignore rules are git's: `.gitignore` files at any depth, negations included,
//! `.git/info/exclude` and the global excludes file. A `.ignore` file is read the same way. The
//! rules apply whether or not the root is inside a git repository. Hidden files are walked.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ignore::WalkBuilder;

use super::tree::{Node, resolve};
use super::{Tree, gitmodules};
use crate::Error;

/// The name of git's directory, or file, which the walk passes over wherever it is.
pub(super) const GIT_DIR: &str = ".git";

/// A file found under the repo root.
#[derive(Debug, Clone)]
pub struct RepoFile {
    /// Absolute path on disk.
    pub absolute: PathBuf,
    /// Path relative to the repo root, `/`-separated, for use in messages and glob matching.
    pub relative: String,
}

/// A directory the walk could not read, and so did not enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The directory, relative to the repo root, `/`-separated.
    pub path: String,
    /// Why it could not be read, such as `Permission denied (os error 13)`.
    pub error: String,
}

/// Walks `root`: every regular file under it that is not ignored, each directory below it that
/// could not be read, and what a [`Tree`] needs to answer for the paths that are neither. An
/// unreadable `root`, or a broken ignore file, is an error: the walk reports a directory it cannot
/// read and goes on, so one path does not hide every finding.
pub fn walk(root: &Path) -> Result<Tree, Error> {
    let mut builder = WalkBuilder::new(root);
    builder
        // `.github`, `.agents` and the like hold Markdown too.
        .hidden(false)
        // The root is the repo root, so ignore files above it are not the repo's.
        .parents(false)
        // A tree without `.git`, such as an unpacked tarball, still honours its `.gitignore`.
        .require_git(false)
        // A symlink is not followed: a link into a parent directory would walk forever, and the
        // linked-to file is found where it really lives.
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != GIT_DIR);

    let mut tree = Tree {
        root: root.to_path_buf(),
        rules: builder.build_matchers().pop().map(Mutex::new),
        ..Tree::default()
    };
    for entry in builder.build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(source) => match unreadable(&source, None) {
                Some((path, error)) if path != root => {
                    let path = relative_slash_path(root, path);
                    tree.nodes.insert(path.clone(), Node::Unreadable);
                    tree.skipped.push(Skipped { path, error });
                    continue;
                }
                _ => {
                    return Err(Error::Walk {
                        root: root.display().to_string(),
                        source,
                    });
                }
            },
        };
        let Some(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.into_path();
        let relative = relative_slash_path(root, &path);
        if file_type.is_file() {
            tree.files.push(RepoFile {
                absolute: path,
                relative,
            });
        } else if file_type.is_symlink() {
            if let Ok(target) = fs::read_link(&path) {
                tree.nodes.insert(relative, Node::Link(target));
            }
        } else if file_type.is_dir() {
            tree.entered.insert(relative);
        }
    }

    let submodules = fs::read_to_string(root.join(".gitmodules")).unwrap_or_default();
    for path in gitmodules::paths(&submodules) {
        // Git refuses an absolute path here, and the root is not a submodule of itself.
        if !path.starts_with('/')
            && let Some(path) = resolve("", &path)
            && !path.is_empty()
        {
            tree.nodes.entry(path).or_insert(Node::Submodule);
        }
    }

    tree.files
        .sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(tree)
}

/// The path and the reason of a walk error that is a path that could not be read, and nothing
/// else: not a broken ignore file.
fn unreadable<'e>(error: &'e ignore::Error, path: Option<&'e Path>) -> Option<(&'e Path, String)> {
    match error {
        ignore::Error::WithDepth { err, .. } => unreadable(err, path),
        ignore::Error::WithPath { path, err } => unreadable(err, Some(path)),
        ignore::Error::Io(io) => {
            // The walker wraps the operating system's error in its own, which repeats the path.
            let cause = io.get_ref().and_then(|inner| inner.source());
            let reason = cause.map_or_else(|| io.to_string(), ToString::to_string);
            Some((path?, reason))
        }
        _ => None,
    }
}

/// The file that `path`, given relative to the canonical repo root `root`, names, with any link and
/// `..` resolved, as the walk would find it. The error says why it does not name a file in the
/// repo.
pub fn find(root: &Path, path: &Path) -> Result<RepoFile, String> {
    let joined = root.join(path);
    if !joined.exists() {
        return Err("it does not exist".to_string());
    }
    if !joined.is_file() {
        return Err("it is not a file".to_string());
    }
    let absolute = joined
        .canonicalize()
        .map_err(|error| format!("it cannot be resolved: {error}"))?;
    if !absolute.starts_with(root) {
        return Err("it is outside the repo".to_string());
    }

    Ok(RepoFile {
        relative: relative_slash_path(root, &absolute),
        absolute,
    })
}

/// `path` relative to `root`, with `/` separators whatever the platform uses.
pub fn relative_slash_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
