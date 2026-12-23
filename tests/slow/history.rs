//! Tests for what `repo_paths` asks git, in temp git repositories built as `tests/slow/diff.rs`
//! builds them.

use crate::common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::git::{commit, git, hermetic};
use common::{Repo, code, stderr};

const CONFIG: &str = "schema_version = 2\n\n[md.lints.repo_paths]\n";

/// The start of the line that says the history could not be read.
const UNREAD: &str = "deslag: warning: repo_paths cannot read the git history";

/// Runs `deslag check` in `dir`, with git's trace going to `trace` when there is one.
fn check(dir: &Path, trace: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_deslag"));
    hermetic(command.arg("check").current_dir(dir));
    if let Some(trace) = trace {
        command.env("GIT_TRACE", trace);
    }
    command.output().expect("deslag runs")
}

/// What `deslag check` lists of the paths in `dir`, one to a line, each without its line number.
fn listed(dir: &Path) -> Vec<String> {
    let printed = stderr(&check(dir, None));
    assert!(!printed.contains(UNREAD), "{printed}");
    printed
        .lines()
        .filter_map(|line| line.strip_prefix("  line "))
        .filter_map(|line| line.split_once(": "))
        .map(|(_, note)| note.to_string())
        .collect()
}

/// A repository on `main` with [`CONFIG`] and `files` committed.
fn repo(files: &[(&str, &str)]) -> Repo {
    let repo = Repo::new();
    git(repo.root(), &["init", "-q", "-b", "main"]);
    repo.write("deslag.toml", CONFIG);
    for (path, text) in files {
        repo.write(path, text);
    }
    commit(repo.root(), "first");
    repo
}

/// The hash of HEAD of `repo` and its day, as a report names them.
fn head(repo: &Repo) -> String {
    let named = git(repo.root(), &["log", "-1", "--format=commit %h on %cs"]);
    named.trim().to_string()
}

#[test]
fn a_report_names_the_commit_that_removed_a_path_and_where_it_went() {
    let guide = "`src/a.rs`, `src/old/`, `src/old/c.rs`, `src/e.rs` and `src/never.rs`.\n";
    let repo = repo(&[
        ("guide.md", guide),
        ("src/a.rs", "a"),
        ("src/old/b.rs", "b"),
        ("src/old/c.rs", "c"),
        ("src/e.rs", "e"),
    ]);
    let root = repo.root();
    git(root, &["mv", "src/a.rs", "src/b.rs"]);
    commit(root, "move a file");
    let a = head(&repo);
    git(root, &["mv", "src/b.rs", "src/c.rs"]);
    commit(root, "move it again");
    git(root, &["mv", "src/old", "core"]);
    commit(root, "move a directory");
    let old = head(&repo);
    fs::remove_file(root.join("src/e.rs")).expect("a removable file");

    assert_eq!(
        listed(root),
        [
            format!("src/a.rs was moved in {a}, and is now src/c.rs"),
            format!("src/old/ was moved in {old}, and is now core/"),
            format!("src/old/c.rs was moved in {old}, and is now core/c.rs"),
            "src/e.rs was removed since the last commit".to_string(),
        ]
    );
}

/// The writer of a doc that came after the removal did not have the path, so they mean another.
#[test]
fn a_path_that_was_gone_before_the_doc_came_is_not_reported() {
    let repo = repo(&[
        ("old.md", "`src/a.rs`\n"),
        ("src/a.rs", ""),
        ("src/b.rs", ""),
    ]);
    git(repo.root(), &["rm", "-q", "src/a.rs"]);
    commit(repo.root(), "remove a file");
    repo.write("new.md", "`src/a.rs`\n");
    commit(repo.root(), "add a doc");
    git(repo.root(), &["mv", "old.md", "moved.md"]);
    commit(repo.root(), "move the first doc");

    let printed = stderr(&check(repo.root(), None));
    assert!(printed.contains("moved.md names 1 path"), "{printed}");
    assert!(!printed.contains("new.md"), "{printed}");
}

