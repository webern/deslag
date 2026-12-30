//! The `[python]` section: which files are Python, which of their comments and docstrings are read,
//! and which lint settings apply to each of them.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::allow::AllowFile;
use crate::config::lints::Lints;
use crate::config::section::{CommentSurface, OverrideFile, Parts};
use crate::document::{Reader, Stack};

/// The name of the section, which is also its key in the config.
pub(super) const NAME: &str = "python";

/// The extensions of the files the section reads, which every glob it writes must end in.
pub(super) const EXTENSIONS: &[&str] = &["py", "pyi"];

/// The patterns `[python]` selects when it does not name its own.
pub const DEFAULT_GLOBS: &[&str] = &["*.py", "*.pyi"];

/// The `[python]` section as it is written on disk.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PythonFile {
    /// The files this section lints. Each pattern must end in `.py` or `.pyi`.
    #[serde(default)]
    #[schemars(extend("default" = DEFAULT_GLOBS))]
    #[schemars(extend("since" = "0.0.9"))]
    globs: Option<Vec<String>>,
    /// The comments this section reads, the rest of a Python file being left alone.
    /// `doc_comment` is the docstrings: each string that is a statement of its own, such as the
    /// first one of a module, a class or a function. A bytes string, an f-string and a t-string
    /// are not docstrings. `comment` is the `#` lines, whole-line or after code, but for the `#!`
    /// line of a script and the encoding line. A `#` inside a string is part of the value and is
    /// not read. Both are read as plain text.
    #[serde(default)]
    #[schemars(extend("default" = ["doc_comment", "comment"]))]
    #[schemars(extend("since" = "0.0.9"))]
    surfaces: Option<Vec<CommentSurface>>,
    /// The settings for every selected file that no override changes. A lint that needs the whole
    /// file, such as `max_size_bytes`, is an error here.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.9"))]
    lints: Lints,
    /// Settings for the selected files that match a pattern.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.9"))]
    overrides: Vec<OverrideFile>,
    // After `overrides`, so that a section written as a JSON array keeps the keys before it where
    // they were: the config reads a struct by position.
    /// Files `globs` match that this section leaves out, such as generated code. A pattern is
    /// written as in `globs`, from the repo root with a `/`, else by file name, and not needing to
    /// end in `.py` or `.pyi`. A file the walk skips stays skipped, and nothing re-includes one.
    /// Only a human adds an exclude; never add one to make a check pass.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.9"))]
    exclude: Vec<String>,
    // After `exclude` for the same reason.
    /// The sentences of these files that stay as written, each exempted from one lint. Only a
    /// human writes an entry. `deslag instructions lints` says how to write one.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.9"))]
    allow: Vec<AllowFile>,
}

impl PythonFile {
    /// The section as the compiler reads it.
    pub(super) fn into_parts(self) -> Parts {
        let surfaces = self
            .surfaces
            .unwrap_or_else(|| CommentSurface::ALL.to_vec())
            .into_iter()
            .map(CommentSurface::surface)
            .collect();
        Parts {
            globs: self.globs,
            exclude: self.exclude,
            default_globs: DEFAULT_GLOBS,
            extensions: Some(EXTENSIONS),
            file_names: &[],
            stack: Stack::new(Reader::Python { surfaces }),
            lints: self.lints,
            overrides: self.overrides,
            allow: self.allow,
        }
    }
}
