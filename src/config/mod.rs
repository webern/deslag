//! The config: its shape, and the settings it gives each file.
//!
//! The file is versioned, then split into one section per kind of file deslag lints: `[md]`, and
//! one for the comments of each language, such as `[rust]`. A section says which files it covers,
//! the settings of each lint for all of them, and overrides for the files matching a pattern:
//!
//! ```toml
//! schema_version = 2
//! deslag_version = "0.0.1"
//!
//! [md]
//! globs = ["*.md"]
//!
//! [md.lints.max_size_bytes]
//! value = 20000
//!
//! [md.lints.max_emphasis]
//! free_spans = 2
//! max_percent = 1.0
//!
//! [[md.overrides]]
//! globs = ["AGENTS.md"]
//! lints.max_size_bytes.value = 8000
//! ```
//!
//! The same shape may be written in YAML or JSON instead; the file's extension says which.
//!
//! `schema_version` is the format of the file. `deslag_version` is the release of deslag that last
//! onboarded or updated the config, its stamp. A config with no stamp is taken to be from the
//! baseline release. A stamp newer than the running deslag is refused, as a later schema is. An
//! older schema is refused too, with the advice to run `deslag update`, which rewrites it.
//!
//! [`search`] finds the file, [`section`] compiles a section, a module such as [`md`] or [`rust`]
//! holds the section of its name, and [`lints`] the settings of each lint.
//! [`allow`] holds the entries that exempt one sentence, line or paragraph from a lint. [`init`]
//! writes a config where there is none, and [`update`] is the one thing that edits one:
//! [`migrate`] rewrites one of an older schema, and [`edit`] makes the edits to its text.
//! [`paths`] walks the schema for the path of every setting.

pub mod allow;
pub mod cpp;
pub mod edit;
pub mod go;
pub mod init;
pub mod lints;
pub mod make;
pub mod md;
pub mod migrate;
pub mod paths;
pub mod python;
pub mod redirect;
pub mod rust;
pub mod search;
pub mod section;
pub mod shell;
pub mod toml;
pub mod update;
mod v1;
pub mod yaml;

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};

use crate::Error;
use crate::glob::Pattern;
use crate::version::{BASELINE, Version, current_release, parse_release};

pub use allow::{Allow, Names};
pub use lints::{
    BannedChars, BannedPhrases, CharGroups, DenialTail, Density, Lints, MaxEmphasis, MaxSizeBytes,
    Merge, NotAtAll, PossessiveOwn, RepoLayout, RepoPaths, TableWidth, VerbsNoNouns, VerbsNothing,
};
pub use redirect::{REDIRECTS, Redirect, Used};
pub use search::{
    CANONICAL_CONFIG_STEMS, CONFIG_EXTENSIONS, ConfigFormat, ConfigSource, Located,
    canonical_config_paths, locate,
};
pub use section::Section;

/// The sections other than `[md]`, each with the extensions and the file names of the files it
/// reads.
const SECTION_FILES: &[(&str, &[&str], &[&str])] = &[
    (rust::NAME, rust::EXTENSIONS, &[]),
    (cpp::NAME, cpp::EXTENSIONS, &[]),
    (toml::NAME, toml::EXTENSIONS, &[]),
    (make::NAME, make::EXTENSIONS, make::FILE_NAMES),
    (yaml::NAME, yaml::EXTENSIONS, &[]),
    (python::NAME, python::EXTENSIONS, &[]),
    (go::NAME, go::EXTENSIONS, &[]),
    (shell::NAME, shell::EXTENSIONS, shell::FILE_NAMES),
];

