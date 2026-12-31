//! deslag: a linter that stops files from growing without bound.
//!
//! An LLM editing a file tends to make it longer and never takes anything out. Deslag gives every
//! file a byte budget and fails when a file is over it. Its other lints, each a module under
//! [`lint`], fail a file that breaks another rule the config sets.
//!
//! The budget for a file comes from, most specific first:
//!
//! 1. the `max_size_bytes` key in the file's YAML frontmatter;
//! 2. the most specific `[[md.overrides]]` entry in the [`config::Config`] that sets one;
//! 3. the `[md.lints.max_size_bytes]` table of the config.
//!
//! A file with none of the three does not have a budget and is left alone. See the crate README and
//! `docs/design/` for the design.
//!
//! [`document`] reads a file once into the layers the lints share: its blocks, and the words and
//! sentences of its prose. [`tag`] is where each word gets a part of speech. [`instructions`] holds
//! what an agent setting deslag up needs to read, [`news`] what arrived since a config's stamp,
//! by the release each lint, setting, redirect and phrase records, and [`version`] how releases
//! compare.
//! [`config::schema`] is the JSON schema of the config, [`config::paths`] the path of each setting
//! in it, and [`explain`](mod@explain) the settings a file gets. [`output`] prints a run in the
//! formats a machine reads, and [`fix`](mod@fix) makes the edits to a file that the lints name and
//! the document proves safe. [`change`] asks git what a change did, which [`Report::within`]
//! narrows a run to and which says what `allow` entries a change adds. [`mod@write`] replaces a
//! file whole, as `fix` and `deslag update` do.
//!
//! [`phrase`] reads the noun phrases and verb groups of each tagged sentence.
//! [`ledger`] lists what a document mentions, and which mention introduces each thing.
//! [`profile`] counts what each sentence asks of its reader. `docs/design/reading-model.md` is the
//! design of the three.

use std::io;
use std::num::NonZeroU32;

pub mod change;
pub mod cli;
pub mod config;
pub mod document;
pub mod explain;
pub mod fix;
pub mod glob;
pub mod instructions;
pub mod ledger;
pub mod lint;
pub mod news;
pub mod output;
pub mod parse;
pub mod phrase;
pub mod profile;
pub mod tag;
pub mod version;
pub mod write;

pub use change::Change;
pub use config::{Config, ConfigSource};
pub use document::Document;
pub use explain::explain;
pub use lint::{Finding, Lint, Report, Violation, check_file, check_repo};

