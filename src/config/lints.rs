//! The settings of each lint, as a config section or an override sets them.
//!
//! Every lint has its own table, shaped for that lint, under a `lints` table. Every field of every
//! lint is optional, so that an override can set one field and inherit the rest: settings are
//! resolved by [`Merge`], from the least specific source to the most. An override's `off` sets a
//! lint back to unset, which `Lints::turn_off` does.
//!
//! The settings serialize back to the keys a config would hold, which is how
//! [`Lints::toml_tables`] shows them. A lint or group left unset is left out, so the schema's
//! default for a `lints` or `groups` table is an empty table rather than one of nulls.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::document::{Token, TokenKind};
use crate::lint::{self, Lint};

/// Laying a more specific set of settings over a less specific one.
pub trait Merge {
    /// Overwrites every field of `self` that `over` sets.
    fn merge(&mut self, over: &Self);
}

impl<T: Merge + Clone> Merge for Option<T> {
    fn merge(&mut self, over: &Self) {
        match (self.as_mut(), over) {
            (_, None) => {}
            (None, Some(over)) => *self = Some(over.clone()),
            (Some(under), Some(over)) => under.merge(over),
        }
    }
}

/// The settings of each lint: the `lints` table of a section and of each of its overrides.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lints {
    /// The byte budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_size_bytes: Option<MaxSizeBytes>,
    /// The limit on bold, italics and ALL CAPS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_emphasis: Option<MaxEmphasis>,
    /// The index of the repo that the file must hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub repo_layout: Option<RepoLayout>,
    /// The characters the file must not hold, such as the em dash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub banned_chars: Option<BannedChars>,
    /// The phrases the file must not hold, which the config lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub banned_phrases: Option<BannedPhrases>,
    /// The longest a paragraph or list item may be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub density: Option<Density>,
    /// That a sentence negates its verb in place of its object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.1"))]
    pub verbs_no_nouns: Option<VerbsNoNouns>,
    /// That a negation drops `at all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.3"))]
    pub not_at_all: Option<NotAtAll>,
    /// That no sentence makes `nothing` or `none` the object of its verb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.5"))]
    pub verbs_nothing: Option<VerbsNothing>,
    /// That a possessive noun is not padded with `own`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.6"))]
    pub possessive_own: Option<PossessiveOwn>,
    /// That a sentence does not end with a `not` or `never` tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "0.0.7"))]
    pub denial_tail: Option<DenialTail>,
    /// The widest a Markdown table may be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "next"))]
    pub table_width: Option<TableWidth>,
    /// That a path in a code span is in the repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("since" = "next"))]
    pub repo_paths: Option<RepoPaths>,
}

impl Lints {
    /// Whether `lint` has a table here, which is what turns it on.
    pub(crate) fn is_on(&self, lint: Lint) -> bool {
        match lint {
            Lint::MaxSizeBytes => self.max_size_bytes.is_some(),
            Lint::MaxEmphasis => self.max_emphasis.is_some(),
            Lint::RepoLayout => self.repo_layout.is_some(),
            Lint::BannedChars => self.banned_chars.is_some(),
            Lint::BannedPhrases => self.banned_phrases.is_some(),
            Lint::Density => self.density.is_some(),
            Lint::VerbsNoNouns => self.verbs_no_nouns.is_some(),
            Lint::NotAtAll => self.not_at_all.is_some(),
            Lint::VerbsNothing => self.verbs_nothing.is_some(),
            Lint::PossessiveOwn => self.possessive_own.is_some(),
            Lint::DenialTail => self.denial_tail.is_some(),
            Lint::TableWidth => self.table_width.is_some(),
            Lint::RepoPaths => self.repo_paths.is_some(),
        }
    }