/// The section other than `[md]` that reads files such as `rel_path`, with the files it reads, as
/// a message names them: `.rs files`, or `files named Makefile`.
fn reading_section(rel_path: &str) -> Option<(&'static str, String)> {
    let path = Path::new(rel_path);
    let extension = path.extension().and_then(|extension| extension.to_str());
    let file_name = path.file_name().and_then(|name| name.to_str());
    SECTION_FILES.iter().find_map(|(name, extensions, names)| {
        if let Some(extension) = extension.filter(|extension| extensions.contains(extension)) {
            Some((*name, format!(".{extension} files")))
        } else {
            file_name
                .filter(|file_name| names.contains(file_name))
                .map(|file_name| (*name, format!("files named {file_name}")))
        }
    })
}

/// The config schema this build of deslag reads.
///
/// Schema 2 makes the config name everything deslag fails on. Against schema 1:
///
/// | In schema 1                                          | In schema 2                               |
/// | ---------------------------------------------------- | ----------------------------------------- |
/// | `banned_phrases.groups.<g> = bool`, default true     | no `groups` key; unknown fields refused   |
/// | an empty `banned_phrases` table bans the catalogue   | does not ban a phrase; `ban` is the list  |
/// | a `ban` value `""` means "delete it"                 | means no advice: the standard message     |
/// | `banned_chars.groups.<g>`, default true but `emoji`  | the same keys, every default `false`      |
/// | an empty `banned_chars` table bans 11 groups         | does not ban a group                      |
/// | `allow` turns one catalogue phrase off               | `allow` keeps its other two uses          |
///
/// A key being added does not change the schema, and neither does a rename, or a removal whose old
/// value is simply ignored: those are a [`Redirect`], which reads the old key, warns, and keeps the
/// version. A bump is for a change to what a config already written means, such as a default that
/// flips or a table whose empty form means something new. A bump is made like this:
///
/// - the reader of the old schema is frozen as a module, such as `v1`, never edited again;
/// - a step in [`migrate`] reads a config of the old schema through it, rewrites the text in the
///   words of the new schema, and keeps the result only if it means what the old text did;
/// - `Config::parse` refuses a config of an older schema, saying to run `deslag update`, which
///   runs the steps;
/// - each frozen config under `tests/configs/` of an older schema has its migrated text beside it,
///   `config.migrated.toml`, written by `deslag update` and given its line in `hashes`, and
///   `tests/frozen.rs` holds the step to it in each language.
///
/// A config written for a later schema than this is refused rather than half understood.
pub const SCHEMA_VERSION: NonZeroU32 = NonZeroU32::new(2).expect("2 is not zero");

/// The config file as it is written on disk.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "deslag config")]
struct ConfigFile {
    /// The schema the file is written against, which is the one this build reads. `deslag update`
    /// rewrites a config of an older schema; a later one is refused.
    #[schemars(range(min = SCHEMA_VERSION.get(), max = SCHEMA_VERSION.get()))]
    #[schemars(extend("since" = "0.0.1"))]
    schema_version: NonZeroU32,
    /// The Markdown section.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    md: md::MdFile,
    /// The deslag that last onboarded or updated this config, as a release such as "0.0.1". When
    /// it is missing the config is taken to be from 0.0.1. It may not be later than the deslag
    /// that reads the file.
    #[serde(default, deserialize_with = "stamp_text")]
    #[expect(
        dead_code,
        reason = "read from `Head` before this parse; here for the schema"
    )]
    #[schemars(extend("since" = "0.0.1"))]
    deslag_version: Option<String>,
    /// The Rust section. A config without one does not read any Rust file.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    rust: Option<rust::RustFile>,
    /// The C and C++ section. A config without one does not read any C or C++ file.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    cpp: Option<cpp::CppFile>,
    /// The TOML section. A config without one does not read any TOML file.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    toml: Option<toml::TomlFile>,
    /// The Makefile section. A config without one does not read any Makefile.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    make: Option<make::MakeFile>,
    /// The YAML section. A config without one does not read any YAML file.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.8"))]
    yaml: Option<yaml::YamlFile>,
    /// The Python section. A config without one does not read any Python file.
    #[serde(default)]
    #[schemars(extend("since" = "next"))]
    python: Option<python::PythonFile>,
    /// The Go section. A config without one does not read any Go file.
    #[serde(default)]
    #[schemars(extend("since" = "next"))]
    go: Option<go::GoFile>,
    /// The shell section. A config without one does not read any shell script.
    #[serde(default)]
    #[schemars(extend("since" = "next"))]
    shell: Option<shell::ShellFile>,
}

