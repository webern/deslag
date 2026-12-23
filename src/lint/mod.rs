//! Running the lints over a repo, and what they find.
//!
//! Each lint is a module of its own. This module walks the repo once, hands each file to the
//! section of the config that selects it, and runs that section's lints with the settings the
//! config resolves for the file. [`allow`] then drops the occurrences that an `allow` entry of the
//! config exempts.

pub mod allow;
pub mod banned_chars;
pub mod banned_phrases;
pub mod denial_tail;
pub mod density;
pub mod max_emphasis;
pub mod max_size_bytes;
pub mod not_at_all;
pub mod pattern;
pub mod possessive_own;
pub mod repo_layout;
pub mod repo_paths;
pub mod table_width;
pub mod verbs_no_nouns;
pub mod verbs_nothing;

use std::borrow::Cow;
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::Serialize;

use crate::Error;
use crate::change::{self, Change, History};
use crate::config::paths::SINCE;
use crate::config::{Allow, Config, Lints, Section};
use crate::document::{Document, Edit, Location, Need};
use crate::glob::{self, RepoFile, Skipped, Tree};
use crate::version::Version;

pub use allow::Exemption;

/// Every lint deslag has. Everything that lists the lints, such as the order they run in and the
/// tally of a run, takes them from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Lint {
    /// `max_size_bytes`: the byte budget.
    MaxSizeBytes,
    /// `max_emphasis`: the limit on bold, italics and capitals.
    MaxEmphasis,
    /// `repo_layout`: the index of the repo.
    RepoLayout,
    /// `banned_chars`: the characters the config bans.
    BannedChars,
    /// `banned_phrases`: the phrases the config bans.
    BannedPhrases,
    /// `density`: the length of paragraphs and list items.
    Density,
    /// `verbs_no_nouns`: a verb negated through its object, as in `bakes no cakes`.
    VerbsNoNouns,
    /// `not_at_all`: a negation padded with "at all", as in `does not parse at all`.
    NotAtAll,
    /// `verbs_nothing`: a verb whose object is `nothing` or `none`, as in `finds nothing`.
    VerbsNothing,
    /// `possessive_own`: a possessive noun padded with `own`, as in `the crate's own version`.
    PossessiveOwn,
    /// `denial_tail`: a sentence that ends in a `not` or `never` tail, as in `defined on the body,
    /// not on the transport coding`.
    DenialTail,
    /// `table_width`: a Markdown table wider than its limit, read as raw text.
    TableWidth,
    /// `repo_paths`: a code span that names a path the repo lacks.
    RepoPaths,
}

impl Lint {
    /// Every lint, in the order they run on a file.
    pub const ALL: [Lint; 13] = [
        Lint::MaxSizeBytes,
        Lint::MaxEmphasis,
        Lint::RepoLayout,
        Lint::BannedChars,
        Lint::BannedPhrases,
        Lint::Density,
        Lint::VerbsNoNouns,
        Lint::NotAtAll,
        Lint::VerbsNothing,
        Lint::PossessiveOwn,
        Lint::DenialTail,
        Lint::TableWidth,
        Lint::RepoPaths,
    ];

