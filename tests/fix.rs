//! Tests for `deslag fix`: which edits `Document::apply` proves and which it refuses, and what the
//! command writes, prints and exits with. The cases under `tests/cases/banned_chars/fix_*` pin its
//! report; these pin the bytes it writes.

mod common;

use std::fs;

use common::{Repo, code, stderr, stdout};
use deslag::Document;
use deslag::document::{Edit, Refusal};

/// A config that turns on `banned_chars` with its default groups.
const CONFIG: &str = "schema_version = 2\n\n[md.lints.banned_chars]\ngroups = { dashes = true, arrows = true, ellipsis = true, bullets = true, math = true, checks = true, section = true, box_drawing = true, spaces = true, invisible = true, quotes = true }\n";

/// Replaces every `from` in `text` with `to` through [`Document::apply`]. Returns the text made
/// and why each edit was refused.
fn replace(text: &str, from: &str, to: &str) -> (String, Vec<Option<Refusal>>) {
    let edits: Vec<Edit> = text
        .match_indices(from)
        .map(|(at, found)| Edit {
            range: at..at + found.len(),
            replacement: to.to_string(),
        })
        .collect();
    assert!(!edits.is_empty(), "{from:?} is not in {text:?}");
    let applied = Document::markdown(text)
        .apply(&edits)
        .expect("edits apart and on characters");
    (applied.text, applied.refused)
}

/// Why each edit that replaces a `from` in `text` with `to` is refused.
fn refused(text: &str, from: &str, to: &str) -> Vec<Option<Refusal>> {
    replace(text, from, to).1
}

/// What `deslag fix` prints when it reports on no file.
const NOTHING: &str = "deslag fixed nothing: fix replaces only the characters that `banned_chars` names, \
                       and no file holds one it can replace.\n\n";

/// A repo with the default config and `README.md` holding `text`.
fn repo_with(text: &str) -> Repo {
    let repo = Repo::new();
    repo.write("deslag.toml", CONFIG);
    repo.write("README.md", text);
    repo
}

/// The bytes of `relative` in `repo`.
fn read(repo: &Repo, relative: &str) -> Vec<u8> {
    fs::read(repo.root().join(relative)).expect("a readable file")
}

#[test]
fn an_edit_in_prose_is_made() {
    let text = "# A \u{2014} b\n\nC \u{2014} d, *e \u{2014} f* and [g \u{2014} h](https://x.org).\n\n\
                - i \u{2014} j\n\n> k \u{2014} l\n\n| m \u{2014} n |\n| - |\n| o \u{2014} p |\n";
    let (made, refused) = replace(text, "\u{2014}", "-");
    assert_eq!(made, text.replace('\u{2014}', "-"));
    assert!(refused.iter().all(Option::is_none), "{refused:?}");
}

#[test]
fn an_edit_outside_prose_is_refused() {
    for (text, from, want) in [
        (
            "---\ntitle: a \u{2014} b\n---\n\n# T\n",
            "\u{2014}",
            Refusal::Frontmatter,
        ),
        ("<div>\na \u{2014} b\n</div>\n", "\u{2014}", Refusal::Html),
        (
            "A <span title=\"a\u{2014}b\">c</span>.\n",
            "\u{2014}",
            Refusal::Html,
        ),
        (
            "See https://x.org/a\u{2014}b now.\n",
            "\u{2014}",
            Refusal::Url,
        ),
        (
            "See <https://x.org/a\u{2014}b> now.\n",
            "\u{2014}",
            Refusal::Url,
        ),
        ("A `b \u{2014} c` span.\n", "\u{2014}", Refusal::Markup),
        ("```\na \u{2014} b\n```\n", "\u{2014}", Refusal::Markup),
        ("An &mdash; entity.\n", "&mdash;", Refusal::Markup),
        (
            "[a](https://x.org/b\u{2014}c)\n",
            "\u{2014}",
            Refusal::Markup,
        ),
    ] {
        assert_eq!(refused(text, from, "-"), [Some(want)], "{text:?}");
    }
}