/// What `Config::parse` reads of a config before the rest: the two keys that decide whether deslag
/// can read it at all, and the place of each section.
///
/// It does not refuse any unknown key, so a config from a later deslag, which may hold keys this
/// one has never heard of, reports that it is from a later deslag and not the first of those keys.
///
/// The sections are here for the config written as a JSON array, which serde reads by position.
/// The fields must be in the order of [`ConfigFile`]'s, or the array reads differently in the two
/// structs. A section that is added goes after `deslag_version`, in both, so that an array written
/// before it keeps its positions.
#[derive(Debug, Deserialize)]
struct Head {
    #[serde(default)]
    schema_version: Option<NonZeroU32>,
    /// Never read. It holds the place of `md` in `ConfigFile`, so a config written as a JSON
    /// array, which serde reads by position, lines up with it.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    md: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "stamp_text")]
    deslag_version: Option<String>,
    /// Never read. It holds the place of `rust` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    rust: Option<IgnoredAny>,
    /// Never read. It holds the place of `cpp` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    cpp: Option<IgnoredAny>,
    /// Never read. It holds the place of `toml` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    toml: Option<IgnoredAny>,
    /// Never read. It holds the place of `make` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    make: Option<IgnoredAny>,
    /// Never read. It holds the place of `yaml` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    yaml: Option<IgnoredAny>,
    /// Never read. It holds the place of `python` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    python: Option<IgnoredAny>,
    /// Never read. It holds the place of `go` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    go: Option<IgnoredAny>,
    /// Never read. It holds the place of `shell` in `ConfigFile`.
    #[serde(default)]
    #[expect(dead_code, reason = "holds a position, never read")]
    shell: Option<IgnoredAny>,
}

/// The schema version and the stamp at the head of `text`, the config at `path_string` written in
/// `format`; or the error that a config of a later schema, or stamped by a later release than
/// `running`, is.
fn versions(
    text: &str,
    format: ConfigFormat,
    path_string: &str,
    running: &semver::Version,
) -> Result<(Option<NonZeroU32>, Option<semver::Version>), Error> {
    let parse_error = |source| Error::Parse {
        path: path_string.to_string(),
        source,
    };
    // The versions come first, so a config from a later deslag says so, whatever else in it
    // this deslag does not know. When the head cannot be read, the error is the whole file's,
    // which words it best; the head's error stands only if the file reads.
    let head: Head = match deserialize(text, format) {
        Ok(head) => head,
        Err(head_error) => {
            let error = deserialize::<ConfigFile>(text, format)
                .err()
                .unwrap_or(head_error);
            return Err(parse_error(error));
        }
    };
    match head.schema_version {
        Some(found) if found > SCHEMA_VERSION => {
            return Err(Error::SchemaVersion {
                path: path_string.to_string(),
                found,
                supported: SCHEMA_VERSION,
            });
        }
        _ => {}
    }
    let stamp = head
        .deslag_version
        .map(|text| parse_stamp(&text, path_string))
        .transpose()?;
    match &stamp {
        Some(stamp) if stamp > running => {
            return Err(Error::NewerStamp {
                path: path_string.to_string(),
                stamp: stamp.clone(),
                current: running.clone(),
            });
        }
        _ => {}
    }
    Ok((head.schema_version, stamp))
}

/// Refuses `text`, the config at `path`, as [`Config::parse_at`] does when it is of a later schema
/// or stamped by a later release than `running`. `deslag update` asks this before it rewrites a
/// config of an older schema.
pub(crate) fn refuse_later(
    text: &str,
    path: &Path,
    running: &semver::Version,
) -> Result<(), Error> {
    let path_string = path.display().to_string();
    let format = ConfigFormat::of(path).ok_or_else(|| Error::ConfigFormat {
        path: path_string.clone(),
    })?;
    versions(text, format, &path_string, running).map(drop)
}