    /// Its name: the key of its table in the config, and its id wherever a run is reported.
    pub fn id(self) -> &'static str {
        match self {
            Lint::MaxSizeBytes => "max_size_bytes",
            Lint::MaxEmphasis => "max_emphasis",
            Lint::RepoLayout => "repo_layout",
            Lint::BannedChars => "banned_chars",
            Lint::BannedPhrases => "banned_phrases",
            Lint::Density => "density",
            Lint::VerbsNoNouns => "verbs_no_nouns",
            Lint::NotAtAll => "not_at_all",
            Lint::VerbsNothing => "verbs_nothing",
            Lint::PossessiveOwn => "possessive_own",
            Lint::DenialTail => "denial_tail",
            Lint::TableWidth => "table_width",
            Lint::RepoPaths => "repo_paths",
        }
    }

    /// The release it arrived in: the `since` of its table in the schema of [`Lints`]. A new
    /// `Lint` does not compile without a field of `Lints`, and `tests/since.rs` fails on a field
    /// without a `since`, so this panics only in a build those tests fail.
    pub fn since(self) -> Version {
        static LINTS: LazyLock<serde_json::Value> = LazyLock::new(|| {
            SchemaSettings::draft07()
                .into_generator()
                .into_root_schema_for::<Lints>()
                .to_value()
        });
        let since = LINTS["properties"][self.id()][SINCE]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "the field `{}` of `Lints` in src/config/lints.rs has no `{SINCE}`",
                    self.id()
                )
            });
        since
            .parse()
            .unwrap_or_else(|error| panic!("the `{SINCE}` of the lint `{}`: {error}", self.id()))
    }

    /// The least of a document that it runs on.
    pub(crate) fn needs(self) -> Need {
        match self {
            Lint::MaxSizeBytes | Lint::RepoLayout => Need::File,
            Lint::VerbsNoNouns
            | Lint::NotAtAll
            | Lint::VerbsNothing
            | Lint::PossessiveOwn
            | Lint::DenialTail => Need::Sentences,
            Lint::MaxEmphasis
            | Lint::BannedChars
            | Lint::BannedPhrases
            | Lint::Density
            | Lint::TableWidth
            | Lint::RepoPaths => Need::Text,
        }
    }

    /// The rule it holds a file to, in one sentence that does not name a kind of file.
    pub fn summary(self) -> &'static str {
        match self {
            Lint::MaxSizeBytes => "A file must not be larger than its byte budget.",
            Lint::MaxEmphasis => "A file must not lean on bold, italics and capitals.",
            Lint::RepoLayout => "A file must hold a short index of the repository that is true.",
            Lint::BannedChars => {
                "A file must not hold characters, such as the em dash, that have something plain \
                 to write instead."
            }
            Lint::BannedPhrases => "A file must not hold the phrases the config bans.",
            Lint::Density => "A paragraph or list item must not be longer than its limit.",
            Lint::VerbsNoNouns => {
                "A sentence must negate its verb, not its object, as in \"does not bake cakes\"."
            }
            Lint::NotAtAll => {
                "A negation must not be padded with \"at all\", as in \"does not parse at all\"."
            }
            Lint::VerbsNothing => {
                "A sentence must name what its verb did not find, as in \"does not find a \
                 provider\", not \"finds nothing\"."
            }
            Lint::PossessiveOwn => {
                "A possessive noun must not be padded with \"own\", as in \"the crate's own \
                 version\"."
            }
            Lint::DenialTail => {
                "A sentence must not end with a \"not\" or \"never\" tail, as in \"defined on the \
                 body, not on the transport coding\"."
            }
            Lint::TableWidth => "A table must not be written on a line wider than its limit.",
            Lint::RepoPaths => {
                "A path in a code span, under a directory the repository has, must be in the \
                 repository."
            }
        }
    }

    /// How the tally of a run describes the files this lint failed, as in `2 of 9 files over
    /// budget`.
    fn tallies(self) -> &'static [&'static str] {
        match self {
            Lint::MaxSizeBytes => &[OVER_BUDGET, UNREADABLE_BUDGET],
            Lint::MaxEmphasis => &["over-emphasized"],
            Lint::RepoLayout => &["with a broken repository layout"],
            Lint::BannedChars => &["with banned characters"],
            Lint::BannedPhrases => &["with banned phrases"],
            Lint::Density => &["with dense text"],
            Lint::VerbsNoNouns => &["with verbs negated through their objects"],
            Lint::NotAtAll => &["with negations padded with \"at all\""],
            Lint::VerbsNothing => &["with verbs whose object is nothing"],
            Lint::PossessiveOwn => &["with possessives padded with \"own\""],
            Lint::DenialTail => &["with sentences that end in a denial"],
            Lint::TableWidth => &["with wide tables"],
            Lint::RepoPaths => &["naming paths the repository lacks"],
        }
    }
}

impl fmt::Display for Lint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// How the tally describes a file over its byte budget.
const OVER_BUDGET: &str = "over budget";

/// The tally's words for a file whose frontmatter has a `max_size_bytes` value that is not a whole
/// number, as in `1 of 2 files with an unreadable max_size_bytes budget`.
const UNREADABLE_BUDGET: &str = "with an unreadable max_size_bytes budget";

/// A place in a file that a finding points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Mark {
    /// What the place is to the finding.
    pub kind: MarkKind,
    /// Where it is.
    #[serde(flatten)]
    pub location: Location,
    /// What the report says of it, in the lint's words.
    pub note: String,
}

/// What a place that a finding points at is to the finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkKind {
    /// Something wrong in its own right, such as a banned character, or a line of a layout that is
    /// out of format.
    Occurrence,
    /// Part of what a verdict on the whole file rests on, such as one emphasized span of the many
    /// that put a file over its share.
    Evidence,
}

/// One file that a lint failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// Path relative to the repo root, `/`-separated.
    pub path: String,
    /// What is wrong with it.
    pub violation: Violation,
}

/// What a lint found wrong with a file.
#[derive(Debug, Clone, PartialEq)]
pub enum Violation {
    /// The file is larger than its byte budget, or declares one that is not a byte count.
    MaxSizeBytes(max_size_bytes::Over),
    /// The file has more bold, italics and capitals than it is allowed.
    MaxEmphasis(max_emphasis::Over),
    /// The file's index of the repo is missing, too long or too short, out of format, or stale.
    RepoLayout(repo_layout::Over),
    /// The file holds characters the config bans.
    BannedChars(banned_chars::Over),
    /// The file holds phrases the config bans.
    BannedPhrases(banned_phrases::Over),
    /// The file has a paragraph or list item longer than it is allowed.
    Density(density::Over),
    /// The file negates a verb through its object.
    VerbsNoNouns(verbs_no_nouns::Over),
    /// The file pads a negation with "at all".
    NotAtAll(not_at_all::Over),
    /// The file makes `nothing` or `none` the object of a verb.
    VerbsNothing(verbs_nothing::Over),
    /// The file pads a possessive noun with "own".
    PossessiveOwn(possessive_own::Over),
    /// The file ends a sentence with a `not` or `never` tail.
    DenialTail(denial_tail::Over),
    /// The file has a table wider than it is allowed.
    TableWidth(table_width::Over),
    /// The file names paths in code spans that the repo lacks.
    RepoPaths(repo_paths::Over),
}