#[test]
fn an_edit_that_leaves_part_of_a_grapheme_is_refused() {
    let text = "Go \u{27A1}\u{FE0F} there.\n";
    assert_eq!(refused(text, "\u{27A1}", "->"), [Some(Refusal::Grapheme)]);
    assert_eq!(
        replace(text, "\u{27A1}\u{FE0F}", "->"),
        ("Go -> there.\n".to_string(), vec![None])
    );

    // Two edits that together cover the whole cluster stand together.
    let at = text.find('\u{27A1}').expect("the arrow");
    let selector = at + '\u{27A1}'.len_utf8();
    let edits = [
        Edit {
            range: at..selector,
            replacement: "->".to_string(),
        },
        Edit {
            range: selector..selector + '\u{FE0F}'.len_utf8(),
            replacement: String::new(),
        },
    ];
    let applied = Document::markdown(text).apply(&edits).expect("edits apart");
    assert_eq!(applied.text, "Go -> there.\n");
    assert_eq!(applied.refused, [None, None]);
}

#[test]
fn a_run_of_one_character_is_made_whole_or_refused_whole() {
    // Each of these is refused as a whole: the first would underline the line above, the second
    // is a run of `=`, and the third would indent the line into a code block.
    for (text, from, to, run) in [
        ("A line\n\u{2014}\u{2014}\u{2014}\n", "\u{2014}", "-", 3),
        (
            "A line\n\u{2550}\u{2550}\u{2550}\u{2550}\u{2550}\n",
            "\u{2550}",
            "=",
            5,
        ),
        ("\u{00A0}\u{00A0}\u{00A0}\u{00A0}text\n", "\u{00A0}", " ", 4),
    ] {
        let (made, refused) = replace(text, from, to);
        assert_eq!(made, text, "{text:?}");
        assert_eq!(refused, vec![Some(Refusal::Structure); run], "{text:?}");
    }

    // A run beside a refused one on the same line is made, and the other runs of the line are not
    // held back by it.
    let text = "\u{00A0}\u{00A0}\u{00A0}\u{00A0}a \u{2014}\u{2014}\u{2014} b\n";
    let (made, refused) = replace(text, "\u{2014}", "-");
    assert_eq!(made, text.replace("\u{2014}\u{2014}\u{2014}", "---"));
    assert!(refused.iter().all(Option::is_none), "{refused:?}");

    // Runs apart stay independent.
    let text = "A line\n\u{2014}\u{2014}\u{2014}\n\nB \u{2014}\u{2014}\u{2014} c\n";
    let (made, refused) = replace(text, "\u{2014}", "-");
    assert_eq!(made, "A line\n\u{2014}\u{2014}\u{2014}\n\nB --- c\n");
    assert_eq!(refused[..3], [Some(Refusal::Structure); 3]);
    assert_eq!(refused[3..], [None; 3]);
}

/// A run is of one character: a fixable edit beside a refused run of another character is not
/// dragged down with it.
#[test]
fn edits_of_different_characters_side_by_side_are_not_a_run() {
    let text = "\u{00A0}\u{00A0}\u{00A0}\u{00A0}\u{2014} text\n";
    let edits: Vec<Edit> = text
        .char_indices()
        .map(|(at, ch)| Edit {
            range: at..at + ch.len_utf8(),
            replacement: match ch {
                '\u{00A0}' => " ",
                '\u{2014}' => "-",
                _ => unreachable!(),
            }
            .to_string(),
        })
        .take(5)
        .collect();
    let applied = Document::markdown(text).apply(&edits).expect("edits apart");
    assert_eq!(applied.text, "\u{00A0}\u{00A0}\u{00A0}\u{00A0}- text\n");
    assert_eq!(
        applied.refused,
        [vec![Some(Refusal::Structure); 4], vec![None],].concat()
    );
}