/// Everything that can go wrong inside the library.
///
/// The binary turns these into a message and exit code 2; the library never exits on its own.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No config file was found in any of the canonical locations.
    #[error(
        "no deslag config found in {searched}\n\
         looked for, in order: {looked_for}\n\
         run `deslag init` to write one"
    )]
    ConfigNotFound {
        /// The directories that were searched, nearest first.
        searched: String,
        /// The canonical relative paths that were tried.
        looked_for: String,
    },

    /// One directory holds configs at more than one canonical location.
    #[error("found more than one config in one directory: {paths}\nkeep one and delete the rest")]
    ConfigAmbiguous {
        /// The files found, in the order the locations are tried.
        paths: String,
    },

    /// The config file's extension does not name a language deslag reads.
    #[error("cannot tell the language of {path}: name it .toml, .yaml, .yml or .json")]
    ConfigFormat {
        /// The config file.
        path: String,
    },

    /// A `--config-path` was given and does not name a file.
    #[error("cannot find the config file {path}")]
    ConfigPathNotFound {
        /// The path that was given.
        path: String,
    },

    /// A file could not be read.
    #[error("cannot read {path}")]
    Read {
        /// The file that could not be read.
        path: String,
        /// The underlying error.
        #[source]
        source: io::Error,
    },

    /// The repo could not be walked: its root could not be read, or an ignore file is broken. A
    /// directory below the root that could not be read is skipped, not an error.
    #[error("cannot walk {root}")]
    Walk {
        /// The repo root being walked.
        root: String,
        /// The underlying error, which names the path when it has one.
        #[source]
        source: ignore::Error,
    },

    /// The config file is not valid TOML, YAML or JSON, or does not have the shape deslag expects.
    #[error("cannot parse {path}")]
    Parse {
        /// The config file that could not be parsed.
        path: String,
        /// The underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The config is written for a schema this build does not read.
    #[error(
        "{path} declares schema_version {found}, but this deslag reads schema_version {supported}; \
         upgrade deslag"
    )]
    SchemaVersion {
        /// The config file.
        path: String,
        /// The version the file declares.
        found: NonZeroU32,
        /// The newest version this build reads.
        supported: NonZeroU32,
    },

    /// The config is written for an older schema, which `deslag update` rewrites.
    #[error(
        "{path} is schema {found} and this deslag reads schema {supported}; run `deslag update`, \
         which rewrites it"
    )]
    OldSchema {
        /// The config file.
        path: String,
        /// The version the file declares.
        found: NonZeroU32,
        /// The version this build reads.
        supported: NonZeroU32,
    },

    /// The old text of a config that `deslag update` could not rewrite sits beside it, so its edits
    /// by hand have not been checked.
    #[error(
        "{path} has not been checked: {copy}, the text it had at schema {found}, sits beside it; \
         run `{rerun}`, which checks that {path} means what {copy} meant and removes the copy"
    )]
    UncheckedCopy {
        /// The config file.
        path: String,
        /// The copy of its old text.
        copy: String,
        /// The schema the copy is of.
        found: NonZeroU32,
        /// The command that checks it, with the `--config-path` the run was given.
        rerun: String,
    },

    /// Where deslag keeps the old text of a config there is a directory, so nothing can have checked
    /// the edits made by hand, and none can be.
    #[error(
        "{path} has not been checked: {copy}, where deslag keeps the text it had at schema \
         {found}, is a directory; remove it by hand, then run `{rerun}`"
    )]
    CopyIsDirectory {
        /// The config file.
        path: String,
        /// The directory.
        copy: String,
        /// The schema the copy would be of.
        found: NonZeroU32,
        /// The command to run after.
        rerun: String,
    },

    /// The config was last updated by a later deslag than this one.
    #[error(
        "{path} was last updated by deslag {stamp}, and this is deslag {current}; upgrade deslag"
    )]
    NewerStamp {
        /// The config file.
        path: String,
        /// The `deslag_version` the file declares.
        stamp: semver::Version,
        /// The version of this deslag.
        current: semver::Version,
    },

    /// A glob pattern in the config is not a valid pattern.
    #[error("invalid glob pattern {pattern:?} in {path}")]
    Glob {
        /// The config file holding the pattern.
        path: String,
        /// The pattern as written in the config.
        pattern: String,
        /// The underlying error.
        #[source]
        source: globset::Error,
    },

    /// A lint setting in the config has a value the lint cannot use.
    #[error("invalid setting in {path}: {message}")]
    Setting {
        /// The config file.
        path: String,
        /// What is wrong with it.
        message: String,
    },

    /// `deslag explain` was given a path it cannot explain.
    #[error("cannot explain {path}: {problem}")]
    Explain {
        /// The path, as given or, once found, relative to the repo root.
        path: String,
        /// Why it cannot be explained.
        problem: String,
    },

    /// `deslag fix` was given a path it cannot fix, or a lint's edits to a file do not settle.
    #[error("cannot fix {path}: {problem}")]
    Fix {
        /// The path, as given or, once found, relative to the repo root.
        path: String,
        /// Why it cannot be fixed.
        problem: String,
    },

    /// `deslag update` cannot make the change to the config, and has not written the file.
    #[error("cannot update {path}: {problem}")]
    Update {
        /// The config file.
        path: String,
        /// Why not, with the edits to make by hand and the command to run again when it has them.
        problem: String,
    },

    /// `deslag init` found a config, or more than one in one directory, and did not write a file.
    #[error(
        "found the config {found}, and deslag init writes one only where there is none; run \
         `deslag instructions lints` for the lints it can turn on, `deslag explain <PATH>` for \
         what a file gets, and `deslag update` to bring it to this deslag"
    )]
    ConfigExists {
        /// The config found, or the configs in one directory.
        found: String,
    },

    /// `deslag init` was asked for a config in a language other than TOML, the one it writes.
    #[error("deslag init writes TOML, so the config it writes ends .toml, and {path} does not")]
    InitFormat {
        /// The `--config-path` given.
        path: String,
    },

    /// `deslag init` was asked for a config where `deslag check` run from the same directory
    /// would not look for it.
    #[error(
        "deslag init writes only where deslag check finds a config, and {path} is not such a \
         place from here; use one of: {allowed}"
    )]
    InitPath {
        /// The `--config-path` given.
        path: String,
        /// The paths that would do, from the current directory.
        allowed: String,
    },

    /// A file could not be written.
    #[error("cannot write {path}")]
    Write {
        /// The file that could not be written.
        path: String,
        /// The underlying error.
        #[source]
        source: io::Error,
    },

    /// `--base` or `--diff` cannot read the change from its base: git is missing, the root is in
    /// no work tree, or the base does not name a commit that shares history with HEAD.
    #[error("cannot diff against {base}: {problem}")]
    Change {
        /// The base as given.
        base: String,
        /// Why not.
        problem: String,
    },
}

impl Error {
    /// The error and each error under it, joined as the binary prints them.
    pub(crate) fn chain(&self) -> String {
        let mut text = self.to_string();
        let mut under = std::error::Error::source(self);
        while let Some(cause) = under {
            text.push_str(&format!(": {cause}"));
            under = cause.source();
        }
        text
    }
}