    /// Sets `lint` back to unset, as if no table had set it.
    pub(crate) fn turn_off(&mut self, lint: Lint) {
        match lint {
            Lint::MaxSizeBytes => self.max_size_bytes = None,
            Lint::MaxEmphasis => self.max_emphasis = None,
            Lint::RepoLayout => self.repo_layout = None,
            Lint::BannedChars => self.banned_chars = None,
            Lint::BannedPhrases => self.banned_phrases = None,
            Lint::Density => self.density = None,
            Lint::VerbsNoNouns => self.verbs_no_nouns = None,
            Lint::NotAtAll => self.not_at_all = None,
            Lint::VerbsNothing => self.verbs_nothing = None,
            Lint::PossessiveOwn => self.possessive_own = None,
            Lint::DenialTail => self.denial_tail = None,
            Lint::TableWidth => self.table_width = None,
            Lint::RepoPaths => self.repo_paths = None,
        }
    }

    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        self.max_emphasis
            .as_ref()
            .and_then(MaxEmphasis::invalid)
            .or_else(|| self.repo_layout.as_ref().and_then(RepoLayout::invalid))
            .or_else(|| self.banned_chars.as_ref().and_then(BannedChars::invalid))
            .or_else(|| {
                self.banned_phrases
                    .as_ref()
                    .and_then(BannedPhrases::invalid)
            })
            .or_else(|| self.density.as_ref().and_then(Density::invalid))
            .or_else(|| self.table_width.as_ref().and_then(TableWidth::invalid))
            .or_else(|| self.unknown_placeholder())
    }

    /// Why a `message` is unusable: it holds a `{name}` its lint does not fill, which a report
    /// would print as written. The refusal names the placeholders the lint takes. The same lists
    /// fill the reports, so the two cannot differ.
    fn unknown_placeholder(&self) -> Option<String> {
        let messages: [(&str, Option<&String>, &[&str]); 13] = [
            (
                "max_size_bytes",
                self.max_size_bytes
                    .as_ref()
                    .and_then(|s| s.message.as_ref()),
                lint::max_size_bytes::PLACEHOLDERS,
            ),
            (
                "max_emphasis",
                self.max_emphasis.as_ref().and_then(|s| s.message.as_ref()),
                lint::max_emphasis::PLACEHOLDERS,
            ),
            (
                "repo_layout",
                self.repo_layout.as_ref().and_then(|s| s.message.as_ref()),
                lint::repo_layout::PLACEHOLDERS,
            ),
            (
                "banned_chars",
                self.banned_chars.as_ref().and_then(|s| s.message.as_ref()),
                lint::banned_chars::PLACEHOLDERS,
            ),
            (
                "banned_phrases",
                self.banned_phrases
                    .as_ref()
                    .and_then(|s| s.message.as_ref()),
                lint::banned_phrases::PLACEHOLDERS,
            ),
            (
                "density",
                self.density.as_ref().and_then(|s| s.message.as_ref()),
                lint::density::PLACEHOLDERS,
            ),
            (
                "verbs_no_nouns",
                self.verbs_no_nouns
                    .as_ref()
                    .and_then(|s| s.message.as_ref()),
                lint::verbs_no_nouns::PLACEHOLDERS,
            ),
            (
                "not_at_all",
                self.not_at_all.as_ref().and_then(|s| s.message.as_ref()),
                lint::not_at_all::PLACEHOLDERS,
            ),
            (
                "verbs_nothing",
                self.verbs_nothing.as_ref().and_then(|s| s.message.as_ref()),
                lint::verbs_nothing::PLACEHOLDERS,
            ),
            (
                "possessive_own",
                self.possessive_own
                    .as_ref()
                    .and_then(|s| s.message.as_ref()),
                lint::possessive_own::PLACEHOLDERS,
            ),
            (
                "denial_tail",
                self.denial_tail.as_ref().and_then(|s| s.message.as_ref()),
                lint::denial_tail::PLACEHOLDERS,
            ),
            (
                "table_width",
                self.table_width.as_ref().and_then(|s| s.message.as_ref()),
                lint::table_width::PLACEHOLDERS,
            ),
            (
                "repo_paths",
                self.repo_paths.as_ref().and_then(|s| s.message.as_ref()),
                lint::repo_paths::PLACEHOLDERS,
            ),
        ];
        messages.into_iter().find_map(|(lint, message, names)| {
            let unknown = lint::unknown_placeholder(message?, names)?;
            let takes = names
                .iter()
                .map(|name| format!("{{{name}}}"))
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!(
                "{lint}.message holds {{{unknown}}}, which the lint does not fill; it takes {takes}"
            ))
        })
    }

    /// Why these settings, resolved for one file, contradict each other, or `None` when they do
    /// not.
    pub fn contradiction(&self) -> Option<String> {
        self.repo_layout
            .as_ref()
            .and_then(|settings| settings.limits().err())
    }

    /// Every lint by name, in the schema's order, with its settings as a TOML table, or `None`
    /// when it is off.
    ///
    /// A field left unset takes the default the schema gives it, if it has one, so the table
    /// holds what the lint runs with. The names come from the schema too, so every field of
    /// `Lints` is listed, and a lint is on when it serializes to a table.
    pub fn toml_tables(&self) -> Result<Vec<(String, Option<toml::Table>)>, toml::ser::Error> {
        let schema = SchemaSettings::draft07()
            .with(|settings| settings.inline_subschemas = true)
            .into_generator()
            .into_root_schema_for::<Lints>();
        let mut set = toml::Table::try_from(self)?;
        let lints = schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten();
        Ok(lints
            .map(|(name, lint)| match set.remove(name) {
                Some(toml::Value::Table(mut table)) => {
                    fill_defaults(&mut table, lint);
                    (name.clone(), Some(table))
                }
                _ => (name.clone(), None),
            })
            .collect())
    }
}