#[test]
fn a_replacement_with_a_control_character_is_refused() {
    for to in ["\n", "\t", "a\u{7}"] {
        assert_eq!(
            refused("A \u{2014} b.\n", "\u{2014}", to),
            [Some(Refusal::Control)],
            "{to:?}"
        );
    }
}

#[test]
fn an_edit_that_changes_how_the_file_reads_is_refused() {
    for (text, from, to) in [
        // A wrapped line comes to start a list.
        (
            "A line that ends\n\u{2014} and starts with a dash.\n",
            "\u{2014}",
            "-",
        ),
        ("> \u{2014} @someone\n", "\u{2014}", "-"),
        // A tab comes to start the line, which makes a code block.
        ("\u{200B}\tindented\n", "\u{200B}", ""),
        // Two spaces come to end the line, which makes a hard break.
        ("Hard break\u{00A0} \nnext line.\n", "\u{00A0}", " "),
        // A backslash comes to escape the replacement, which then reads without it.
        ("Escaped \\\u{2014} dash.\n", "\u{2014}", "-"),
        // A line of dashes comes to underline the one above as a heading.
        (
            "A line\n\u{2014}\u{2014}\u{2014}\n",
            "\u{2014}\u{2014}\u{2014}",
            "---",
        ),
    ] {
        assert_eq!(
            refused(text, from, to),
            [Some(Refusal::Structure)],
            "{text:?}"
        );
    }

    // A link's text no longer matches its definition, which the edit cannot reach.
    assert_eq!(
        refused(
            "See [a\u{2026}b] here.\n\n[a\u{2026}b]: https://x.org\n",
            "\u{2026}",
            "..."
        ),
        [Some(Refusal::Structure), Some(Refusal::Markup)]
    );
}

#[test]
fn edits_are_tried_one_at_a_time_when_together_they_fail() {
    let text = "A \u{2014} b.\n\u{2014} c.\n\nD \u{2014} e.\n";
    assert_eq!(
        replace(text, "\u{2014}", "-"),
        (
            "A - b.\n\u{2014} c.\n\nD - e.\n".to_string(),
            vec![None, Some(Refusal::Structure), None]
        )
    );
}

#[test]
fn an_edit_a_caller_should_not_make_is_an_error() {
    let text = "A \u{2014} b.\n";
    let document = Document::markdown(text);
    let edit = |range: std::ops::Range<usize>| Edit {
        range,
        replacement: "-".to_string(),
    };
    for (edits, problem) in [
        (vec![edit(2..2)], "covers nothing"),
        (vec![edit(2..3)], "does not start and end on characters"),
        (vec![edit(2..100)], "does not start and end on characters"),
        (vec![edit(2..5), edit(1..5)], "overlaps the one before it"),
    ] {
        let error = document.apply(&edits).expect_err("an error");
        assert!(error.contains(problem), "{error}");
    }
}

#[test]
fn fix_writes_each_replacement_and_nothing_else() {
    let repo = repo_with(
        "\u{FEFF}# Notes\r\n\r\nThe plan \u{2014} in short \u{2014} is \u{201C}simple\u{201D}.\
         \u{00A0}Done\u{2026}\r\n",
    );
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        String::from_utf8(read(&repo, "README.md")).expect("UTF-8"),
        "\u{FEFF}# Notes\r\n\r\nThe plan - in short - is \"simple\". Done...\r\n"
    );
    assert_eq!(stdout(&output), "");
}

#[test]
fn fix_keeps_a_byte_order_mark_and_the_frontmatter_after_it() {
    for end in ["\n", "\r"] {
        let from = "\u{FEFF}---\ntitle: A \u{2014} b\n---\n\nC \u{2014} d.\n".replace('\n', end);
        let repo = repo_with(&from);
        let output = repo.run(&["fix"]);
        // Frontmatter is not prose, so its dash is left in place and reported.
        assert_eq!(code(&output), 1, "{}", stderr(&output));
        assert_eq!(
            String::from_utf8(read(&repo, "README.md")).expect("UTF-8"),
            from.replace("C \u{2014}", "C -")
        );
    }
}