impl Violation {
    /// How the tally of a run describes the file this failed: one lint may fail a file in more
    /// than one way, and the tally counts each apart.
    fn tally(&self) -> &'static str {
        match self {
            Violation::MaxSizeBytes(max_size_bytes::Over::Unreadable(_)) => UNREADABLE_BUDGET,
            Violation::MaxSizeBytes(max_size_bytes::Over::Bloat(_)) => OVER_BUDGET,
            other => other.lint().tallies()[0],
        }
    }

    /// The lint that found it.
    pub fn lint(&self) -> Lint {
        match self {
            Violation::MaxSizeBytes(_) => Lint::MaxSizeBytes,
            Violation::MaxEmphasis(_) => Lint::MaxEmphasis,
            Violation::RepoLayout(_) => Lint::RepoLayout,
            Violation::BannedChars(_) => Lint::BannedChars,
            Violation::BannedPhrases(_) => Lint::BannedPhrases,
            Violation::Density(_) => Lint::Density,
            Violation::VerbsNoNouns(_) => Lint::VerbsNoNouns,
            Violation::NotAtAll(_) => Lint::NotAtAll,
            Violation::VerbsNothing(_) => Lint::VerbsNothing,
            Violation::PossessiveOwn(_) => Lint::PossessiveOwn,
            Violation::DenialTail(_) => Lint::DenialTail,
            Violation::TableWidth(_) => Lint::TableWidth,
            Violation::RepoPaths(_) => Lint::RepoPaths,
        }
    }

    /// The places it points at, in the order its report lists them. A verdict on the whole file
    /// with nothing to point at, such as a file over its byte budget, does not have a mark.
    pub fn marks(&self) -> Vec<Mark> {
        match self {
            Violation::MaxSizeBytes(over) => max_size_bytes::marks(over),
            Violation::MaxEmphasis(over) => max_emphasis::marks(over),
            Violation::RepoLayout(over) => repo_layout::marks(over),
            Violation::BannedChars(over) => banned_chars::marks(over),
            Violation::BannedPhrases(over) => banned_phrases::marks(over),
            Violation::Density(over) => density::marks(over),
            Violation::VerbsNoNouns(over) => verbs_no_nouns::marks(over),
            Violation::NotAtAll(over) => not_at_all::marks(over),
            Violation::VerbsNothing(over) => verbs_nothing::marks(over),
            Violation::PossessiveOwn(over) => possessive_own::marks(over),
            Violation::DenialTail(over) => denial_tail::marks(over),
            Violation::TableWidth(over) => table_width::marks(over),
            Violation::RepoPaths(over) => repo_paths::marks(over),
        }
    }

    /// The places a fix could change, each with the edit the lint names there, or why it does not
    /// name an edit. A lint whose module does not say what makes its edits safe does not have
    /// edits: its findings are for a writer to resolve.
    pub fn edits(&self) -> Vec<(Mark, Result<Edit, &'static str>)> {
        match self {
            Violation::MaxSizeBytes(_) => Vec::new(),
            Violation::MaxEmphasis(_) => Vec::new(),
            Violation::RepoLayout(_) => Vec::new(),
            Violation::BannedChars(over) => banned_chars::edits(over),
            // Its values are advice, not replacements, and a match's words can cross markup.
            Violation::BannedPhrases(_) => Vec::new(),
            Violation::Density(_) => Vec::new(),
            Violation::VerbsNoNouns(_) => Vec::new(),
            Violation::NotAtAll(_) => Vec::new(),
            Violation::VerbsNothing(_) => Vec::new(),
            Violation::PossessiveOwn(_) => Vec::new(),
            Violation::DenialTail(_) => Vec::new(),
            Violation::TableWidth(_) => Vec::new(),
            // Which side is wrong, the text or the repo, is for a writer to say.
            Violation::RepoPaths(_) => Vec::new(),
        }
    }

    /// The part of it that `keep` keeps, or `None` when that is nothing: each occurrence it keeps,
    /// and a verdict on the whole file with its evidence, whole or not at all. Its report and its
    /// marks list only what is kept.
    pub fn retain(&self, keep: &dyn Keep) -> Option<Violation> {
        match self {
            Violation::MaxSizeBytes(over) => {
                max_size_bytes::retain(over, keep).map(Violation::MaxSizeBytes)
            }
            // A verdict on the whole file, and its evidence.
            Violation::MaxEmphasis(_) => keep.verdict().then(|| self.clone()),
            Violation::RepoLayout(over) => {
                repo_layout::retain(over, keep).map(Violation::RepoLayout)
            }
            Violation::BannedChars(over) => {
                banned_chars::retain(over, keep).map(Violation::BannedChars)
            }
            Violation::BannedPhrases(over) => {
                banned_phrases::retain(over, keep).map(Violation::BannedPhrases)
            }
            Violation::Density(over) => density::retain(over, keep).map(Violation::Density),
            Violation::VerbsNoNouns(over) => {
                verbs_no_nouns::retain(over, keep).map(Violation::VerbsNoNouns)
            }
            Violation::NotAtAll(over) => not_at_all::retain(over, keep).map(Violation::NotAtAll),
            Violation::VerbsNothing(over) => {
                verbs_nothing::retain(over, keep).map(Violation::VerbsNothing)
            }
            Violation::PossessiveOwn(over) => {
                possessive_own::retain(over, keep).map(Violation::PossessiveOwn)
            }
            Violation::DenialTail(over) => {
                denial_tail::retain(over, keep).map(Violation::DenialTail)
            }
            Violation::TableWidth(over) => {
                table_width::retain(over, keep).map(Violation::TableWidth)
            }
            Violation::RepoPaths(over) => repo_paths::retain(over, keep).map(Violation::RepoPaths),
        }
    }
}

/// What part of one file's findings to keep, for [`Violation::retain`]: a mark's kind says which
/// question it answers.
pub trait Keep {
    /// Whether to keep an occurrence at `location`.
    fn occurrence(&self, location: &Location) -> bool;