/// The `schema_version` of `text`, a config written in `format`; or `None` when the text does not
/// hold a `schema_version` or its head does not read.
pub(crate) fn schema_of(text: &str, format: ConfigFormat) -> Option<NonZeroU32> {
    deserialize::<Head>(text, format).ok()?.schema_version
}

/// The `deslag_version` key as text, with an error that names the key whatever the language.
fn stamp_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer).map_err(|error| {
        serde::de::Error::custom(format!("deslag_version must be a string: {error}"))
    })
}

/// The JSON schema of the config file, which describes every key it may hold. It serves TOML and
/// YAML configs as well as JSON ones.
pub fn schema() -> serde_json::Value {
    // Draft 7 is the one the most editors read.
    SchemaSettings::draft07()
        .into_generator()
        .into_root_schema_for::<ConfigFile>()
        .to_value()
}

/// `text` read as a `T` written in `format`.
fn deserialize<T: DeserializeOwned>(
    text: &str,
    format: ConfigFormat,
) -> Result<T, Box<dyn std::error::Error + Send + Sync>> {
    Ok(match format {
        ConfigFormat::Toml => ::toml::from_str(text)?,
        ConfigFormat::Yaml => serde_saphyr::from_str(text)?,
        ConfigFormat::Json => serde_json::from_str(text)?,
    })
}

/// A loaded config file.
#[derive(Debug)]
pub struct Config {
    path: PathBuf,
    source: ConfigSource,
    schema_version: NonZeroU32,
    stamp: Option<semver::Version>,
    running: semver::Version,
    sections: Vec<Section>,
    warnings: Vec<String>,
    redirected: Vec<Used>,
}

impl Config {
    /// Finds and loads the config for the repo rooted at `root`.
    ///
    /// `explicit` is a `--config-path`: when it is given, it is the only place looked at, and it
    /// is resolved against the current directory.
    pub fn load(root: &Path, explicit: Option<&Path>) -> Result<Config, Error> {
        Config::load_text(root, explicit).map(|(config, _)| config)
    }

    /// Finds and loads the config as [`Config::load`] does, and gives the text it was read from too,
    /// for a caller that edits it.
    pub fn load_text(root: &Path, explicit: Option<&Path>) -> Result<(Config, String), Error> {
        Config::load_text_at(root, explicit, &current_release())
    }

    /// [`Config::load_text`] for a deslag whose release is `running`.
    pub fn load_text_at(
        root: &Path,
        explicit: Option<&Path>,
        running: &semver::Version,
    ) -> Result<(Config, String), Error> {
        let (path, source) = search::find(root, explicit)?;

        let text = std::fs::read_to_string(&path).map_err(|source| Error::Read {
            path: path.display().to_string(),
            source,
        })?;
        let config = Config::parse_at(&text, path.clone(), source, running)?;
        // A copy of the old text beside a config of this schema is there because `deslag update`
        // could not rewrite the config, and nothing has checked the edits made by hand.
        if let Some((copy, found)) = migrate::copy_beside(&path) {
            let (path, copy) = (path.display().to_string(), copy.display().to_string());
            let rerun = update::rerun(explicit, None);
            return Err(if std::path::Path::new(&copy).is_dir() {
                Error::CopyIsDirectory {
                    path,
                    copy,
                    found,
                    rerun,
                }
            } else {
                Error::UncheckedCopy {
                    path,
                    copy,
                    found,
                    rerun,
                }
            });
        }
        Ok((config, text))
    }

    /// Parses `text`, the contents of the config at `path`, in the language its extension names.
    pub fn parse(text: &str, path: PathBuf, source: ConfigSource) -> Result<Config, Error> {
        Config::parse_at(text, path, source, &current_release())
    }