#[test]
fn fix_edits_the_comments_of_a_fence_in_a_quote_and_in_a_list_item_and_leaves_the_code() {
    let from = "> ```rust\r\n> // A \u{201C}one\u{201D}.\r\n> //\r\n> let s = \"\u{201C}\";\r\n> ```\r\n\
                \n- Item\r\n\r\n  ```c\r\n  /* A \u{2014} b */\r\n  ```\r\n";
    let to = "> ```rust\r\n> // A \"one\".\r\n> //\r\n> let s = \"\u{201C}\";\r\n> ```\r\n\
              \n- Item\r\n\r\n  ```c\r\n  /* A - b */\r\n  ```\r\n";
    let repo = repo_with(from);
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        String::from_utf8(read(&repo, "README.md")).expect("UTF-8"),
        to
    );
}

#[test]
fn fix_keeps_the_lone_crs_of_a_file_and_fixes_past_its_fences() {
    let from = "A \u{2014} b.\r```\rcode\r```\r> ```rust\r> // C \u{2014} d.\r> //\r>\r> fn a() {}\r\
                > ```\rE \u{2014} f.\r";
    let repo = repo_with(from);
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        String::from_utf8(read(&repo, "README.md")).expect("UTF-8"),
        from.replace('\u{2014}', "-")
    );
}

#[test]
fn fix_keeps_the_lone_crs_of_a_rust_cpp_and_toml_file_and_fixes_their_comments() {
    for (path, from) in [
        (
            "src/lib.rs",
            "// A \u{2014} b.\rlet s = \"C \u{2014} d\";\r/// E \u{2014} f.\rfn b() {}\r",
        ),
        (
            "src/a.cpp",
            "// A \u{2014} b.\rchar *s = \"C \u{2014} d\";\r/*\r * E \u{2014} f.\r */\rint b;\r",
        ),
        (
            "a.toml",
            "# A \u{2014} b.\rs = \"C \u{2014} d\"\r# E \u{2014} f.\rn = 1\r",
        ),
    ] {
        let repo = Repo::new();
        repo.write(
            "deslag.toml",
            "schema_version = 2\n\n[rust.lints.banned_chars]\n\n[rust.lints.banned_chars.groups]\n\
             dashes = true\n\n[cpp.lints.banned_chars]\n\n[cpp.lints.banned_chars.groups]\n\
             dashes = true\n\n[toml.lints.banned_chars]\n\n[toml.lints.banned_chars.groups]\n\
             dashes = true\n",
        );
        repo.write(path, from);
        let output = repo.run(&["fix"]);
        assert_eq!(code(&output), 0, "{path}: {}", stderr(&output));
        assert_eq!(
            String::from_utf8(read(&repo, path)).expect("UTF-8"),
            // The dash in the string is code, and the dashes in the comments are fixed.
            from.replace("A \u{2014}", "A -")
                .replace("E \u{2014}", "E -"),
            "{path}"
        );
    }
}

#[test]
fn fix_says_a_deletion_takes_out_only_the_character() {
    let repo = repo_with("# Notes\n\nA zero\u{200B} width space.\n");
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 0);
    assert_eq!(
        read(&repo, "README.md"),
        b"# Notes\n\nA zero width space.\n"
    );
    assert_eq!(
        stderr(&output),
        "deslag fixed README.md:\n  line 3: U+200B zero width space; delete it\nA deletion took \
         out the character and nothing else, so check the spaces around it.\n\n"
    );
}

