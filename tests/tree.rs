//! Tests for the tree a walk leaves behind: what it says of a path, that it says so whatever is on
//! the disk, and that it and the walk agree on what is ignored.

mod common;

use std::collections::BTreeSet;
use std::path::Path;

use common::Repo;
use deslag::glob::{Answer, Tree, Unlisted, walk};

const IGNORED: Answer = Answer::Unlisted(Unlisted::Ignored);

fn walked(repo: &Repo) -> Tree {
    walk(repo.root()).expect("a readable repo")
}

fn wrong_case(spelled: &str) -> Answer {
    Answer::WrongCase {
        spelled: spelled.to_string(),
    }
}

/// Asserts what `tree` says of each path, as a file in the directory beside it writes it.
fn assert_answers(tree: &Tree, cases: &[(&str, &str, Answer)]) {
    for (dir, path, expected) in cases {
        assert_eq!(&tree.lookup(dir, path), expected, "{path} in {dir:?}");
    }
}

#[test]
fn a_path_is_looked_up_as_the_file_that_holds_it_writes_it() {
    let repo = Repo::new();
    for path in ["Makefile", "src/lib.rs", "src/tag/mod.rs", ".github/ci.yml"] {
        repo.write(path, "");
    }
    std::fs::create_dir(repo.root().join("empty")).expect("a directory");
    assert_answers(
        &walked(&repo),
        &[
            ("", "src/lib.rs", Answer::File),
            ("", "./src//lib.rs", Answer::File),
            ("", "src/tag/", Answer::Directory),
            ("", "src/tag", Answer::Directory),
            ("", ".", Answer::Directory),
            ("", ".github/ci.yml", Answer::File),
            ("src", "lib.rs", Answer::File),
            ("src/tag", "../../Makefile", Answer::File),
            ("src", "Makefile", Answer::Missing),
            ("", "Makefile/x", Answer::Missing),
            // The start of a name is not a directory.
            ("", "src/ta", Answer::Missing),
            ("", "empty/", Answer::Missing),
            ("", ".git/hooks/", IGNORED),
            ("src", "../../elsewhere", Answer::Outside),
            ("", "/etc/hosts", Answer::Outside),
        ],
    );
}

#[test]
fn a_second_case_of_a_path_is_answered_with_the_one_the_repo_has() {
    let repo = Repo::new();
    repo.write(".gitignore", "/src/out/\n/Docs/\n");
    repo.write("src/.gitignore", "gen/\n");
    repo.write("src/lib.rs", "");
    repo.write("docs/a.md", "");
    assert_answers(
        &walked(&repo),
        &[
            ("", "SRC/lib.rs", wrong_case("src/lib.rs")),
            ("", "src/Lib.rs", wrong_case("src/lib.rs")),
            ("", "Src/", wrong_case("src")),
            ("docs", "../SRC/LIB.RS", wrong_case("src/lib.rs")),
            ("", "SRC/gone.rs", Answer::Missing),
            // An ignored path under a directory in the wrong case.
            ("", "SRC/out/a", wrong_case("src/out/a")),
            ("", "SRC/gen/a", wrong_case("src/gen/a")),
            // The rules are exact too, and they cover this spelling.
            ("", "Docs/", IGNORED),
        ],
    );
}

#[test]
fn the_two_unicode_forms_of_a_name_are_one_spelling() {
    let (composed, combining) = ("\u{e9}t\u{e9}/a\u{fa}.md", "e\u{301}te\u{301}/au\u{301}.md");
    for (on_disk, listed) in [(composed, combining), (combining, composed)] {
        let repo = Repo::new();
        repo.write(on_disk, "");
        let tree = walked(&repo);
        assert_eq!(tree.lookup("", on_disk), Answer::File);
        assert_eq!(tree.lookup("", listed), Answer::File);
        assert_eq!(
            tree.lookup("", "e\u{301}te\u{301}/"),
            Answer::Directory,
            "{on_disk}"
        );
        let shouted = tree.lookup("", "\u{c9}T\u{c9}/a\u{fa}.md");
        assert!(matches!(shouted, Answer::WrongCase { .. }), "{shouted:?}");
        assert_eq!(tree.lookup("", "ete/au.md"), Answer::Missing);
    }
}

/// Every regular file under `dir`, relative to `root`, but for what is in `.git`.
fn on_disk(root: &Path, dir: &Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("a readable directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            if !path.ends_with(".git") {
                on_disk(root, &path, found);
            }
            continue;
        }
        let relative = path.strip_prefix(root).expect("a path under the root");
        found.insert(relative.to_str().expect("UTF-8").replace('\\', "/"));
    }
}

