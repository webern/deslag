//! The command line, defined with clap.

use std::path::PathBuf;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};

use crate::version::{current_release, parse_release};

/// The `deslag` command line.
#[derive(Debug, Parser)]
#[command(
    name = "deslag",
    version,
    about = "A linter for LLM-authored prose.",
    long_about = None,
)]
pub struct Cli {
    /// The subcommand to run.
    #[command(subcommand)]
    pub command: Command,
}

/// What deslag can be asked to do.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check every file the config selects against the lints it turns on
    Check(CheckArgs),
    /// Make the edits the lints name where they are provably safe, then check as `check` does
    Fix(FixArgs),
    /// Print the settings the config gives each file, and the overrides they come from
    Explain(ExplainArgs),
    /// Print how to set deslag up in a repo, written for an agent to follow
    Instructions(InstructionsArgs),
    /// Write a config where there is none, turning on every lint, phrase and group of characters
    /// deslag has, for the person to tune
    Init(InitArgs),
    /// Edit the config for this deslag: rename or delete the settings it renamed or removed, and
    /// record the version once nothing is new
    Update(ConfigUpdateArgs),
}

/// How `deslag check` and `deslag fix` read the config and what they print.
#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Read the config from this file instead of the canonical locations
    #[arg(long, value_name = "PATH")]
    pub config_path: Option<PathBuf>,
    /// What to print on standard output; the text report goes to standard error in every format
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
    /// Read the change from where REV and HEAD meet to the working tree, such as with
    /// `origin/main`, and give a notice for each allow entry it adds or changes; the whole tree is
    /// checked
    #[arg(long, value_name = "REV")]
    pub base: Option<String>,
}

/// Arguments to `deslag check`.
#[derive(Debug, Args)]
pub struct CheckArgs {
    /// How to read the config and what to print
    #[command(flatten)]
    pub report: ReportArgs,
    /// Report only what the change from where BASE and HEAD meet to the working tree touched, such
    /// as with `origin/main`: a step toward a clean tree, which the whole check still gates. It
    /// gives the notices `--base` does. An allow entry that does not hold fails it wherever its
    /// file is
    #[arg(long, value_name = "BASE", conflicts_with = "base")]
    pub diff: Option<String>,
}

/// Arguments to `deslag fix`.
#[derive(Debug, Args)]
pub struct FixArgs {
    /// How to read the config and what to print after fixing, as for `deslag check`
    #[command(flatten)]
    pub report: ReportArgs,
    /// Say what would be fixed and leave the files as they are
    #[arg(long)]
    pub dry_run: bool,
    /// The files to fix, relative to the root, the directory of the config; every file
    /// `deslag check` reads when none
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,
}

/// What `deslag check` prints on standard output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Nothing
    Text,
    /// One JSON document, whose schema `deslag instructions output-schema` prints
    Json,
    /// One SARIF 2.1.0 log, for GitHub code scanning
    Sarif,
    /// One GitHub Actions workflow command per finding, to annotate the files
    Github,
}

/// Arguments to `deslag explain`.
#[derive(Debug, Args)]
pub struct ExplainArgs {
    /// Read the config from this file instead of the canonical locations
    #[arg(long, value_name = "PATH")]
    pub config_path: Option<PathBuf>,
    /// The files to explain, relative to the root, the directory of the config
    #[arg(required = true, value_name = "PATH")]
    pub paths: Vec<PathBuf>,
}

/// Arguments to `deslag instructions`.
#[derive(Debug, Args)]
pub struct InstructionsArgs {
    /// What to print instead of the setup guide.
    #[command(subcommand)]
    pub topic: Option<Topic>,
}

/// What `deslag instructions` can print besides the setup guide.
#[derive(Debug, Subcommand)]
pub enum Topic {
    /// Print what each lint fails, and a table that turns it on
    Lints,
    /// Print the JSON schema of the config file
    ConfigSchema,
    /// Print the JSON schema of what `deslag check --format json` prints
    OutputSchema,
    /// Print what is new in this deslag since the release the config was last updated by
    Update(UpdateArgs),
}

/// The help `deslag instructions --help` prints, which the guide ends with so that an agent which
/// runs the bare command learns what else it can print.
pub fn instructions_help() -> String {
    let mut cli = Cli::command();
    // Built as parsing builds it, so the usage line names the command as it was invoked.
    cli.build();
    let instructions = cli
        .find_subcommand_mut("instructions")
        .expect("the command line has the instructions subcommand");
    instructions.render_help().to_string()
}

/// Arguments to `deslag instructions update`.
#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Show what is new since this release, such as 0.0.1, instead of since the config's
    /// `deslag_version`
    #[arg(
        long,
        value_name = "VERSION",
        value_parser = release_no_newer_than_this_deslag,
        conflicts_with = "config_path"
    )]
    pub since: Option<semver::Version>,
    /// Read the config from this file instead of the canonical locations
    #[arg(long, value_name = "PATH")]
    pub config_path: Option<PathBuf>,
    /// What to print on standard output
    #[arg(long, value_enum, default_value_t = UpdateFormat::Text)]
    pub format: UpdateFormat,
}

/// Arguments to `deslag init`.
#[derive(Debug, Args)]
pub struct InitArgs {
    /// Write the config to this file instead of deslag.toml at the top of the work tree: a
    /// canonical .toml location of this directory or one above it, within the work tree
    #[arg(long, value_name = "PATH")]
    pub config_path: Option<PathBuf>,
}

/// Arguments to `deslag update`.
#[derive(Debug, Args)]
pub struct ConfigUpdateArgs {
    /// Edit this config file instead of the one in the canonical locations
    #[arg(long, value_name = "PATH")]
    pub config_path: Option<PathBuf>,
    /// Say what would be edited and leave the config as it is
    #[arg(long)]
    pub dry_run: bool,
    /// Set `deslag_version` to this release, which must be the one running, even though it has
    /// entries the config has not seen; `deslag instructions update` ends with this command, for
    /// once the person has chosen. Without it the version is recorded only when nothing is new
    #[arg(long, value_name = "VERSION", value_parser = running_release)]
    pub to: Option<semver::Version>,
}

/// What `deslag instructions update` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UpdateFormat {
    /// Markdown for an agent to follow
    Text,
    /// One JSON document with the same entries, for a program
    Json,
}

/// The release `--since` names, which may not be newer than this deslag: nothing is known of what
/// a later one adds.
fn release_no_newer_than_this_deslag(text: &str) -> Result<semver::Version, String> {
    let release = parse_release(text).map_err(|error| error.to_string())?;
    let current = current_release();
    if release > current {
        return Err(format!(
            "{release} is newer than this deslag, {current}; upgrade deslag"
        ));
    }
    Ok(release)
}

/// The release `--to` names, which must be the one running: there is no moving a config to another.
fn running_release(text: &str) -> Result<semver::Version, String> {
    let release = parse_release(text).map_err(|error| error.to_string())?;
    let current = current_release();
    if release != current {
        return Err(format!(
            "{release} is not the release running, {current}: the version a config is updated to \
             is the one that updates it"
        ));
    }
    Ok(release)
}