#[test]
fn fix_leaves_what_it_cannot_prove_and_exits_as_check_does() {
    let text = "# Notes\n\nA line that ends\n\u{2014} and starts with a dash.\n";
    let repo = repo_with(text);
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 1);
    assert_eq!(read(&repo, "README.md"), text.as_bytes());
    assert!(
        stderr(&output).starts_with(
            "deslag cannot fix these in README.md:\n  line 4: U+2014 em dash \"\u{2014}\"; write \
             `-`\n    the edit changes how the file reads"
        ),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("ERROR: deslag detected banned characters!"));
}

#[test]
fn fix_leaves_a_file_that_is_not_utf8() {
    let bytes = b"# Notes\n\nA \xe2\x80\x94 b \xff.\n";
    let repo = Repo::new();
    repo.write("deslag.toml", CONFIG);
    repo.write_bytes("README.md", bytes);
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 1);
    assert_eq!(read(&repo, "README.md"), bytes);
    assert!(
        stderr(&output).starts_with(
            "deslag did not fix README.md: it is not valid UTF-8, so an edit could not be written \
             back without changing bytes deslag does not understand.\n\n"
        ),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_dry_run_writes_nothing_and_prints_check_as_it_stands() {
    let text = "# Notes\n\nA \u{2014} b.\n";
    let repo = repo_with(text);
    let output = repo.run(&["fix", "--dry-run"]);
    assert_eq!(code(&output), 1);
    assert_eq!(read(&repo, "README.md"), text.as_bytes());
    let printed = stderr(&output);
    assert!(
        printed.starts_with("deslag would fix README.md:\n  line 3: U+2014 em dash"),
        "{printed}"
    );
    assert!(printed.ends_with(&stderr(&repo.check())), "{printed}");
}

#[test]
fn format_json_prints_what_check_prints_after() {
    let repo = repo_with("# Notes\n\nA \u{2014} b.\n\nhttps://x.org/a\u{2014}b\n");
    let fixed = repo.run(&["fix", "--format", "json"]);
    assert_eq!(code(&fixed), 1);
    let checked = repo.run(&["check", "--format", "json"]);
    assert_eq!(stdout(&fixed), stdout(&checked));
    assert!(stdout(&fixed).contains("\"line\": 5"), "{}", stdout(&fixed));
}

#[cfg(unix)]
#[test]
fn a_file_with_nothing_to_fix_is_not_written() {
    use std::os::unix::fs::MetadataExt;

    let repo = repo_with("# Notes\n\nA \u{2014} b.\n");
    let inode = || {
        fs::metadata(repo.root().join("README.md"))
            .expect("metadata")
            .ino()
    };
    let before = inode();
    assert_eq!(code(&repo.run(&["fix"])), 0);
    let fixed = inode();
    assert_ne!(before, fixed, "a fixed file takes the place of the old one");
    let again = repo.run(&["fix"]);
    assert_eq!((code(&again), stderr(&again)), (0, NOTHING.to_string()));
    assert_eq!(inode(), fixed);
}

#[cfg(unix)]
#[test]
fn fix_keeps_permissions_and_leaves_no_temp_file() {
    use std::os::unix::fs::PermissionsExt;

    let repo = repo_with("# Notes\n\nA \u{2014} b.\n");
    let path = repo.root().join("README.md");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("permissions");
    assert_eq!(code(&repo.run(&["fix"])), 0);
    let mode = fs::metadata(&path).expect("metadata").permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    let mut names: Vec<String> = fs::read_dir(repo.root())
        .expect("a readable root")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names, ["README.md", "deslag.toml"]);
}