    /// [`Config::parse`] for a deslag whose release is `running`, which is what a stamp may not be
    /// newer than. The binary is always the release it was built as; a caller that asks what some
    /// other release would do passes that release, and nothing is read from the environment.
    pub fn parse_at(
        text: &str,
        path: PathBuf,
        source: ConfigSource,
        running: &semver::Version,
    ) -> Result<Config, Error> {
        let path_string = path.display().to_string();
        let format = ConfigFormat::of(&path).ok_or_else(|| Error::ConfigFormat {
            path: path_string.clone(),
        })?;
        let parse_error = |source| Error::Parse {
            path: path_string.clone(),
            source,
        };

        let (schema_version, stamp) = versions(text, format, &path_string, running)?;
        let old_schema = schema_version.filter(|found| *found < SCHEMA_VERSION);
        // An older schema means something else by text this one reads, so it is not read.
        if let Some(found) = old_schema {
            return Err(Error::OldSchema {
                path: path_string,
                found,
                supported: SCHEMA_VERSION,
            });
        }

        let file: ConfigFile = deserialize(text, format).map_err(parse_error)?;

        // The one list of sections: redirects move settings in it, then it is compiled.
        let mut written = vec![(md::NAME, file.md.into_parts())];
        written.extend(file.rust.map(|rust| (rust::NAME, rust.into_parts())));
        written.extend(file.cpp.map(|cpp| (cpp::NAME, cpp.into_parts())));
        written.extend(file.toml.map(|toml| (toml::NAME, toml.into_parts())));
        written.extend(file.make.map(|make| (make::NAME, make.into_parts())));
        written.extend(file.yaml.map(|yaml| (yaml::NAME, yaml.into_parts())));
        written.extend(
            file.python
                .map(|python| (python::NAME, python.into_parts())),
        );
        written.extend(file.go.map(|go| (go::NAME, go.into_parts())));
        written.extend(file.shell.map(|shell| (shell::NAME, shell.into_parts())));
        let applied = redirect::apply(&mut written, &path_string)?;
        let sections = written
            .into_iter()
            .map(|(name, parts)| Section::compile(name, parts, &path_string))
            .collect::<Result<Vec<_>, Error>>()?;

        Ok(Config {
            path,
            source,
            schema_version: file.schema_version,
            stamp,
            running: running.clone(),
            sections,
            warnings: applied.warnings,
            redirected: applied.used,
        })
    }

    /// The file this config was read from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How the file was found.
    pub fn source(&self) -> ConfigSource {
        self.source
    }

    /// The schema the file declared.
    pub fn schema_version(&self) -> NonZeroU32 {
        self.schema_version
    }

    /// The deslag version the file declares, if it declares one.
    pub fn stamp(&self) -> Option<&semver::Version> {
        self.stamp.as_ref()
    }

    /// The release of deslag that read this file, which its stamp may not be newer than.
    pub fn running(&self) -> &semver::Version {
        &self.running
    }

    /// The release of deslag this config was last updated by: its stamp, or the baseline release
    /// when it does not have a stamp. Never [`Version::Next`].
    pub fn deslag_version(&self) -> Version {
        Version::Release(self.stamp.clone().unwrap_or(BASELINE))
    }

    /// What the file holds that deslag reads and ignores, one line each, for the command line to
    /// print.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The redirects the file used, each with the tables that set it: the settings it names that
    /// were renamed or removed.
    pub fn redirected(&self) -> &[Used] {
        &self.redirected
    }

    /// Every section, in the order of the config.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The section that selects `rel_path`, if one does. A file is read one way, so more than one
    /// section selecting it is an error that names every one.
    pub fn sole_section_for(&self, rel_path: &str) -> Result<Option<&Section>, Error> {
        let selecting: Vec<&Section> = self
            .sections
            .iter()
            .filter(|section| section.selects(rel_path))
            .collect();
        let who = match selecting.as_slice() {
            [] => return Ok(None),
            [only] => return Ok(Some(*only)),
            [first, second] => format!("both [{}] and [{}]", first.name(), second.name()),
            [init @ .., last] => {
                let init: Vec<String> = init
                    .iter()
                    .map(|section| format!("[{}]", section.name()))
                    .collect();
                format!("{} and [{}]", init.join(", "), last.name())
            }
        };
        Err(Error::Setting {
            path: self.path.display().to_string(),
            message: format!(
                "{rel_path} is selected by {who}; narrow their globs so that one of them selects \
                 it, or exclude it from one of them"
            ),
        })
    }

