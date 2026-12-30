//! The `[yaml]` section: which files are YAML, which of their comments are read, and which lint
//! settings apply to each of them.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::allow::AllowFile;
use crate::config::lints::Lints;
use crate::config::section::{OverrideFile, Parts};
use crate::document::{Reader, Stack, Surface};

/// The name of the section, which is also its key in the config.
pub(super) const NAME: &str = "yaml";

/// The extension of the files the section reads, which every glob it writes must end in.
pub(super) const EXTENSIONS: &[&str] = &["yml", "yaml"];

/// The patterns `[yaml]` selects when it does not name its own.
pub const DEFAULT_GLOBS: &[&str] = &["*.yml", "*.yaml"];

/// The kinds of comment `[yaml]` can read. YAML does not have doc comments, so `doc_comment` is not
/// a value, and a config that writes it is told so.
// The variant is not given a doc comment, which would turn the schema's list of values into a list
// of branches. The `surfaces` key says what it is.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum YamlSurface {
    Comment,
}

/// The `[yaml]` section as it is written on disk.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct YamlFile {
    /// The files this section lints. Each pattern must end in `.yml` or `.yaml`.
    #[serde(default)]
    #[schemars(extend("default" = DEFAULT_GLOBS))]
    #[schemars(extend("since" = "0.0.8"))]
    globs: Option<Vec<String>>,
    /// The comments this section reads, the rest of a YAML file being left alone. `comment` is
    /// the `#` lines, whole-line or after a value, read as plain text. A `#` inside a quoted or
    /// block scalar is part of the value and is not read, except that `run_blocks` reads the
    /// comments of a `run: |` script. YAML does not have another kind of comment, so `comment` is
    /// the only value.
    #[serde(default)]
    #[schemars(extend("default" = ["comment"]))]
    #[schemars(extend("since" = "0.0.8"))]
    surfaces: Option<Vec<YamlSurface>>,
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
    /// end in `.yml` or `.yaml`. A file the walk skips stays skipped, and nothing re-includes one.
    /// Only a human adds an exclude; never add one to make a check pass.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    exclude: Vec<String>,
    // After `exclude` for the same reason.
    /// The sentences of these files that stay as written, each exempted from one lint. Only a
    /// human writes an entry. `deslag instructions lints` says how to write one.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    allow: Vec<AllowFile>,
    // After `allow` for the same reason.
    /// Whether to also read the shell comments in `run: |` blocks, such as the steps of a GitHub
    /// workflow. A block whose `shell:`, or the `defaults.run.shell` over it, names PowerShell,
    /// `cmd` or Python is left alone. Overrides cannot change it.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.9"))]
    run_blocks: bool,
}

impl YamlFile {
    /// The section as the compiler reads it.
    pub(super) fn into_parts(self) -> Parts {
        let surfaces = self
            .surfaces
            .unwrap_or_else(|| vec![YamlSurface::Comment])
            .into_iter()
            .map(|YamlSurface::Comment| Surface::Comment)
            .collect();
        Parts {
            globs: self.globs,
            exclude: self.exclude,
            default_globs: DEFAULT_GLOBS,
            extensions: Some(EXTENSIONS),
            file_names: &[],
            stack: Stack::new(Reader::Yaml {
                surfaces,
                run_blocks: self.run_blocks,
            }),
            lints: self.lints,
            overrides: self.overrides,
            allow: self.allow,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::config::{Config, ConfigSource, init};
    use crate::document::{Reader, Stack, Surface};

    fn load(text: &str) -> Result<Config, Error> {
        Config::parse(text, "deslag.toml".into(), ConfigSource::Explicit)
    }

    /// What the `[yaml]` section of `config` reads its files with.
    fn stack(config: &Config) -> &Stack {
        let sections = config.sections();
        let yaml = sections
            .iter()
            .find(|section| section.name() == super::NAME);
        &yaml.expect("a [yaml] section").stack
    }

    #[test]
    fn scripts_are_read_only_when_the_section_says_so_and_init_says_so() {
        let reads = |run_blocks| {
            Stack::new(Reader::Yaml {
                surfaces: vec![Surface::Comment],
                run_blocks,
            })
        };
        let written = init::everything(&crate::version::current_release());
        for (text, run_blocks) in [
            ("schema_version = 2\n[yaml]\n", false),
            ("schema_version = 2\n[yaml]\nrun_blocks = false\n", false),
            ("schema_version = 2\n[yaml]\nrun_blocks = true\n", true),
            (&written, true),
        ] {
            let config = load(text).expect("a config");
            assert_eq!(stack(&config), &reads(run_blocks), "{text}");
        }
    }

    #[test]
    fn explain_says_that_scripts_are_read_unless_no_surface_is() {
        for (keys, said) in [
            ("", "comment as plain"),
            (
                "run_blocks = true",
                "comment as plain, with the shell comments of run blocks",
            ),
            ("run_blocks = true\nsurfaces = []", "nothing"),
        ] {
            let config = load(&format!("schema_version = 2\n[yaml]\n{keys}\n"));
            assert_eq!(stack(&config.expect("a config")).reads_as(), said);
        }
    }

    #[test]
    fn an_override_cannot_change_whether_scripts_are_read() {
        let text =
            "schema_version = 2\n[[yaml.overrides]]\nglobs = [\"a.yml\"]\nrun_blocks = true\n";
        let error = load(text).expect_err("an unknown field");
        let cause = std::error::Error::source(&error).expect("a cause");
        let said = cause.to_string();
        assert!(said.contains("unknown field `run_blocks`"), "{said}");
    }
}