#[test]
fn a_ban_value_is_written_unless_it_holds_a_letter_or_digit() {
    let repo = Repo::new();
    repo.write(
        "deslag.toml",
        "schema_version = 2\n\n[md.lints.banned_chars]\ngroups = { dashes = true, arrows = true, ellipsis = true, bullets = true, math = true, checks = true, section = true, box_drawing = true, spaces = true, invisible = true, quotes = true }\nban = { \"\\u2014\" = \", \", \"\\u00ae\" \
         = \"(R)\" }\n",
    );
    repo.write("README.md", "# Notes\n\nA \u{2014} b\u{00AE}.\n");
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 1);
    assert_eq!(
        String::from_utf8(read(&repo, "README.md")).expect("UTF-8"),
        "# Notes\n\nA ,  b\u{00AE}.\n"
    );
    assert!(
        stderr(&output).contains(
            "U+00AE \"\u{00AE}\"; write `(R)`\n    the replacement holds letters or digits"
        ),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_ban_value_the_file_bans_stops_fix_before_it_writes() {
    let repo = Repo::new();
    repo.write(
        "deslag.toml",
        "schema_version = 2\n\n[md.lints.banned_chars]\ngroups = { dashes = true, arrows = true, ellipsis = true, bullets = true, math = true, checks = true, section = true, box_drawing = true, spaces = true, invisible = true, quotes = true }\nban = { \"\\u2014\" = \"\\u2013\" }\n",
    );
    let text = "# Notes\n\nA \u{2014} b \u{201C}c\u{201D}.\n";
    repo.write("README.md", text);
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 2);
    assert!(
        stderr(&output).contains("which holds U+2013, a character it bans"),
        "{}",
        stderr(&output)
    );
    assert_eq!(read(&repo, "README.md"), text.as_bytes());
}