    /// The section to read `rel_path` with when it is named on its own, as `check_file` is: the one
    /// that selects it, else the section that reads files of its extension or name, else `[md]`,
    /// which reads whatever it is given. A file of an extension or a name that a section reads,
    /// when the config does not have such a section, is an error: reading it as Markdown would be
    /// a mistake.
    pub(crate) fn section_to_read(&self, rel_path: &str) -> Result<&Section, Error> {
        if let Some(section) = self.sole_section_for(rel_path)? {
            return Ok(section);
        }
        let Some((name, what)) = reading_section(rel_path) else {
            return Ok(self.md());
        };
        self.sections
            .iter()
            .find(|section| section.name() == name)
            .ok_or_else(|| Error::Setting {
                path: self.path.display().to_string(),
                message: format!("no section reads {what}; add a [{name}] section to the config"),
            })
    }

    /// The name of the first section whose `exclude` drops `rel_path`, and the pattern that does.
    pub(crate) fn excluded_by(&self, rel_path: &str) -> Option<(&'static str, &Pattern)> {
        self.sections.iter().find_map(|section| {
            section
                .excluded_by(rel_path)
                .map(|pattern| (section.name(), pattern))
        })
    }

    /// Why no section selects `rel_path`, as a line for `deslag explain` to print: the section
    /// whose exclude drops it and the pattern, else the section that reads files of its extension
    /// or name and whether the config has it.
    pub(crate) fn unselected(&self, rel_path: &str) -> String {
        if let Some((name, pattern)) = self.excluded_by(rel_path) {
            return format!("no section; [{name}] excludes it by {:?}", pattern.as_str());
        }
        match reading_section(rel_path) {
            None => "no section, so deslag check never reads it".to_string(),
            Some((name, what)) if self.sections.iter().any(|s| s.name() == name) => {
                format!("no section; [{name}] reads {what} but its globs leave this one out")
            }
            Some((name, what)) => {
                format!("no section; add a [{name}] section to read {what}")
            }
        }
    }

    /// Whether any section holds an `allow` entry.
    pub fn has_allow(&self) -> bool {
        self.sections
            .iter()
            .any(|section| !section.allow().is_empty())
    }

    /// The `[md]` section, which every config has.
    pub fn md(&self) -> &Section {
        self.sections
            .iter()
            .find(|section| section.name() == md::NAME)
            .expect("every config compiles the [md] section")
    }
}

