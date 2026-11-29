//! The `[make]` section: which files are Makefiles, which of their comments are read, and which
//! lint settings apply to each of them.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::allow::AllowFile;
use crate::config::lints::Lints;
use crate::config::section::{OverrideFile, Parts};
use crate::document::{Reader, Stack, Surface};

/// The name of the section, which is also its key in the config.
pub(super) const NAME: &str = "make";

/// The extension of the files the section reads by extension, such as `rules.mk`.
pub(super) const EXTENSIONS: &[&str] = &["mk"];

/// The names of the files the section reads, in whatever directory: the three that GNU make looks
/// for. A glob it writes must end in an extension above, or name one of these.
pub(super) const FILE_NAMES: &[&str] = &["GNUmakefile", "makefile", "Makefile"];

/// The patterns `[make]` selects when it does not name its own.
pub const DEFAULT_GLOBS: &[&str] = &["GNUmakefile", "makefile", "Makefile", "*.mk"];

/// The kinds of comment `[make]` can read. Make does not have doc comments, so `doc_comment` is not
/// a value, and a config that writes it is told so.
// The variant is not given a doc comment, which would turn the schema's list of values into a list
// of branches. The `surfaces` key says what it is.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MakeSurface {
    Comment,
}

/// The `[make]` section as it is written on disk.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MakeFile {
    /// The files this section lints. Each pattern must end in `.mk` or name `GNUmakefile`,
    /// `makefile` or `Makefile`.
    #[serde(default)]
    #[schemars(extend("default" = DEFAULT_GLOBS))]
    #[schemars(extend("since" = "0.0.8"))]
    globs: Option<Vec<String>>,
    /// The comments this section reads, the rest of a Makefile being left alone. `comment` is the
    /// `#` comments that make strips, whole-line or after a rule, a variable or a directive, read
    /// as plain text; a comment that a backslash carries onto the next line is read with it. A
    /// recipe line belongs to the shell and the body of a `define` to its variable, so a `#` in
    /// either is not read. Make has one kind of comment, so `comment` is the only value.
    #[serde(default)]
    #[schemars(extend("default" = ["comment"]))]
    #[schemars(extend("since" = "0.0.8"))]
    surfaces: Option<Vec<MakeSurface>>,
    /// The settings for every selected file that no override changes. A lint that needs the whole
    /// file, such as `max_size_bytes`, is an error here.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    lints: Lints,
    /// Settings for the selected files that match a pattern.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    overrides: Vec<OverrideFile>,
    // After `overrides`, so that a section written as a JSON array keeps the keys before it where
    // they were: the config reads a struct by position.
    /// Files `globs` match that this section leaves out, such as generated code. A pattern is
    /// written as in `globs`, from the repo root with a `/`, else by file name, and not needing to
    /// end in `.mk` or name a Makefile. A file the walk skips stays skipped, and nothing
    /// re-includes one. Only a human adds an exclude; never add one to make a check pass.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    exclude: Vec<String>,
    // After `exclude` for the same reason.
    /// The sentences of these files that stay as written, each exempted from one lint. Only a
    /// human writes an entry. `deslag instructions lints` says how to write one.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    allow: Vec<AllowFile>,
}

impl MakeFile {
    /// The section as the compiler reads it.
    pub(super) fn into_parts(self) -> Parts {
        let surfaces = self
            .surfaces
            .unwrap_or_else(|| vec![MakeSurface::Comment])
            .into_iter()
            .map(|MakeSurface::Comment| Surface::Comment)
            .collect();
        Parts {
            globs: self.globs,
            exclude: self.exclude,
            default_globs: DEFAULT_GLOBS,
            extensions: Some(EXTENSIONS),
            file_names: FILE_NAMES,
            stack: Stack::new(Reader::Make { surfaces }),
            lints: self.lints,
            overrides: self.overrides,
            allow: self.allow,
        }
    }
}
