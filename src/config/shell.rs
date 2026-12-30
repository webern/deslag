//! The `[shell]` section: which files are shell scripts, which of their comments are read, and which
//! lint settings apply to each of them.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::allow::AllowFile;
use crate::config::lints::Lints;
use crate::config::section::{OverrideFile, Parts};
use crate::document::{Reader, Stack, Surface};

/// The name of the section, which is also its key in the config.
pub(super) const NAME: &str = "shell";

/// The extensions of the files the section reads by extension, such as `install.sh`.
pub(super) const EXTENSIONS: &[&str] = &["sh", "bash", "zsh"];

/// The names of the files the section reads, in whatever directory: the startup files that bash and
/// zsh look for. A glob it writes must end in an extension above, or name one of these.
pub(super) const FILE_NAMES: &[&str] = &[
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".bashrc",
    ".bash_logout",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".zlogout",
];

/// The patterns `[shell]` selects when it does not name its own.
pub const DEFAULT_GLOBS: &[&str] = &[
    "*.sh",
    "*.bash",
    "*.zsh",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".bashrc",
    ".bash_logout",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".zlogout",
];

/// The kinds of comment `[shell]` can read. The shell does not have doc comments, so
/// `doc_comment` is not a value, and a config that writes it is told so.
// The variant is not given a doc comment, which would turn the schema's list of values into a list
// of branches. The `surfaces` key says what it is.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ShellSurface {
    Comment,
}

/// The `[shell]` section as it is written on disk.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ShellFile {
    /// The files this section lints. Each pattern must end in `.sh`, `.bash` or `.zsh`, or name
    /// a startup file of bash or zsh, such as `.bashrc`. A script with no extension is not read.
    #[serde(default)]
    #[schemars(extend("default" = DEFAULT_GLOBS))]
    #[schemars(extend("since" = "0.0.9"))]
    globs: Option<Vec<String>>,
    /// The comments this section reads, the rest of a script being left alone. `comment` is the `#`
    /// comments, whole-line or after a command, read as plain text. A `#` in a quoted string, an
    /// expansion or a here-document is not read, and neither are the `#!` line and the directives
    /// of tools, such as `# shellcheck disable=SC2086`. The shell has one kind of comment, so
    /// `comment` is the only value.
    #[serde(default)]
    #[schemars(extend("default" = ["comment"]))]
    #[schemars(extend("since" = "0.0.9"))]
    surfaces: Option<Vec<ShellSurface>>,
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
    /// end in `.sh` or name a startup file. A file the walk skips stays skipped, and nothing
    /// re-includes one. Only a human adds an exclude; never add one to make a check pass.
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

impl ShellFile {
    /// The section as the compiler reads it.
    pub(super) fn into_parts(self) -> Parts {
        let surfaces = self
            .surfaces
            .unwrap_or_else(|| vec![ShellSurface::Comment])
            .into_iter()
            .map(|ShellSurface::Comment| Surface::Comment)
            .collect();
        Parts {
            globs: self.globs,
            exclude: self.exclude,
            default_globs: DEFAULT_GLOBS,
            extensions: Some(EXTENSIONS),
            file_names: FILE_NAMES,
            stack: Stack::new(Reader::Shell { surfaces }),
            lints: self.lints,
            overrides: self.overrides,
            allow: self.allow,
        }
    }
}