    /// Whether to keep a verdict on the whole file, with the evidence it rests on.
    fn verdict(&self) -> bool;
}

/// A changed file keeps an occurrence on a line the change touched, and a verdict when the change
/// touched what the file says: renaming a file over its budget does not report it.
impl Keep for change::File {
    fn occurrence(&self, location: &Location) -> bool {
        self.touches_bytes(location.start..location.end)
    }

    fn verdict(&self) -> bool {
        self.edits_content()
    }
}

/// `line 3`, or `lines 3, 5` for more than one, as a report names the lines a character or the like
/// is on. `lines` is in order, and a line in it twice is named once.
pub(crate) fn on_lines(lines: &[usize]) -> String {
    let mut lines = lines.to_vec();
    lines.dedup();
    match lines.as_slice() {
        [line] => format!("line {line}"),
        _ => format!(
            "lines {}",
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The longest a report quotes the text at a place, in characters.
pub const QUOTE_CHARS: usize = 60;

/// `source` on one line, cut to [`QUOTE_CHARS`] characters, as a report quotes it.
pub(crate) fn quote(source: &str) -> String {
    let one_line = source.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= QUOTE_CHARS {
        return one_line;
    }
    let cut: String = one_line.chars().take(QUOTE_CHARS - 3).collect();
    format!("{}...", cut.trim_end())
}

impl Finding {
    /// The report for this finding, with no trailing newline.
    pub fn render(&self) -> String {
        match &self.violation {
            Violation::MaxSizeBytes(over) => max_size_bytes::render(&self.path, over),
            Violation::MaxEmphasis(over) => max_emphasis::render(&self.path, over),
            Violation::RepoLayout(over) => repo_layout::render(&self.path, over),
            Violation::BannedChars(over) => banned_chars::render(&self.path, over),
            Violation::BannedPhrases(over) => banned_phrases::render(&self.path, over),
            Violation::Density(over) => density::render(&self.path, over),
            Violation::VerbsNoNouns(over) => verbs_no_nouns::render(&self.path, over),
            Violation::NotAtAll(over) => not_at_all::render(&self.path, over),
            Violation::VerbsNothing(over) => verbs_nothing::render(&self.path, over),
            Violation::PossessiveOwn(over) => possessive_own::render(&self.path, over),
            Violation::DenialTail(over) => denial_tail::render(&self.path, over),
            Violation::TableWidth(over) => table_width::render(&self.path, over),
            Violation::RepoPaths(over) => repo_paths::render(&self.path, over),
        }
    }

    /// The report without the heading it opens with, for a format that names the lint on its own.
    pub fn message(&self) -> String {
        let report = self.render();
        match report.split_once("\n\n") {
            Some((_, message)) => message.to_string(),
            None => report,
        }
    }
}

/// Where a `{name}` stands in a lint's `message`: the byte range of the braces and the name between
/// them. A name is letters and `_`.
fn placeholders(message: &str) -> impl Iterator<Item = (std::ops::Range<usize>, &str)> {
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(open) = message[from..].find('{').map(|at| from + at) {
            let name = message[open + 1..]
                .split(|ch: char| !(ch.is_ascii_alphabetic() || ch == '_'))
                .next()
                .unwrap_or_default();
            let end = open + 1 + name.len();
            if !name.is_empty() && message[end..].starts_with('}') {
                from = end + 1;
                return Some((open..from, name));
            }
            from = open + 1;
        }
        None
    })
}

/// `message` with each `{name}` that `names` lists replaced by `value(name)`. Any other `{name}`
/// stays as written; the config refuses one at load ([`unknown_placeholder`]).
///
/// A lint lists its names in one constant, and this is how it reads them, so what a config may
/// write and what a report fills cannot differ.
pub(crate) fn fill(message: &str, names: &[&str], value: impl Fn(&str) -> String) -> String {
    let mut filled = String::with_capacity(message.len());
    let mut done = 0;
    for (range, name) in placeholders(message) {
        if names.contains(&name) {
            filled.push_str(&message[done..range.start]);
            filled.push_str(&value(name));
            done = range.end;
        }
    }
    filled.push_str(&message[done..]);
    filled
}

/// The first `{name}` in `message` that `names` does not list.
pub(crate) fn unknown_placeholder<'m>(message: &'m str, names: &[&str]) -> Option<&'m str> {
    placeholders(message)
        .map(|(_, name)| name)
        .find(|name| !names.contains(name))
}

/// What one run of `deslag check` found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// The path of each file examined, including the ones for which no lint had settings.
    pub scanned: Vec<String>,
    /// The files a lint failed, sorted by path; one file's failures are in the order the lints
    /// ran. An `allow` entry that does not hold is not here but in `exemptions`, and fails the run
    /// all the same.
    pub findings: Vec<Finding>,
    /// The base the run read a change from, when it had one.
    pub base: Option<Base>,
    /// The change the findings were narrowed to, by [`Report::within`].
    pub change: Option<Narrowed>,
    /// Every `allow` entry of the config, in its order, with how it came out.
    pub exemptions: Vec<Exemption>,
    /// The config's path as a report names it: relative to the repo root when it is under it.
    pub config: String,
    /// Each directory the walk could not read and so did not check. Nothing in it was linted.
    pub skipped: Vec<Skipped>,
    /// Why the git history could not be read, when `repo_paths` asked for it and could not have it.
    pub unread_history: Option<String>,
}

