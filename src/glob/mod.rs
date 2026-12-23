//! Selecting files in a repo: walking the tree, and the glob patterns the config uses.
//!
//! Nothing here knows about Markdown or any other file type. A caller walks the repo once with
//! [`walk`] and filters the files it gets back with [`Pattern`]s, so a future linter for another
//! kind of file reuses both. The [`Tree`] it gets back also answers whether a path is in the repo.
//!
//! A [`Globs`] is a list of patterns less a list of patterns to leave out. A section and an
//! override each hold one.
//!
//! A pattern has two forms. One holding a `/` is **anchored**: it matches the file's path relative
//! to the repo root, and a leading `/` is allowed and ignored. One without a `/` matches the file's
//! basename wherever the file is. In both, `*` stays inside one path component and `**` crosses
//! them. Matching is case sensitive.

mod gitmodules;
mod select;
mod tree;
mod walk;

pub use select::{Globs, Selection};
pub use tree::{Answer, Tree, Unlisted, parent, written_from};
pub use walk::{RepoFile, Skipped, find, relative_slash_path, walk};

use globset::{GlobBuilder, GlobMatcher};

/// A compiled glob pattern. Two are equal when they were written as the same text.
#[derive(Debug, Clone)]
pub struct Pattern {
    text: String,
    anchored: bool,
    matcher: GlobMatcher,
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        // The rest is derived from the text.
        self.text == other.text
    }
}

impl Pattern {
    /// Compiles `text`.
    pub fn new(text: &str) -> Result<Pattern, globset::Error> {
        let anchored = text.contains('/');
        let body = text.strip_prefix('/').unwrap_or(text);
        let matcher = GlobBuilder::new(body)
            // A `*` stays inside one path component, so `docs/*.md` is not `docs/**`.
            .literal_separator(true)
            .build()?
            .compile_matcher();
        Ok(Pattern {
            text: text.to_string(),
            anchored,
            matcher,
        })
    }

    /// The pattern as it was written.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the pattern is anchored at the repo root rather than matching a basename.
    pub fn is_anchored(&self) -> bool {
        self.anchored
    }

    /// Whether `rel_path`, a repo-relative `/`-separated path, matches.
    pub fn matches(&self, rel_path: &str) -> bool {
        if self.anchored {
            self.matcher.is_match(rel_path)
        } else {
            self.matcher
                .is_match(rel_path.rsplit('/').next().unwrap_or(rel_path))
        }
    }

    /// How specific the pattern is; of two matching patterns, the greater wins. Anchored beats
    /// basename, then the longer pattern beats the shorter.
    pub fn specificity(&self) -> Specificity {
        Specificity {
            anchored: self.anchored,
            length: self.text.len(),
        }
    }
}

/// How specific a [`Pattern`] is. Ordered so that the more specific compares greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity {
    anchored: bool,
    length: usize,
}

/// Compiles every pattern in `texts`, handing back the first that is not a pattern.
pub fn compile_all(texts: &[String]) -> Result<Vec<Pattern>, (String, globset::Error)> {
    texts
        .iter()
        .map(|text| Pattern::new(text).map_err(|error| (text.clone(), error)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_are_equal_when_written_alike() {
        let pattern = |text| Pattern::new(text).expect("a pattern");
        assert_eq!(pattern("docs/*.md"), pattern("docs/*.md"));
        assert_ne!(pattern("docs/*.md"), pattern("docs/**.md"));
        // The same files by another spelling are still another pattern: the config is compared as
        // written, so that an edit to a pattern shows.
        assert_ne!(pattern("/a.md"), pattern("a.md"));
    }
}