/// The config may sit below the top of the git repository, a name may need quoting, and one that
/// opens with `-` or `:` is an option or a pattern to git where it is an argument.
#[test]
fn a_nested_root_and_odd_names_are_read() {
    let names = ["src/é.rs", "-odd/a.rs", "src/-b.rs", "src/+c.rs"];
    let guide: String = names.iter().map(|name| format!("`{name}`\n\n")).collect();
    let repo = Repo::new();
    git(repo.root(), &["init", "-q", "-b", "main"]);
    repo.write("sub/deslag.toml", CONFIG);
    repo.write("sub/guide.md", &guide);
    repo.write("sub/:odd/:a.rs", "");
    for name in names {
        repo.write(&format!("sub/{name}"), name);
    }
    commit(repo.root(), "first");
    git(repo.root(), &["rm", "-q", "-r", "sub/src", "sub/-odd"]);
    git(repo.root(), &["rm", "-q", ":(literal)sub/:odd/:a.rs"]);
    commit(repo.root(), "remove them");

    let commit = head(&repo);
    let wanted = names.map(|name| format!("{name} was removed in {commit}"));
    assert_eq!(listed(&repo.root().join("sub")), wanted);
}

/// Three commands answer for any number of paths, and none runs when every path is there.
#[test]
fn git_runs_a_fixed_number_of_times_and_only_when_a_path_is_missing() {
    let repo = repo(&[
        ("a.md", "`src/a.rs`, `src/b.rs` and `src/never.rs`.\n"),
        ("b.md", "`src/a.rs`, `src/b.rs` and `src/other.rs`.\n"),
        ("src/a.rs", ""),
        ("src/b.rs", ""),
    ]);
    let runs = |trace: &str| {
        let trace = repo.root().join(".git").join(trace);
        check(repo.root(), Some(&trace));
        let traced = fs::read_to_string(&trace).unwrap_or_default();
        traced.matches("trace: built-in: git").count()
    };
    assert_eq!(runs("missing"), 3);
    repo.write("a.md", "`src/a.rs`\n");
    repo.write("b.md", "`src/b.rs`\n");
    assert_eq!(runs("present"), 0);
}

/// A shallow clone and a clone without its trees do not hold the history. The run says so once, does
/// not fetch, and still reports the wrong letter case.
#[test]
fn a_clone_without_the_history_warns_once_and_reports_the_wrong_case_alone() {
    let origin = repo(&[
        ("a.md", "`src/a.rs` and `src/B.rs`.\n"),
        ("b.md", "`src/a.rs`\n"),
        ("src/a.rs", ""),
        ("src/b.rs", ""),
    ]);
    git(origin.root(), &["config", "uploadpack.allowFilter", "true"]);
    git(origin.root(), &["rm", "-q", "src/a.rs"]);
    commit(origin.root(), "remove a file");
    let url = format!("file://{}", origin.root().display());

    for limit in ["--depth=1", "--filter=tree:0"] {
        let clones = Repo::new();
        git(clones.root(), &["clone", "-q", limit, &url, "clone"]);
        let output = check(&clones.root().join("clone"), None);
        let printed = stderr(&output);
        assert_eq!(code(&output), 1, "{limit}: {printed}");
        assert_eq!(printed.matches(UNREAD).count(), 1, "{limit}: {printed}");
        assert!(printed.contains("wrong letter case"), "{limit}: {printed}");
        assert!(!printed.contains("was removed"), "{limit}: {printed}");
    }

    let clones = Repo::new();
    git(
        clones.root(),
        &["clone", "-q", "--filter=blob:none", &url, "clone"],
    );
    let commit = head(&origin);
    assert_eq!(
        listed(&clones.root().join("clone")),
        [
            format!("src/a.rs was removed in {commit}"),
            "src/B.rs is in the wrong letter case; the repo spells it src/b.rs".to_string(),
            format!("src/a.rs was removed in {commit}"),
        ]
    );
}