/// Sets every key of `table` that `schema`, the schema of a table, gives a default and `table`
/// leaves unset, in nested tables too.
fn fill_defaults(table: &mut toml::Table, schema: &Value) {
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten();
    for (key, property) in properties {
        match table.get_mut(key) {
            Some(toml::Value::Table(inner)) => fill_defaults(inner, property),
            Some(_) => {}
            None => {
                // A null default, which TOML cannot hold, means there is none.
                let default = property
                    .get("default")
                    .and_then(|default| toml::Value::try_from(default).ok());
                if let Some(default) = default {
                    table.insert(key.clone(), default);
                }
            }
        }
    }
}

impl Merge for Lints {
    fn merge(&mut self, over: &Self) {
        self.max_size_bytes.merge(&over.max_size_bytes);
        self.max_emphasis.merge(&over.max_emphasis);
        self.repo_layout.merge(&over.repo_layout);
        self.banned_chars.merge(&over.banned_chars);
        self.banned_phrases.merge(&over.banned_phrases);
        self.density.merge(&over.density);
        self.verbs_no_nouns.merge(&over.verbs_no_nouns);
        self.not_at_all.merge(&over.not_at_all);
        self.verbs_nothing.merge(&over.verbs_nothing);
        self.possessive_own.merge(&over.possessive_own);
        self.denial_tail.merge(&over.denial_tail);
        self.table_width.merge(&over.table_width);
        self.repo_paths.merge(&over.repo_paths);
    }
}

/// `lints.max_size_bytes`: a file larger than `value` bytes fails.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaxSizeBytes {
    /// The budget in bytes. A file with no budget from any source is not checked.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub value: Option<u64>,
    /// Replaces the advice that follows the first two lines of the report. `{path}` and
    /// `{max_size_bytes}` in it are replaced with the file's path and budget.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
}