/// The tree and the walk ask the same rules: each file the walk lists is one, each it skips is
/// ignored, and a skipped file is still ignored once it is gone.
#[test]
fn a_file_the_walk_skips_is_ignored_and_one_it_lists_is_not() {
    let repo = Repo::new();
    repo.mark_work_tree();
    let rules = [
        (".git/info/exclude", "/private/\n"),
        (
            ".gitignore",
            "build/\n*.log\n/out/*\n!/out/keep/\nnotes\n!notes/\n",
        ),
        (".ignore", "!kept.log\n"),
        ("src/.gitignore", "!trace.log\n/gen/\n"),
        ("src/deep/.gitignore", "*\n!.gitignore\n!only.rs\n"),
    ];
    for (path, text) in rules {
        repo.write(path, text);
    }
    for path in [
        "private/a.md",
        "src/private/a.md",
        "build/a",
        "src/build/b/c",
        "a.log",
        "kept.log",
        "src/trace.log",
        "src/b.log",
        "out/a",
        "out/keep/a",
        "src/out/a",
        "gen/a",
        "src/gen/a",
        "src/deep/only.rs",
        "src/deep/other.rs",
        "src/deep/er/only.rs",
        "notes/a",
        "src/notes",
    ] {
        repo.write(path, "");
    }

    let tree = walked(&repo);
    let listed: BTreeSet<String> = tree
        .files
        .iter()
        .map(|file| file.relative.clone())
        .collect();
    let mut all = BTreeSet::new();
    on_disk(repo.root(), repo.root(), &mut all);
    let skipped: Vec<&String> = all.difference(&listed).collect();
    assert!(listed.len() > 5 && skipped.len() > 5, "{listed:?}");

    for path in &listed {
        assert_eq!(tree.lookup("", path), Answer::File, "{path}");
    }
    for path in &skipped {
        assert_eq!(tree.lookup("", path), IGNORED, "{path}");
        std::fs::remove_file(repo.root().join(path)).expect("a removable file");
    }
    let tree = walked(&repo);
    for path in skipped {
        assert_eq!(tree.lookup("", path), IGNORED, "{path}, once it is gone");
    }
}

/// A rule may be for a directory alone. A path that is not on disk is asked as both, unless it
/// ends in `/`.
#[test]
fn a_rule_for_a_directory_covers_a_path_written_without_a_slash() {
    let repo = Repo::new();
    repo.write(".gitignore", "target/\nnotes\n!notes/\n");
    assert_answers(
        &walked(&repo),
        &[
            ("", "target", IGNORED),
            ("", "target/", IGNORED),
            ("", "crates/a/target/debug", IGNORED),
            ("", "notes", IGNORED),
            ("", "notes/", Answer::Missing),
        ],
    );
}

#[cfg(unix)]
#[test]
fn a_link_is_unlisted_when_it_leads_somewhere() {
    use std::os::unix::fs::symlink;

    let to_file = Answer::Unlisted(Unlisted::Link { directory: false });
    let to_directory = Answer::Unlisted(Unlisted::Link { directory: true });
    let elsewhere = Repo::new();
    elsewhere.write("shared/a.md", "");
    let outside = elsewhere.root().join("shared");
    let repo = Repo::new();
    repo.write(".gitignore", "/build/\n/local\n");
    repo.write(".agents/skills/commit/SKILL.md", "");
    repo.write("AGENTS.md", "");
    repo.write(".claude/settings.json", "");
    for (target, link) in [
        (Path::new("../.agents/skills"), ".claude/skills"),
        (Path::new("AGENTS.md"), "CLAUDE.md"),
        (Path::new("CLAUDE.md"), "GEMINI.md"),
        (Path::new("gone.md"), "dangling.md"),
        (Path::new("agents.md"), "folded.md"),
        (Path::new("build/out"), "latest"),
        (Path::new("AGENTS.md"), "local"),
        (Path::new("ring-b"), "ring-a"),
        (Path::new("ring-a"), "ring-b"),
        (Path::new("."), "self"),
        (outside.as_path(), "shared"),
        (&repo.root().join(".agents"), "absolute"),
    ] {
        symlink(target, repo.root().join(link)).expect("a link");
    }
    assert_answers(
        &walked(&repo),
        &[
            ("", ".claude/skills", to_directory.clone()),
            (".claude", "skills/commit/SKILL.md", to_file.clone()),
            ("", ".claude/skills/gone", Answer::Missing),
            (
                "",
                ".claude/Skills/commit",
                wrong_case(".claude/skills/commit"),
            ),
            (
                "",
                ".claude/skills/Commit",
                wrong_case(".claude/skills/commit"),
            ),
            ("", "CLAUDE.md", to_file.clone()),
            ("", "GEMINI.md", to_file.clone()),
            ("", "claude.md", wrong_case("CLAUDE.md")),
            ("", "dangling.md", Answer::Missing),
            ("", "folded.md", Answer::Missing),
            // What it leads to is ignored, so it leads somewhere once the repo is built.
            ("", "latest", IGNORED),
            ("", "local", IGNORED),
            ("", "ring-a", Answer::Missing),
            ("", "self/self/AGENTS.md", to_file.clone()),
            ("", "shared", to_directory.clone()),
            ("", "shared/a.md", to_file),
            ("", "shared/b.md", Answer::Missing),
            ("", "absolute/skills/", to_directory),
        ],
    );
}