/// The release a `deslag_version` of `text` names, by the parser `--since` uses, so the two cannot
/// disagree about what a release is.
fn parse_stamp(text: &str, path: &str) -> Result<semver::Version, Error> {
    parse_release(text).map_err(|error| Error::Setting {
        path: path.to_string(),
        message: format!("deslag_version {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::lints::Lints;
    use crate::config::section::Parts;
    use crate::document::{Fences, Reader, Stack};

    /// Reads `text` as a deslag of release 1.0.0 would, so that the stamps written here are never
    /// newer than the reader, whatever version the crate is at.
    fn load_json(text: &str) -> Config {
        let running = semver::Version::new(1, 0, 0);
        Config::parse_at(
            text,
            PathBuf::from("deslag.json"),
            ConfigSource::Explicit,
            &running,
        )
        .unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    /// A config written as a JSON array is read by position, in `Head` and in `ConfigFile`. A field
    /// in one and not in the other, or in another order, moves the stamp.
    #[test]
    fn a_json_array_reads_the_stamp_where_head_and_the_file_agree_it_is() {
        let config = load_json(r#"[2, {}, "0.0.1"]"#);
        assert_eq!(config.stamp(), Some(&semver::Version::new(0, 0, 1)));
        assert_eq!(load_json("[2, {}]").stamp(), None);
        assert_eq!(load_json("[2]").sections().len(), 1);
    }

    /// A section added after `deslag_version` keeps the positions of an array written before it.
    #[test]
    fn a_json_array_reads_the_rust_section_after_the_stamp() {
        let config = load_json(r#"[2, {}, "0.0.1", {"lints": {"density": {}}}]"#);
        assert_eq!(config.stamp(), Some(&semver::Version::new(0, 0, 1)));
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "rust"]);
        assert!(config.sections()[1].lints_for("a.rs").density.is_some());
    }

    /// The C and C++ section follows the Rust one in an array, so an array written before either
    /// keeps its positions.
    #[test]
    fn a_json_array_reads_the_cpp_section_after_the_rust_section() {
        let config = load_json(r#"[2, {}, "0.0.1", null, {"lints": {"density": {}}}]"#);
        assert_eq!(config.stamp(), Some(&semver::Version::new(0, 0, 1)));
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "cpp"]);
        assert!(config.sections()[1].lints_for("a.c").density.is_some());
        let both = load_json(r#"[2, {}, "0.0.1", {}, {}]"#);
        let names: Vec<&str> = both.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "rust", "cpp"]);
    }

    /// The Makefile section follows the TOML one in an array.
    #[test]
    fn a_json_array_reads_the_make_section_after_the_toml_section() {
        let config = load_json(r#"[2, {}, "0.0.1", null, null, null, {"lints": {"density": {}}}]"#);
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "make"]);
        assert!(config.sections()[1].lints_for("Makefile").density.is_some());
    }

    /// The TOML section follows the C and C++ one in an array.
    #[test]
    fn a_json_array_reads_the_toml_section_after_the_cpp_section() {
        let config = load_json(r#"[2, {}, "0.0.1", null, null, {"lints": {"density": {}}}]"#);
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "toml"]);
        assert!(config.sections()[1].lints_for("a.toml").density.is_some());
    }

    /// The YAML section follows the Makefile one in an array.
    #[test]
    fn a_json_array_reads_the_yaml_section_after_the_make_section() {
        let config =
            load_json(r#"[2, {}, "0.0.1", null, null, null, null, {"lints": {"density": {}}}]"#);
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "yaml"]);
        assert!(config.sections()[1].lints_for("a.yml").density.is_some());
    }

    /// The Python section follows the YAML one in an array.
    #[test]
    fn a_json_array_reads_the_python_section_after_the_yaml_section() {
        let config = load_json(
            r#"[2, {}, "0.0.1", null, null, null, null, null, {"lints": {"density": {}}}]"#,
        );
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "python"]);
        assert!(config.sections()[1].lints_for("a.py").density.is_some());
    }

    /// The Go section follows the Python one in an array.
    #[test]
    fn a_json_array_reads_the_go_section_after_the_python_section() {
        let config = load_json(
            r#"[2, {}, "0.0.1", null, null, null, null, null, null, {"lints": {"density": {}}}]"#,
        );
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "go"]);
        assert!(config.sections()[1].lints_for("a.go").density.is_some());
    }

    /// The shell section follows the Go one in an array.
    #[test]
    fn a_json_array_reads_the_shell_section_after_the_go_section() {
        let config = load_json(
            r#"[2, {}, "0.0.1", null, null, null, null, null, null, null, {"lints": {"density": {}}}]"#,
        );
        let names: Vec<&str> = config.sections().iter().map(Section::name).collect();
        assert_eq!(names, ["md", "shell"]);
        assert!(config.sections()[1].lints_for("a.sh").density.is_some());
    }

    /// Every section that selects a file is named, not only the first two.
    #[test]
    fn a_file_that_three_sections_select_names_all_three() {
        let everything = |name| {
            let parts = Parts {
                globs: Some(vec!["**".to_string()]),
                exclude: Vec::new(),
                default_globs: &[],
                extensions: None,
                file_names: &[],
                stack: Stack::new(Reader::Markdown {
                    fences: Fences::default(),
                }),
                lints: Lints::default(),
                overrides: Vec::new(),
                allow: Vec::new(),
            };
            Section::compile(name, parts, "deslag.toml").expect("a section")
        };
        let config = Config {
            sections: vec![everything("md"), everything("rust"), everything("cpp")],
            ..load_json("[2]")
        };
        let said = config
            .sole_section_for("a.c")
            .expect_err("three sections select it")
            .to_string();
        assert!(
            said.contains("a.c is selected by [md], [rust] and [cpp];"),
            "{said}"
        );
    }

    fn load_toml(text: &str) -> Config {
        Config::parse(
            &format!("schema_version = 2\n{text}"),
            PathBuf::from("deslag.toml"),
            ConfigSource::Explicit,
        )
        .unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    /// Two sections that select a file are told to exclude it from one, and doing so settles it.
    #[test]
    fn excluding_a_file_from_one_of_two_sections_leaves_the_other_to_read_it() {
        let both = "[md]\nglobs = [\"**\"]\n[rust]\n";
        let said = load_toml(both)
            .sole_section_for("src/lib.rs")
            .expect_err("two sections select it")
            .to_string();
        assert!(
            said.contains(
                "src/lib.rs is selected by both [md] and [rust]; narrow their globs so that one \
                 of them selects it, or exclude it from one of them"
            ),
            "{said}"
        );

        let config = load_toml(&format!("{both}exclude = [\"/src/lib.rs\"]\n"));
        let md = config.sole_section_for("src/lib.rs").expect("one section");
        assert_eq!(md.map(Section::name), Some("md"));
        let config = load_toml("[md]\nglobs = [\"**\"]\nexclude = [\"*.rs\"]\n[rust]\n");
        let rust = config.sole_section_for("src/lib.rs").expect("one section");
        assert_eq!(rust.map(Section::name), Some("rust"));
    }

    /// A file named on its own is read by the section for its extension when none selects it, as
    /// before; an exclude drops it from the walk and nothing more.
    #[test]
    fn a_path_a_section_excludes_is_read_by_extension_when_named_on_its_own() {
        let config = load_toml(
            "[md]\nexclude = [\"/docs/adr/**\"]\n[rust]\nexclude = [\"/src/proto/**\"]\n",
        );
        for (path, name) in [
            ("src/proto/gen.rs", "rust"),
            ("src/lib.rs", "rust"),
            ("docs/adr/0001.md", "md"),
            ("docs/adr/notes.txt", "md"),
        ] {
            let section = config.section_to_read(path).expect("a section");
            assert_eq!(section.name(), name, "{path}");
        }
        assert!(
            config
                .sole_section_for("src/proto/gen.rs")
                .expect("ok")
                .is_none()
        );
    }

    /// The line `explain` prints for a file no section selects names an exclude that drops it.
    #[test]
    fn an_unselected_path_names_the_section_and_pattern_that_exclude_it() {
        let config = load_toml(
            "[md]\nexclude = [\"/docs/adr/**\"]\n[rust]\nexclude = [\"/src/proto/**\"]\n",
        );
        assert_eq!(
            config.unselected("src/proto/gen.rs"),
            "no section; [rust] excludes it by \"/src/proto/**\""
        );
        assert_eq!(
            config.unselected("docs/adr/0001.md"),
            "no section; [md] excludes it by \"/docs/adr/**\""
        );
        // A path no exclude touches is still told why as before.
        assert_eq!(
            config.unselected("notes.txt"),
            "no section, so deslag check never reads it"
        );
        assert_eq!(
            config.unselected("src/a.c"),
            "no section; add a [cpp] section to read .c files"
        );
    }
}