#[test]
fn fix_fixes_only_the_files_it_is_given() {
    let text = "# Notes\n\nA \u{2014} b.\n";
    let repo = repo_with(text);
    repo.write("docs/guide.md", text);
    let output = repo.run(&["fix", "docs/../docs/guide.md"]);
    assert_eq!(code(&output), 1);
    assert_eq!(read(&repo, "docs/guide.md"), b"# Notes\n\nA - b.\n");
    assert_eq!(read(&repo, "README.md"), text.as_bytes());
    assert!(
        stderr(&output).starts_with("deslag fixed docs/guide.md:\n"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_path_check_does_not_read_is_an_error_and_nothing_is_written() {
    let text = "# Notes\n\nA \u{2014} b.\n";
    let repo = repo_with(text);
    repo.write(".gitignore", "ignored.md\n");
    repo.write("ignored.md", text);
    repo.write("notes.txt", text);
    repo.write("docs/note.md", "# Note\n");
    let elsewhere = Repo::new();
    let outside = elsewhere.write("outside.md", text);
    let outside = outside.to_str().expect("a UTF-8 path");
    for (path, problem) in [
        ("missing.md", "it does not exist"),
        ("docs", "it is not a file"),
        (outside, "it is outside the repo"),
        (
            "ignored.md",
            "it is ignored, so deslag check never reads it",
        ),
        ("notes.txt", "no section selects it"),
    ] {
        let output = repo.run(&["fix", "README.md", path]);
        assert_eq!(
            (code(&output), stderr(&output)),
            (2, format!("deslag: cannot fix {path}: {problem}\n")),
        );
        assert_eq!(read(&repo, "README.md"), text.as_bytes());
    }
    assert_eq!(read(&elsewhere, "outside.md"), text.as_bytes());
}

/// A file a section excludes is refused like one no section selects, and the error names the
/// section and the pattern.
#[test]
fn a_path_a_section_excludes_is_refused_with_the_pattern() {
    let text = "# Notes\n\nA \u{2014} b.\n";
    let repo = Repo::new();
    repo.write(
        "deslag.toml",
        "schema_version = 2\n\n[md]\nexclude = [\"/docs/adr/**\"]\n\n[md.lints.banned_chars]\ngroups = { dashes = true, arrows = true, ellipsis = true, bullets = true, math = true, checks = true, section = true, box_drawing = true, spaces = true, invisible = true, quotes = true }\n",
    );
    repo.write("README.md", text);
    repo.write("docs/adr/0001.md", text);
    let output = repo.run(&["fix", "docs/adr/0001.md"]);
    assert_eq!(
        (code(&output), stderr(&output)),
        (
            2,
            "deslag: cannot fix docs/adr/0001.md: no section selects it; [md] excludes it by \
             \"/docs/adr/**\"\n"
                .to_string()
        )
    );
    assert_eq!(read(&repo, "docs/adr/0001.md"), text.as_bytes());
}

#[test]
fn a_run_that_reports_on_no_file_says_so_before_the_check() {
    let repo = repo_with("# Notes\n\nPlain words.\n");
    let output = repo.run(&["fix"]);
    assert_eq!((code(&output), stderr(&output)), (0, NOTHING.to_string()));
    assert_eq!(stdout(&output), "");

    // A dry run says what it would have done, and the exit code and the JSON stay those of check.
    let dry = repo.run(&["fix", "--dry-run"]);
    assert_eq!(
        (code(&dry), stderr(&dry)),
        (0, NOTHING.replace("fixed", "would fix"))
    );
    let json = repo.run(&["fix", "--format", "json"]);
    assert_eq!(
        stdout(&json),
        stdout(&repo.run(&["check", "--format", "json"]))
    );

    // The line comes before the check's report, which a failing lint still prints.
    repo.write(
        "deslag.toml",
        &format!("{CONFIG}\n[md.lints.density]\nmax_paragraph_chars = 5\n"),
    );
    let output = repo.run(&["fix"]);
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).starts_with(NOTHING), "{}", stderr(&output));
    assert!(stderr(&output).contains("ERROR: deslag detected"));
}

#[test]
fn a_file_with_only_places_left_is_not_a_run_that_reported_on_no_file() {
    let repo = repo_with("# Notes\n\nA line that ends\n\u{2014} and starts with a dash.\n");
    let output = repo.run(&["fix"]);
    assert!(
        !stderr(&output).contains("fixed nothing"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn fix_still_edits_a_file_beside_one_with_an_unreadable_budget() {
    let repo = Repo::new();
    repo.write("deslag.toml", CONFIG);
    repo.write("a.md", "---\nmax_size_bytes: lots\n---\n# A\n");
    repo.write("b.md", "# B\n\nOne \u{2014} two.\n");

    let output = repo.run(&["fix"]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    assert_eq!(read(&repo, "b.md"), b"# B\n\nOne - two.\n");
    assert!(
        stderr(&output).contains("a.md, line 2"),
        "stderr: {}",
        stderr(&output)
    );
}

/// A comment in a `run: |` block is edited where the file holds it, and nothing around it is: not
/// the YAML, the indent, the line breaks or the quotes in the script.
#[test]
fn fix_edits_the_comments_of_a_run_block_and_no_other_byte() {
    let script = "jobs:\n  a:\n    steps:\n      - name: \"\u{201C}b\u{201D}\"\n        run: |\n          \
                  # The \u{201C}first\u{201D} line\n          # and the job\u{2019}s second.\n          \
                  echo \"\u{201C}c\u{201D}\"\n      - shell: pwsh\n        run: |\n          \
                  # \u{201C}d\u{201D}\n";
    let fixed = script
        .replace("\u{201C}first\u{201D}", "\"first\"")
        .replace("job\u{2019}s", "job's");
    for ending in ["\n", "\r\n"] {
        let repo = Repo::new();
        repo.write(
            "deslag.toml",
            "schema_version = 2\n\n[yaml]\nrun_blocks = true\n\n[yaml.lints.banned_chars.groups]\nquotes = true\n",
        );
        repo.write("ci.yml", &script.replace('\n', ending));
        let output = repo.run(&["fix"]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert_eq!(
            String::from_utf8(read(&repo, "ci.yml")).expect("UTF-8"),
            fixed.replace('\n', ending)
        );
    }
}