/// Git holds a link, so it holds the directory of one, and that of a link that leads nowhere.
#[cfg(unix)]
#[test]
fn a_directory_that_holds_only_links_is_a_directory() {
    use std::os::unix::fs::symlink;

    let repo = Repo::new();
    repo.write(".gitignore", "/build/\n");
    repo.write(".agents/skills/a.md", "");
    for (target, link) in [
        ("../.agents/skills", ".claude/skills"),
        ("gone", "old/deep/link"),
        ("../.agents", "build/link"),
    ] {
        let link = repo.root().join(link);
        std::fs::create_dir_all(link.parent().expect("a parent")).expect("a directory");
        symlink(target, link).expect("a link");
    }
    assert_answers(
        &walked(&repo),
        &[
            ("", ".claude/", Answer::Directory),
            ("", ".Claude/", wrong_case(".claude")),
            ("", "old/", Answer::Directory),
            ("", "old/deep", Answer::Directory),
            ("", "old/dee", Answer::Missing),
            ("", "build/", IGNORED),
        ],
    );
}

/// The root a run is given may be reached through a link, as the temp directory of a Mac is, while
/// a link in the repo holds the path without it.
#[cfg(unix)]
#[test]
fn an_absolute_link_is_under_the_root_however_the_root_is_reached() {
    use std::os::unix::fs::symlink;

    let outer = Repo::new();
    outer.write("real/.gitignore", "/build/\n");
    outer.write("real/src/lib.rs", "");
    symlink("real", outer.root().join("alias")).expect("a link");
    let real = outer
        .root()
        .canonicalize()
        .expect("a real path")
        .join("real");
    symlink(real.join("build/out"), real.join("latest")).expect("a link");
    symlink(real.join("SRC"), real.join("folded")).expect("a link");

    let tree = walk(&outer.root().join("alias")).expect("a readable repo");
    // The disk has neither `build` nor, unless it folds case, `SRC`.
    assert_answers(
        &tree,
        &[("", "latest", IGNORED), ("", "folded", Answer::Missing)],
    );
}

#[cfg(unix)]
#[test]
fn what_cannot_be_read_is_unlisted_and_makes_a_directory_of_what_holds_it() {
    use std::os::unix::fs::PermissionsExt;

    let unreadable = Answer::Unlisted(Unlisted::Unreadable);
    let repo = Repo::new();
    repo.write("p/locked/a", "");
    let locked = repo.root().join("p/locked");
    let mode = |mode| {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).expect("a mode")
    };
    mode(0o000);
    // Root can read it all the same.
    let readable = std::fs::read_dir(&locked).is_ok();
    let tree = walked(&repo);
    mode(0o755);
    if readable {
        return;
    }
    assert_answers(
        &tree,
        &[
            ("", "p/locked/", unreadable.clone()),
            ("", "p/locked/a", unreadable),
            ("", "p/", Answer::Directory),
            ("", "p/other", Answer::Missing),
        ],
    );
}

/// A submodule that is not checked out is an empty directory, or is not on disk.
#[test]
fn a_submodule_is_unlisted_whether_or_not_it_is_checked_out() {
    let submodule = Answer::Unlisted(Unlisted::Submodule);
    let gitmodules = "[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ../lib\n";
    let absent = Repo::new();
    absent.write(".gitmodules", gitmodules);
    let empty = Repo::new();
    empty.write(".gitmodules", gitmodules);
    std::fs::create_dir_all(empty.root().join("vendor/lib")).expect("a directory");
    let checked_out = Repo::new();
    checked_out.write(".gitmodules", gitmodules);
    checked_out.write("vendor/lib/.git", "gitdir: ../../.git/modules/lib\n");
    checked_out.write("vendor/lib/src/a.c", "");

    for repo in [&absent, &empty, &checked_out] {
        assert_answers(
            &walked(repo),
            &[
                ("", "vendor/lib", submodule.clone()),
                ("", "vendor/lib/", submodule.clone()),
                ("vendor", "lib/src/gone.c", submodule.clone()),
                ("", "vendor/lib/SRC/a.c", submodule.clone()),
                ("", "Vendor/lib", wrong_case("vendor/lib")),
                ("", "vendor/", Answer::Directory),
                ("", "vendor/other", Answer::Missing),
                ("", "vendor/library", Answer::Missing),
            ],
        );
    }
    let listed = "vendor/lib/src/a.c";
    assert_eq!(walked(&empty).lookup("", listed), submodule);
    assert_eq!(walked(&checked_out).lookup("", listed), Answer::File);
}

#[test]
fn a_gitmodules_that_names_no_path_below_the_root_changes_nothing() {
    for path in ["", ".", "..", "../a", "/a", "\"a"] {
        let repo = Repo::new();
        repo.write(
            ".gitmodules",
            &format!("[submodule \"a\"]\n\tpath = {path}\n"),
        );
        let tree = walked(&repo);
        assert_eq!(tree.lookup("", "a"), Answer::Missing, "{path:?}");
        assert_eq!(tree.lookup("", "."), Answer::Directory, "{path:?}");
    }
}

#[test]
fn an_empty_tree_holds_no_path() {
    assert_answers(
        &Tree::default(),
        &[
            ("docs", "a.md", Answer::Missing),
            ("docs", "../target/", Answer::Missing),
            ("docs", "../../a.md", Answer::Outside),
        ],
    );
}