/// The base a run read a change from, given with `--base` or `--diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Base {
    /// The base as given, such as `origin/main`.
    pub rev: String,
    /// The commit where the base and HEAD meet, which the change is measured from.
    pub merge_base: String,
}

/// The change a report was narrowed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Narrowed {
    /// The base as given to `--diff`, such as `origin/main`.
    pub base: String,
    /// The commit where the base and HEAD meet, which the change is measured from.
    pub merge_base: String,
    /// How many of the files examined the change touched.
    pub files_changed: usize,
}

impl Report {
    /// Whether nothing failed: no file fails a lint, and every `allow` entry holds.
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty() && !self.exemptions.iter().any(Exemption::failed)
    }

    /// A line for each thing the run could not read, to print before the findings: each directory
    /// the walk skipped, and the git history.
    pub fn warnings(&self) -> Vec<String> {
        let skipped = self.skipped.iter().map(|skipped| {
            format!(
                "deslag: warning: cannot read {}, skipped: {}",
                skipped.path, skipped.error
            )
        });
        let history = self.unread_history.iter().map(|problem| {
            format!(
                "deslag: warning: repo_paths cannot read the git history, so it reports no missing \
                 path: {problem}. It needs a full clone; in CI, fetch one with fetch-depth: 0."
            )
        });
        skipped.chain(history).collect()
    }

    /// The entries that did not hold.
    pub fn failed(&self) -> impl Iterator<Item = &Exemption> {
        self.exemptions
            .iter()
            .filter(|exemption| exemption.failed())
    }

    /// The text report of each entry that did not hold.
    pub fn failures(&self) -> Vec<String> {
        self.failed()
            .filter_map(|exemption| exemption.render(&self.config))
            .collect()
    }

    /// The notice line for each entry that the change adds or changes, for a reviewer. A run with
    /// no base does not have a notice.
    pub fn notices(&self) -> Vec<String> {
        self.exemptions
            .iter()
            .filter(|exemption| exemption.added)
            .map(|exemption| format!("deslag: notice: {}", exemption.notice(&self.config)))
            .collect()
    }

    /// The line that says how many entries held, for a run whose config has any entry.
    pub fn exemption_tally(&self) -> Option<String> {
        if self.exemptions.is_empty() {
            return None;
        }
        let applied = self.exemptions.len() - self.failed().count();
        let (count, what) = match applied {
            1 => ("1".to_string(), "exemption"),
            count => (count.to_string(), "exemptions"),
        };
        Some(format!(
            "deslag: {count} {what} applied; deslag explain <PATH> lists a file's."
        ))
    }

    /// The tally that closes a failing run: one line for each lint that failed a file, the lines on
    /// the exemptions when the config has any, and a line on the change when the run was narrowed
    /// to one.
    pub fn summary(&self) -> String {
        let scanned = self.scanned.len();
        let tally = Lint::ALL
            .iter()
            .flat_map(|lint| lint.tallies().iter().copied())
            .filter_map(|how| {
                let failed = self
                    .findings
                    .iter()
                    .filter(|finding| finding.violation.tally() == how)
                    .count();
                (failed > 0).then(|| format!("deslag: {failed} of {scanned} files {how}."))
            });
        let change = self.change.iter().map(|change| {
            format!(
                "deslag: {} of {scanned} files changed since {}; \
                 findings outside the change are not shown.",
                change.files_changed, change.base
            )
        });
        let failed = self.failed().count();
        let exemptions = (failed > 0)
            .then(|| {
                let total = self.exemptions.len();
                let what = if total == 1 {
                    "exemption"
                } else {
                    "exemptions"
                };
                format!("deslag: {failed} of {total} {what} did not hold.")
            })
            .into_iter();
        let humans = (!self.exemptions.is_empty()).then(|| allow::HUMANS_ONLY.to_string());
        tally
            .chain(exemptions)
            .chain(humans)
            .chain(self.exemption_tally())
            .chain(change)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// This report narrowed to `change`: of each file the change touched, the part of each finding
    /// that [`Keep`] keeps for it, and nothing of any other file.
    pub fn within(&self, change: &Change) -> Report {
        let findings = self
            .findings
            .iter()
            .filter_map(|finding| {
                let file = change.files.get(&finding.path)?;
                Some(Finding {
                    path: finding.path.clone(),
                    violation: finding.violation.retain(file)?,
                })
            })
            .collect();
        let files_changed = self
            .scanned
            .iter()
            .filter(|path| change.files.contains_key(*path))
            .count();
        // Every entry stays. One that holds is in the tally, and one that does not is never
        // hidden: a rename, or an edit of the config that unselects its file, would otherwise let
        // a failed entry pass as clean here and fail on the whole tree.
        let exemptions = self.exemptions.clone();
        Report {
            scanned: self.scanned.clone(),
            findings,
            base: self.base.clone(),
            change: Some(Narrowed {
                base: change.base.clone(),
                merge_base: change.merge_base.clone(),
                files_changed,
            }),
            exemptions,
            config: self.config.clone(),
            skipped: self.skipped.clone(),
            unread_history: self.unread_history.clone(),
        }
    }
}