impl Merge for MaxSizeBytes {
    fn merge(&mut self, over: &Self) {
        if over.value.is_some() {
            self.value = over.value;
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.max_emphasis`: a file fails when it has more than `free_spans` emphasized spans and
/// they cover more than `max_percent` of its prose.
///
/// Setting only `free_spans` caps the number of spans; setting only `max_percent` caps their
/// share of the prose. A table that sets neither does not run a check.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaxEmphasis {
    /// How many spans a file may have whatever share of its prose they cover.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub free_spans: Option<u64>,
    /// The share of the prose, in percent, that the spans may cover.
    #[serde(default)]
    #[schemars(range(min = 0, max = 100))]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_percent: Option<f64>,
    /// Replaces the advice in the report. `{path}`, `{free_spans}` and `{max_percent}` in it are
    /// replaced with the file's path and its limits.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
}

impl MaxEmphasis {
    /// Whether these settings check anything.
    pub fn is_set(&self) -> bool {
        self.free_spans.is_some() || self.max_percent.is_some()
    }

    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        match self.max_percent {
            Some(percent) if !(0.0..=100.0).contains(&percent) => Some(format!(
                "max_emphasis.max_percent is {percent}, which is not between 0 and 100"
            )),
            _ => None,
        }
    }
}

impl Merge for MaxEmphasis {
    fn merge(&mut self, over: &Self) {
        if over.free_spans.is_some() {
            self.free_spans = over.free_spans;
        }
        if over.max_percent.is_some() {
            self.max_percent = over.max_percent;
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.repo_layout`: a file must have a section, under `heading`, whose first code block lists
/// between `min_entries` and `max_entries` paths that exist, in lines up to `max_width` wide.
///
/// Unlike the other lints, the table itself turns the check on: a file it applies to must have
/// the section even when the table does not set any field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepoLayout {
    /// The section's heading, matched at any level and in any case.
    #[serde(default)]
    #[schemars(extend("default" = RepoLayout::DEFAULT_HEADING))]
    #[schemars(extend("since" = "0.0.1"))]
    pub heading: Option<String>,
    /// The fewest entries the layout may list.
    #[serde(default)]
    #[schemars(extend("default" = RepoLayout::DEFAULT_MIN_ENTRIES))]
    #[schemars(extend("since" = "0.0.1"))]
    pub min_entries: Option<u64>,
    /// The most entries the layout may list.
    #[serde(default)]
    #[schemars(extend("default" = RepoLayout::DEFAULT_MAX_ENTRIES))]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_entries: Option<u64>,
    /// The widest a line of the layout may be, in characters.
    #[serde(default)]
    #[schemars(extend("default" = RepoLayout::DEFAULT_MAX_WIDTH))]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_width: Option<u64>,
    /// Replaces the advice in the report. `{path}`, `{heading}`, `{min_entries}`,
    /// `{max_entries}` and `{max_width}` in it are replaced with the file's path and its settings.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
}

impl RepoLayout {
    /// The heading when none is set.
    pub const DEFAULT_HEADING: &'static str = "Repository layout";
    /// The fewest entries when none is set.
    pub const DEFAULT_MIN_ENTRIES: u64 = 5;
    /// The most entries when none is set.
    pub const DEFAULT_MAX_ENTRIES: u64 = 15;
    /// The widest line when none is set.
    pub const DEFAULT_MAX_WIDTH: u64 = 100;

    /// The heading, or the default.
    pub fn heading(&self) -> &str {
        self.heading.as_deref().unwrap_or(Self::DEFAULT_HEADING)
    }

    /// The widest line, or the default.
    pub fn max_width(&self) -> u64 {
        self.max_width.unwrap_or(Self::DEFAULT_MAX_WIDTH)
    }

    /// The fewest and the most entries, defaults filled in, or why the two contradict each other.
    ///
    /// Whether they do depends on every table merged for a file, so this is asked of the settings
    /// resolved for one file rather than of each table.
    pub fn limits(&self) -> Result<(u64, u64), String> {
        let min = self.min_entries.unwrap_or(Self::DEFAULT_MIN_ENTRIES);
        let max = self.max_entries.unwrap_or(Self::DEFAULT_MAX_ENTRIES);
        if min > max {
            return Err(format!(
                "repo_layout.min_entries is {min}, which is more than max_entries, {max}"
            ));
        }
        Ok((min, max))
    }

    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        self.heading
            .as_ref()
            .filter(|heading| heading.trim().is_empty())
            .map(|_| "repo_layout.heading is empty".to_string())
    }
}

impl Merge for RepoLayout {
    fn merge(&mut self, over: &Self) {
        if over.heading.is_some() {
            self.heading.clone_from(&over.heading);
        }
        if over.min_entries.is_some() {
            self.min_entries = over.min_entries;
        }
        if over.max_entries.is_some() {
            self.max_entries = over.max_entries;
        }
        if over.max_width.is_some() {
            self.max_width = over.max_width;
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.banned_chars`: a file fails when its text outside code holds a banned character, such
/// as an em dash. Most have a plain character to write instead; an arrow that only a range rule
/// covers does not have a plain character, so the report leaves the choice to the writer.
///
/// The table turns the check on, and bans the groups it switches on and the characters in `ban`:
/// an empty table does not ban a character. A character in `allow` is never banned; one in `ban`
/// is banned whatever the groups say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BannedChars {
    /// Turns groups of characters on or off.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub groups: CharGroups,
    /// Characters that are never banned, each written as a one-character string.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub allow: Option<Vec<String>>,
    /// Characters banned beyond the groups, each mapped to what to write instead. An empty
    /// string means delete it.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub ban: Option<BTreeMap<String, String>>,
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
}

impl BannedChars {
    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        let allowed = self.allow.iter().flatten().map(|ch| ("allow", ch));
        let banned = self.ban.iter().flatten().map(|(ch, _)| ("ban", ch));
        let unusable = allowed.chain(banned).find_map(|(field, text)| {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii() => Some(format!(
                    "banned_chars.{field} holds {text:?}, which is ASCII; only other characters \
                     are checked"
                )),
                (Some(_), None) => None,
                _ => Some(format!(
                    "banned_chars.{field} holds {text:?}, which is not one character"
                )),
            }
        });
        // A control character, such as a line break, cannot stand in for a character without
        // changing the lines around it.
        unusable.or_else(|| {
            self.ban
                .iter()
                .flatten()
                .find(|(_, instead)| instead.chars().any(char::is_control))
                .map(|(ch, instead)| {
                    format!(
                        "banned_chars.ban maps {ch:?} to {instead:?}, which holds a control \
                         character"
                    )
                })
        })
    }
}

impl Merge for BannedChars {
    fn merge(&mut self, over: &Self) {
        self.groups.merge(&over.groups);
        if over.allow.is_some() {
            self.allow.clone_from(&over.allow);
        }
        if over.ban.is_some() {
            self.ban.clone_from(&over.ban);
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.banned_chars.groups`: each group of characters switched on or off. A group left unset
/// is off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CharGroups {
    /// The em dash, en dash, minus sign and other dashes, for `-`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub dashes: Option<bool>,
    /// Arrows, for `->`, `<-` and the like.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub arrows: Option<bool>,
    /// The ellipsis, for `...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub ellipsis: Option<bool>,
    /// Bullets, the middle dot and geometric shapes, for a Markdown list's `-`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub bullets: Option<bool>,
    /// The multiplication sign and comparison signs, for `x`, `>=`, `<=`, `!=` and `~`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub math: Option<bool>,
    /// Check marks and crosses, for yes and no.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub checks: Option<bool>,
    /// The section sign, for the word section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub section: Option<bool>,
    /// Box-drawing characters and block elements, for `-`, `|` and `+`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub box_drawing: Option<bool>,
    /// The no-break space and other unusual spaces, for a plain space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub spaces: Option<bool>,
    /// Characters that do not take space, such as the zero-width space, to be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub invisible: Option<bool>,
    /// Characters that set the direction of text, such as the right-to-left override. They are
    /// reported and never fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.6"))]
    pub bidi: Option<bool>,
    /// Curly quotes and apostrophes, for `"` and `'`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub quotes: Option<bool>,
    /// Emoji, to be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    #[schemars(extend("since" = "0.0.1"))]
    pub emoji: Option<bool>,
}

impl Merge for CharGroups {
    fn merge(&mut self, over: &Self) {
        // Naming every field makes a new group a compile error until it is merged here too.
        let CharGroups {
            dashes,
            arrows,
            ellipsis,
            bullets,
            math,
            checks,
            section,
            box_drawing,
            spaces,
            invisible,
            bidi,
            quotes,
            emoji,
        } = over;
        let pairs = [
            (&mut self.dashes, dashes),
            (&mut self.arrows, arrows),
            (&mut self.ellipsis, ellipsis),
            (&mut self.bullets, bullets),
            (&mut self.math, math),
            (&mut self.checks, checks),
            (&mut self.section, section),
            (&mut self.box_drawing, box_drawing),
            (&mut self.spaces, spaces),
            (&mut self.invisible, invisible),
            (&mut self.bidi, bidi),
            (&mut self.quotes, quotes),
            (&mut self.emoji, emoji),
        ];
        for (under, over) in pairs {
            if over.is_some() {
                *under = *over;
            }
        }
    }
}

/// `lints.banned_phrases`: a file fails when its prose holds a phrase in `ban`.
///
/// The table turns the check on, and `ban` is the whole list: an empty table does not ban a
/// phrase. A phrase matches whatever its case and its style of apostrophe, and a match inside a
/// match of a phrase in `allow` is not reported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BannedPhrases {
    /// Phrases that are never reported: a longer phrase that holds a banned one, such as
    /// `load-bearing wall`, or, in an override, a phrase the section bans, so that its files may
    /// hold it without the override restating `ban`.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub allow: Option<Vec<String>>,
    /// Banned phrases, each mapped to the advice the report shows with it. An empty string is no
    /// advice: the report says the phrase is banned in this repo and to reword the sentence.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub ban: Option<BTreeMap<String, String>>,
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
    /// Read by the unit tests' removals of `groups.signposts`, which need a table of keys the
    /// schema does not have.
    #[cfg(test)]
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub groups: TestGroups,
}

/// The table the unit tests' removals read, with a key each removes and keys beside it.
#[cfg(test)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestGroups {
    /// The key the removals take out.
    #[serde(default)]
    pub signposts: Option<bool>,
    /// A key that stays.
    #[serde(default)]
    pub insistence: Option<bool>,
    /// A key that stays.
    #[serde(default)]
    pub metaphors: Option<bool>,
    /// A key that stays.
    #[serde(default)]
    pub precision: Option<bool>,
}

impl BannedPhrases {
    /// Why these settings are unusable, or `None` when they are fine.
    ///
    /// A phrase in both `ban` and `allow` is an error within one table only, so that an override
    /// may allow a phrase the section bans.
    pub fn invalid(&self) -> Option<String> {
        let allowed = self.allow.iter().flatten().map(|phrase| ("allow", phrase));
        let banned = self.ban.iter().flatten().map(|(phrase, _)| ("ban", phrase));
        let unusable = allowed.chain(banned).find_map(|(field, phrase)| {
            let tokens = Token::split(phrase);
            let never_prose = tokens.iter().find(|token| {
                !matches!(
                    token.kind,
                    TokenKind::Word
                        | TokenKind::Number
                        | TokenKind::Punctuation
                        | TokenKind::Symbol
                )
            });
            let words = tokens
                .iter()
                .any(|token| matches!(token.kind, TokenKind::Word | TokenKind::Number));
            match (never_prose, words) {
                (Some(token), _) => Some(format!(
                    "banned_phrases.{field} holds {phrase:?}, which can never match: {:?} is not a \
                     word, a number or a mark",
                    token.text
                )),
                (None, false) => Some(format!(
                    "banned_phrases.{field} holds {phrase:?}, which has no words"
                )),
                (None, true) => None,
            }
        });
        unusable.or_else(|| {
            let folded = |phrase: &str| -> Vec<String> {
                Token::split(phrase).iter().map(Token::folded).collect()
            };
            let allowed: Vec<Vec<String>> = self
                .allow
                .iter()
                .flatten()
                .map(|phrase| folded(phrase))
                .collect();
            self.ban
                .iter()
                .flatten()
                .map(|(phrase, _)| phrase)
                .find(|phrase| allowed.contains(&folded(phrase)))
                .map(|phrase| {
                    format!("banned_phrases.ban and banned_phrases.allow both hold {phrase:?}")
                })
        })
        // The matcher folds case and apostrophe style, so two keys that fold alike are one phrase,
        // and the later one's advice would silently replace the earlier's.
        .or_else(|| {
            let mut seen: Vec<(Vec<String>, &String)> = Vec::new();
            for (phrase, _) in self.ban.iter().flatten() {
                let key: Vec<String> = Token::split(phrase).iter().map(Token::folded).collect();
                if let Some((_, first)) = seen.iter().find(|(found, _)| *found == key) {
                    return Some(format!(
                        "banned_phrases.ban holds {first:?} and {phrase:?}, which the check reads \
                         as one phrase; keep one"
                    ));
                }
                seen.push((key, phrase));
            }
            None
        })
    }
}

impl Merge for BannedPhrases {
    fn merge(&mut self, over: &Self) {
        if over.allow.is_some() {
            self.allow.clone_from(&over.allow);
        }
        if over.ban.is_some() {
            self.ban.clone_from(&over.ban);
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.density`: a file fails when a paragraph is longer than `max_paragraph_chars`, or a list
/// item longer than `max_item_chars`.
///
/// Like `repo_layout`, the table itself turns the check on, with the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Density {
    /// The most characters a paragraph may hold.
    #[serde(default)]
    #[schemars(range(min = 1), extend("default" = Density::DEFAULT_MAX_PARAGRAPH_CHARS))]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_paragraph_chars: Option<u64>,
    /// The most characters a list item may hold.
    #[serde(default)]
    #[schemars(range(min = 1), extend("default" = Density::DEFAULT_MAX_ITEM_CHARS))]
    #[schemars(extend("since" = "0.0.1"))]
    pub max_item_chars: Option<u64>,
    /// Replaces the advice in the report. `{path}`, `{max_paragraph_chars}` and
    /// `{max_item_chars}` in it are replaced with the file's path and its limits.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
    /// Read by the unit tests' rename of this setting, to `max_paragraph_chars`.
    #[cfg(test)]
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub max_paragraph_len: Option<u64>,
}

impl Density {
    /// The longest paragraph when none is set.
    pub const DEFAULT_MAX_PARAGRAPH_CHARS: u64 = 600;
    /// The longest list item when none is set.
    pub const DEFAULT_MAX_ITEM_CHARS: u64 = 300;

    /// The longest paragraph, or the default.
    pub fn max_paragraph_chars(&self) -> u64 {
        self.max_paragraph_chars
            .unwrap_or(Self::DEFAULT_MAX_PARAGRAPH_CHARS)
    }

    /// The longest list item, or the default.
    pub fn max_item_chars(&self) -> u64 {
        self.max_item_chars.unwrap_or(Self::DEFAULT_MAX_ITEM_CHARS)
    }

    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        [
            ("max_paragraph_chars", self.max_paragraph_chars),
            ("max_item_chars", self.max_item_chars),
        ]
        .into_iter()
        .find(|(_, limit)| *limit == Some(0))
        .map(|(field, _)| format!("density.{field} is 0, which no text can meet"))
    }
}

impl Merge for Density {
    fn merge(&mut self, over: &Self) {
        if over.max_paragraph_chars.is_some() {
            self.max_paragraph_chars = over.max_paragraph_chars;
        }
        if over.max_item_chars.is_some() {
            self.max_item_chars = over.max_item_chars;
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.verbs_no_nouns`: a file fails when a sentence negates a verb through its object, as in
/// `bakes no cakes`.
///
/// The table itself turns the check on. The words it excuses belong to the lint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerbsNoNouns {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.1"))]
    pub message: Option<String>,
}

impl Merge for VerbsNoNouns {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.not_at_all`: a file fails when a sentence pads a negation with "at all", as in `does not
/// parse at all`.
///
/// The table itself turns the check on. The negators it reads and the places it excuses are the
/// lint's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotAtAll {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.3"))]
    pub message: Option<String>,
}

impl Merge for NotAtAll {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.verbs_nothing`: a file fails when a sentence makes `nothing` or `none` the object of a
/// verb, as in `finds nothing`.
///
/// The table itself turns the check on. The words it excuses belong to the lint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerbsNothing {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.5"))]
    pub message: Option<String>,
}

impl Merge for VerbsNothing {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.possessive_own`: a file fails when a possessive noun is padded with `own`, as in `the
/// crate's own version`.
///
/// The table itself turns the check on. The words it excuses belong to the lint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PossessiveOwn {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.6"))]
    pub message: Option<String>,
}

impl Merge for PossessiveOwn {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.denial_tail`: a file fails when a sentence ends in a `not` or `never` tail, as in `The
/// contract is defined on the body, not on the transport coding.`
///
/// The table itself turns the check on. The words it excuses are set in the lint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DenialTail {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "0.0.7"))]
    pub message: Option<String>,
}

impl Merge for DenialTail {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.table_width`: a file fails when a Markdown table is written on a line wider than
/// `max_chars` characters.
///
/// Like `density`, the table itself turns the check on, with the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableWidth {
    /// The most characters a line of a table may hold, its indent and any quote or comment markers
    /// included.
    #[serde(default)]
    #[schemars(range(min = 1), extend("default" = TableWidth::DEFAULT_MAX_CHARS))]
    #[schemars(extend("since" = "next"))]
    pub max_chars: Option<u64>,
    /// Replaces the advice in the report. `{path}` and `{max_chars}` in it are replaced with the
    /// file's path and its limit.
    #[serde(default)]
    #[schemars(extend("since" = "next"))]
    pub message: Option<String>,
}

impl TableWidth {
    /// The widest line of a table when none is set.
    pub const DEFAULT_MAX_CHARS: u64 = 100;

    /// The widest line of a table, or the default.
    pub fn max_chars(&self) -> u64 {
        self.max_chars.unwrap_or(Self::DEFAULT_MAX_CHARS)
    }

    /// Why these settings are unusable, or `None` when they are fine.
    pub fn invalid(&self) -> Option<String> {
        (self.max_chars == Some(0))
            .then(|| "table_width.max_chars is 0, which no table can meet".to_string())
    }
}

impl Merge for TableWidth {
    fn merge(&mut self, over: &Self) {
        if over.max_chars.is_some() {
            self.max_chars = over.max_chars;
        }
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

/// `lints.repo_paths`: a file fails when a code span in its prose names a file the repo lacks,
/// in a directory that holds files of its kind.
///
/// The table turns the check on. It does not have a limit to set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepoPaths {
    /// Replaces the advice in the report. `{path}` in it is replaced with the file's path.
    #[serde(default)]
    #[schemars(extend("since" = "next"))]
    pub message: Option<String>,
}

impl Merge for RepoPaths {
    fn merge(&mut self, over: &Self) {
        if over.message.is_some() {
            self.message.clone_from(&over.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::Lints;
    use crate::lint;

    /// Every lint with a `message`, with the names it fills.
    const LINTS: [(&str, &[&str]); 13] = [
        ("max_size_bytes", lint::max_size_bytes::PLACEHOLDERS),
        ("max_emphasis", lint::max_emphasis::PLACEHOLDERS),
        ("repo_layout", lint::repo_layout::PLACEHOLDERS),
        ("banned_chars", lint::banned_chars::PLACEHOLDERS),
        ("banned_phrases", lint::banned_phrases::PLACEHOLDERS),
        ("density", lint::density::PLACEHOLDERS),
        ("verbs_no_nouns", lint::verbs_no_nouns::PLACEHOLDERS),
        ("not_at_all", lint::not_at_all::PLACEHOLDERS),
        ("verbs_nothing", lint::verbs_nothing::PLACEHOLDERS),
        ("possessive_own", lint::possessive_own::PLACEHOLDERS),
        ("denial_tail", lint::denial_tail::PLACEHOLDERS),
        ("table_width", lint::table_width::PLACEHOLDERS),
        ("repo_paths", lint::repo_paths::PLACEHOLDERS),
    ];

    /// The settings of `lint` holding only `message`.
    fn with_message(lint: &str, message: &str) -> Lints {
        let table = toml::toml! { message = message };
        let mut lints = toml::Table::new();
        lints.insert(lint.to_string(), toml::Value::Table(table));
        Lints::deserialize(toml::Value::Table(lints)).expect("settings of a lint")
    }

    /// Each lint accepts every name it lists, and refuses any other, naming what it takes.
    #[test]
    fn a_message_may_hold_only_the_names_its_lint_fills() {
        for (lint, names) in LINTS {
            let all: String = names.iter().map(|name| format!("{{{name}}} ")).collect();
            assert_eq!(with_message(lint, &all).invalid(), None, "{lint}");

            let refused = with_message(lint, &format!("{all}{{no_such_name}}"))
                .invalid()
                .unwrap_or_else(|| panic!("{lint} accepted {{no_such_name}}"));
            assert!(refused.starts_with(&format!("{lint}.message holds {{no_such_name}}")));
            for name in names {
                assert!(refused.contains(&format!("{{{name}}}")), "{refused}");
            }
        }
    }
}