/// Runs every lint over the repo rooted at `root`. With a `change`, the report names its base and
/// marks each `allow` entry the change adds or changes.
///
/// An `allow` entry of the config drops the occurrences of its lint inside the one sentence it
/// quotes; [`Report::exemptions`] says how each entry came out, and an entry that did not hold
/// fails the run.
pub fn check_repo(root: &Path, config: &Config, change: Option<&Change>) -> Result<Report, Error> {
    let mut report = Report {
        base: change.map(|change| Base {
            rev: change.base.clone(),
            merge_base: change.merge_base.clone(),
        }),
        config: allow::label(root, config),
        ..Report::default()
    };

    let tree = glob::walk(root)?;
    let history = History::of(root);
    let mut exemptions = Vec::new();
    for (file, section) in select(&tree, config)? {
        report.scanned.push(file.relative.clone());

        let contents = read(file)?;
        let text = decode(&contents);
        let checked = check_text(
            config,
            section,
            &file.relative,
            &contents,
            &text,
            &tree,
            &history,
        )?;
        report.findings.extend(checked.findings);
        exemptions.extend(checked.exemptions);
    }
    report.exemptions = allow::settle(config, &tree, exemptions);
    report.skipped = tree.skipped;
    report.unread_history = history.problem().map(str::to_string);
    if let Some(change) = change {
        allow::mark_added(root, config, change, &mut report.exemptions)?;
    }

    Ok(report)
}

/// The files of `tree` that the config selects, each with the section that selects it: the files
/// [`check_repo`] checks, and so the only ones a fix may touch.
pub(crate) fn select<'t, 'c>(
    tree: &'t Tree,
    config: &'c Config,
) -> Result<Vec<(&'t RepoFile, &'c Section)>, Error> {
    tree.files
        .iter()
        .filter_map(|file| match config.sole_section_for(&file.relative) {
            Ok(Some(section)) => Some(Ok((file, section))),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// The bytes of `file`.
pub(crate) fn read(file: &RepoFile) -> Result<Vec<u8>, Error> {
    std::fs::read(&file.absolute).map_err(|source| Error::Read {
        path: file.absolute.display().to_string(),
        source,
    })
}

/// `bytes` as the lints read them: the file's text when it is valid UTF-8, else the text with
/// each invalid byte replaced by one `$`, so an offset into the text is an offset into the file,
/// and `$` is inert in every reader. A lossy decode would turn an invalid byte into three.
/// [`check_repo`], [`check_file`] and `deslag explain` all read through this. `fix` reads a file
/// that is not UTF-8 through it only to learn whether it would edit the file, and does not edit it.
pub(crate) fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(text);
    }
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(std::iter::repeat_n('$', chunk.invalid().len()));
    }
    Cow::Owned(text)
}

/// Runs every lint over one file: `relative` is its path from the repo root, `contents` its bytes
/// and `tree` the repo it is in, which a lint that checks a path asks. A caller with no repo passes
/// [`Tree::default`], which is empty. The findings are in the order the lints run. A path no
/// section selects is read by the section for its extension, such as `[rust]` for `.rs`, and else as
/// `[md]` reads a file.
///
/// The `allow` entries of that section that name `relative` are applied, so the findings they
/// exempt are not returned, whether or not the section selects the file. An entry that does not
/// hold is dropped, not reported: [`check_repo`] reports it, and fails the run.
///
/// Git is not run, so `repo_paths` finds a path in the wrong letter case and no removed one.
pub fn check_file(
    config: &Config,
    relative: &str,
    contents: &[u8],
    tree: &Tree,
) -> Result<Vec<Finding>, Error> {
    let text = decode(contents);
    let section = config.section_to_read(relative)?;
    let history = History::default();
    Ok(check_text(config, section, relative, contents, &text, tree, &history)?.findings)
}

/// What running the lints over one file came to.
pub(crate) struct Checked<'a> {
    /// The document the lints read, for a caller that edits it.
    pub document: Document<'a>,
    /// What they found, in the order the lints ran, less what an `allow` entry exempts.
    pub findings: Vec<Finding>,
    /// How each `allow` entry that names the file came out, in the order of the config.
    pub exemptions: Vec<Exemption>,
}

/// Runs every lint over one file, as [`check_file`] does, given the `section` that selects it and
/// `text`, its `contents` decoded. Returns the document the lints read with what they found, for a
/// caller that edits it: the section's stack reads the file, so a fix reads a file as the check
/// does. The section's `allow` entries for the file are applied here, so
/// that `check`, `fix` and `--diff` agree on what is exempt: a fix never edits an exempted
/// occurrence. `history` answers for the paths `tree` lacks.
pub(crate) fn check_text<'a>(
    config: &Config,
    section: &Section,
    relative: &str,
    contents: &[u8],
    text: &'a str,
    tree: &Tree,
    history: &History,
) -> Result<Checked<'a>, Error> {
    let lints = section.lints_for(relative);
    let contradiction = lints.contradiction().or_else(|| {
        lints
            .banned_chars
            .as_ref()
            .and_then(banned_chars::contradiction)
    });
    if let Some(message) = contradiction {
        return Err(Error::Setting {
            path: config.path().display().to_string(),
            message: format!("for {relative}, {message}"),
        });
    }
    let document = section.stack.document(text);

    let mut findings = Vec::new();
    for lint in Lint::ALL {
        let violation = match lint {
            Lint::MaxSizeBytes => {
                max_size_bytes::check(contents, text, &document, lints.max_size_bytes.as_ref())
                    .map(Violation::MaxSizeBytes)
            }
            Lint::MaxEmphasis => max_emphasis::check(&document, lints.max_emphasis.as_ref())
                .map(Violation::MaxEmphasis),
            Lint::RepoLayout => {
                let dir = glob::parent(relative);
                repo_layout::check(&document, tree, dir, lints.repo_layout.as_ref())
                    .map(Violation::RepoLayout)
            }
            Lint::BannedChars => banned_chars::check(&document, lints.banned_chars.as_ref())
                .map(Violation::BannedChars),
            Lint::BannedPhrases => banned_phrases::check(&document, lints.banned_phrases.as_ref())
                .map(Violation::BannedPhrases),
            Lint::Density => {
                density::check(&document, lints.density.as_ref()).map(Violation::Density)
            }
            Lint::VerbsNoNouns => verbs_no_nouns::check(&document, lints.verbs_no_nouns.as_ref())
                .map(Violation::VerbsNoNouns),
            Lint::NotAtAll => {
                not_at_all::check(&document, lints.not_at_all.as_ref()).map(Violation::NotAtAll)
            }
            Lint::VerbsNothing => verbs_nothing::check(&document, lints.verbs_nothing.as_ref())
                .map(Violation::VerbsNothing),
            Lint::PossessiveOwn => possessive_own::check(&document, lints.possessive_own.as_ref())
                .map(Violation::PossessiveOwn),
            Lint::DenialTail => {
                denial_tail::check(&document, lints.denial_tail.as_ref()).map(Violation::DenialTail)
            }
            Lint::TableWidth => {
                table_width::check(&document, lints.table_width.as_ref()).map(Violation::TableWidth)
            }
            Lint::RepoPaths => {
                let settings = lints.repo_paths.as_ref();
                repo_paths::check(&document, tree, history, relative, settings)
                    .map(Violation::RepoPaths)
            }
        };
        findings.extend(violation.map(|violation| Finding {
            path: relative.to_string(),
            violation,
        }));
    }
    let entries: Vec<&Allow> = section.allow_for(relative).collect();
    let (findings, exemptions) = allow::apply(&document, &entries, findings);
    Ok(Checked {
        document,
        findings,
        exemptions,
    })
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::fs;
    use std::path::Path;

    use super::{Lint, decode, fill, unknown_placeholder};
    use crate::document::{Fences, Reader, Stack};

    /// A name in braces is a placeholder when it is letters and `_`; the other braces are text.
    #[test]
    fn fill_replaces_the_listed_names_and_leaves_the_rest() {
        let value = |name: &str| name.to_uppercase();
        let names = ["path", "max_size_bytes"];
        let cases = [
            (
                "Cut {path} to {max_size_bytes}.",
                "Cut PATH to MAX_SIZE_BYTES.",
            ),
            ("{size_bytes} stays", "{size_bytes} stays"),
            ("{{path}}", "{PATH}"),
            ("{ path } {} {pa th} {path", "{ path } {} {pa th} {path"),
            ("a {b} {path} c", "a {b} PATH c"),
        ];
        for (message, expected) in cases {
            assert_eq!(fill(message, &names, value), expected, "{message}");
        }
    }

    /// The first name a lint does not list is the one named; a message of listed names is fine.
    #[test]
    fn unknown_placeholder_names_the_first_unlisted_name() {
        let names = ["path"];
        assert_eq!(unknown_placeholder("{path} {x_y} {z}", &names), Some("x_y"));
        assert_eq!(unknown_placeholder("{path} {path}", &names), None);
        assert_eq!(unknown_placeholder("{} { a } {1}", &names), None);
    }

    /// A valid file reads as it is. An invalid byte is one `$` wherever it falls, so the text is
    /// as long as the bytes: alone, in front of a multi-byte character, cut off at the end, or
    /// inside a multi-byte sequence.
    #[test]
    fn decode_turns_each_invalid_byte_into_one_dollar() {
        let cases: [(&[u8], &str); 5] = [
            ("a \u{2014} b".as_bytes(), "a \u{2014} b"),
            (b"a \xff b", "a $ b"),
            (b"A \xff\xfe \xe2\x80\x94", "A $$ \u{2014}"),
            (b"ab \xe2\x80", "ab $$"),
            (b"a \xe2\x80b \xf0\x9f\x98", "a $$b $$$"),
        ];
        for (bytes, expected) in cases {
            let text = decode(bytes);
            assert_eq!(text, expected, "{bytes:?}");
            assert_eq!(text.len(), bytes.len(), "{bytes:?}");
        }
        assert!(matches!(decode(b"plain"), Cow::Borrowed(_)));
    }

    /// Markdown has what every lint needs. Plain text lacks the file and the blocks, so the lints
    /// that need them cannot run on it.
    #[test]
    fn markdown_provides_every_need_and_plain_text_only_prose() {
        let markdown = Stack::new(Reader::Markdown {
            fences: Fences::default(),
        });
        let plain = Stack::new(Reader::Plain);
        let refused: Vec<Lint> = Lint::ALL
            .into_iter()
            .filter(|lint| !plain.provides(lint.needs()))
            .collect();
        for lint in Lint::ALL {
            assert!(markdown.provides(lint.needs()), "{lint}");
        }
        assert_eq!(refused, [Lint::MaxSizeBytes, Lint::RepoLayout]);
    }

    /// A lint reads and quotes the file through `Document::text`, which knows where a range is in
    /// the text the lints read, and never slices `Document::source` itself.
    #[test]
    fn no_lint_slices_the_source() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lint");
        let slices = [concat!("source", "["), concat!("source", ".get(")];
        for entry in fs::read_dir(&dir).expect("src/lint/ is readable") {
            let path = entry.expect("an entry of src/lint/").path();
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let code = fs::read_to_string(&path).expect("a lint is readable");
            for slice in slices {
                assert!(
                    !code.contains(slice),
                    "{} holds `{slice}`; read through `Document::text`",
                    path.display()
                );
            }
        }
    }

    /// A message holding each of `names` in angle brackets, and what a report fills it to when
    /// `value` gives the name's text.
    fn message_of(names: &[&str], value: impl Fn(&str) -> String) -> (String, String) {
        let message: String = names.iter().map(|name| format!("<{{{name}}}>")).collect();
        let filled: String = names
            .iter()
            .map(|name| format!("<{}>", value(name)))
            .collect();
        (message, filled)
    }

    /// A `{name}` a lint lists that its render does not fill panics there, or prints as written.
    /// Each test below renders a message holding every name the lint lists, so that shows here
    /// and not in a report.
    #[test]
    fn max_size_bytes_fills_every_name_it_lists() {
        use super::max_size_bytes::{Bloat, Over, PLACEHOLDERS, render};
        let value = |name: &str| match name {
            "path" => "a.md".to_string(),
            "max_size_bytes" => "10".to_string(),
            _ => panic!("{name} has no test value"),
        };
        let (message, filled) = message_of(PLACEHOLDERS, value);
        let bloat = Bloat {
            size_bytes: 33,
            budget: 10,
            message: Some(message),
        };
        assert!(render("a.md", &Over::Bloat(bloat)).contains(&filled));
    }

    #[test]
    fn max_emphasis_fills_every_name_it_lists() {
        use super::max_emphasis::{Measure, Over, PLACEHOLDERS, render};
        let value = |name: &str| match name {
            "path" => "a.md".to_string(),
            "free_spans" => "3".to_string(),
            "max_percent" => "5".to_string(),
            _ => panic!("{name} has no test value"),
        };
        let (message, filled) = message_of(PLACEHOLDERS, value);
        let over = Over {
            measure: Measure::default(),
            free_spans: 3,
            max_percent: 5.0,
            message: Some(message),
        };
        assert!(render("a.md", &over).contains(&filled));
    }

    #[test]
    fn repo_layout_fills_every_name_it_lists() {
        use super::repo_layout::{Over, PLACEHOLDERS, render};
        let value = |name: &str| match name {
            "path" => "a.md".to_string(),
            "heading" => "Layout".to_string(),
            "min_entries" => "2".to_string(),
            "max_entries" => "9".to_string(),
            "max_width" => "80".to_string(),
            _ => panic!("{name} has no test value"),
        };
        let (message, filled) = message_of(PLACEHOLDERS, value);
        let over = Over {
            heading: "Layout".to_string(),
            min_entries: 2,
            max_entries: 9,
            max_width: 80,
            problems: Vec::new(),
            message: Some(message),
        };
        assert!(render("a.md", &over).contains(&filled));
    }

    #[test]
    fn density_fills_every_name_it_lists() {
        use super::density::{Over, PLACEHOLDERS, render};
        let value = |name: &str| match name {
            "path" => "a.md".to_string(),
            "max_paragraph_chars" => "700".to_string(),
            "max_item_chars" => "300".to_string(),
            _ => panic!("{name} has no test value"),
        };
        let (message, filled) = message_of(PLACEHOLDERS, value);
        let over = Over {
            blocks: Vec::new(),
            max_paragraph_chars: 700,
            max_item_chars: 300,
            message: Some(message),
        };
        assert!(render("a.md", &over).contains(&filled));
    }

    #[test]
    fn table_width_fills_every_name_it_lists() {
        use super::table_width::{Over, PLACEHOLDERS, render};
        let value = |name: &str| match name {
            "path" => "a.md".to_string(),
            "max_chars" => "100".to_string(),
            _ => panic!("{name} has no test value"),
        };
        let (message, filled) = message_of(PLACEHOLDERS, value);
        let over = Over {
            tables: Vec::new(),
            max_chars: 100,
            message: Some(message),
        };
        assert!(render("a.md", &over).contains(&filled));
    }

    /// The lints whose message may hold `{path}` only.
    #[test]
    fn the_path_only_lints_fill_path() {
        use super::{
            banned_chars, banned_phrases, denial_tail, not_at_all, possessive_own, repo_paths,
            verbs_no_nouns, verbs_nothing,
        };
        let path_only = |names: &[&str]| {
            assert_eq!(names, ["path"]);
            message_of(names, |_| "a.md".to_string())
        };
        let (message, filled) = path_only(banned_chars::PLACEHOLDERS);
        let over = banned_chars::Over {
            banned: Vec::new(),
            message: Some(message),
        };
        assert!(banned_chars::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(banned_phrases::PLACEHOLDERS);
        let over = banned_phrases::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(banned_phrases::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(not_at_all::PLACEHOLDERS);
        let over = not_at_all::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(not_at_all::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(possessive_own::PLACEHOLDERS);
        let over = possessive_own::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(possessive_own::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(denial_tail::PLACEHOLDERS);
        let over = denial_tail::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(denial_tail::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(verbs_no_nouns::PLACEHOLDERS);
        let over = verbs_no_nouns::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(verbs_no_nouns::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(verbs_nothing::PLACEHOLDERS);
        let over = verbs_nothing::Over {
            matches: Vec::new(),
            message: Some(message),
        };
        assert!(verbs_nothing::render("a.md", &over).contains(&filled));

        let (message, filled) = path_only(repo_paths::PLACEHOLDERS);
        let over = repo_paths::Over {
            missing: Vec::new(),
            message: Some(message),
        };
        assert!(repo_paths::render("a.md", &over).contains(&filled));
    }
}
