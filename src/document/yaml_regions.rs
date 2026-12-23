//! Reads the comments of a YAML file as regions of prose.
//!
//! The scanner in `yaml` finds the `#` comments. It never fails, so a file that is not valid YAML
//! is still read for its comments. A `#` inside a quoted scalar, a block scalar such as a `run: |`
//! script, or a word such as `a#b` is part of the value and no comment; a `#` after a space or at
//! the start of a line is one, and so is one in the header of a block scalar or after a flow
//! collection. A less indented line after a block scalar ends it, so a comment there is read.
//!
//! The comments are grouped as `region_build::hash_comment_regions` groups them, as `toml_regions`
//! documents: a run of whole-line comments at one column is one region, a comment after a value is
//! a region of its own, and the `#` and the least indent are stripped. A region is read as plain
//! text.
//!
//! When `run_blocks` is set, the scripts that `yaml` finds in `run: |` blocks are read too, each by
//! a scan of its own, where they are in the file. Their comments are grouped the same way, with the
//! skip list of the shell.
//!
//! A lone CR ends a line, as an LF does: `read` scans a copy with each one made an LF, and the
//! document stays on the bytes of the file.

use super::region::{Region, Surface};
use super::region_build::hash_comment_regions;
use super::skip::List;
use super::{Document, Language, Stack, shell, yaml};

/// Reads `source` into the first layer: one region block for each comment, or run of comments, if
/// `surfaces` has the comment surface. `run_blocks` is whether to read the scripts too.
pub(super) fn read<'a>(
    stack: &Stack,
    surfaces: &[Surface],
    run_blocks: bool,
    source: &'a str,
) -> Document<'a> {
    let skip = |surface| List::new(Language::Yaml, stack.markup(surface));
    let copy = super::lone_returns_as_newlines(source);
    let scanned = copy.as_deref().unwrap_or(source);
    let regions = regions(scanned, surfaces, run_blocks, skip);
    Document::of_regions(stack, source, regions)
}

/// The regions of `source` of the surfaces asked for, in the order of the file, with those of its
/// scripts if `run_blocks`. `skip` gives the list that says what is not prose in the YAML comments
/// of a surface.
pub(super) fn regions(
    source: &str,
    surfaces: &[Surface],
    run_blocks: bool,
    skip: impl Fn(Surface) -> List,
) -> Vec<Region> {
    if !surfaces.contains(&Surface::Comment) {
        return Vec::new();
    }
    let skip = skip(Surface::Comment);
    let found = yaml::scan(source);
    let mut regions = hash_comment_regions(source, &found.comments, skip);
    if run_blocks {
        let skip = List::new(Language::Shell, skip.markup);
        for script in found.scripts {
            let comments = shell::comments_in(source, script.lines, script.indent);
            regions.extend(hash_comment_regions(source, &comments, skip));
        }
        regions.sort_by_key(|region| region.outer.start);
    }
    regions
}

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::path::{Path, PathBuf};

    use granit_parser::{Scanner, StrInput, TokenType};

    use super::*;
    use crate::document::Reader;
    use crate::document::map::SegmentKind;

    const COMMENT: [Surface; 1] = [Surface::Comment];

    fn stack(run_blocks: bool) -> Stack {
        Stack::new(Reader::Yaml {
            surfaces: COMMENT.to_vec(),
            run_blocks,
        })
    }

    /// The regions of `source`, read as a YAML file is.
    fn regions(source: &str, run_blocks: bool) -> Vec<Region> {
        let stack = stack(run_blocks);
        super::regions(source, &COMMENT, run_blocks, |surface| {
            List::new(Language::Yaml, stack.markup(surface))
        })
    }

    /// Checks a region of `source`: `encode` writes it as the file holds it, its map tiles its
    /// text, each verbatim stretch is the file's bytes, and it starts at a `#`.
    fn check(source: &str, region: &Region) {
        assert_eq!(
            region.carrier.encode(source, &region.inner),
            source[region.outer.clone()],
            "{source:?}"
        );
        assert_eq!(region.map.len(), region.inner.len(), "{source:?}");
        for segment in region.map.segments() {
            if segment.kind == SegmentKind::Verbatim {
                assert_eq!(
                    source[segment.outer.clone()],
                    region.inner[segment.inner.clone()],
                    "{source:?}"
                );
            }
        }
        assert_eq!(&source[region.outer.start..][..1], "#", "{source:?}");
    }

    /// The text of every region of `source`, read without its scripts.
    fn texts(source: &str) -> Vec<String> {
        checked(source, false)
    }

    /// The text of every region of `source`, read with its scripts.
    fn script_texts(source: &str) -> Vec<String> {
        checked(source, true)
    }

    /// The text of every region of `source`, after checking each one.
    fn checked(source: &str, run_blocks: bool) -> Vec<String> {
        let found = regions(source, run_blocks);
        for region in &found {
            check(source, region);
            assert_eq!(region.surface, Surface::Comment, "{source:?}");
        }
        assert!(
            found
                .windows(2)
                .all(|pair| pair[0].outer.end <= pair[1].outer.start),
            "{source:?}"
        );
        found.into_iter().map(|region| region.inner).collect()
    }

    #[test]
    fn lines_at_one_column_on_consecutive_lines_are_one_region() {
        assert_eq!(texts("# a\n# b\n"), ["a\nb"]);
        assert_eq!(texts("# a\n# b"), ["a\nb"]);
        assert_eq!(texts("  # a\n  # b\n"), ["a\nb"]);
        assert_eq!(texts("#a\n# b\n"), ["a\n b"]);
    }

    #[test]
    fn a_blank_line_a_key_or_another_column_parts_regions() {
        assert_eq!(texts("# a\n\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\n  \n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\nk: 1\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\n- x\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\n  # b\n"), ["a", "b"]);
        assert_eq!(texts("  # a\n# b\n"), ["a", "b"]);
    }

    #[test]
    fn a_comment_after_a_value_is_a_region_of_its_own() {
        assert_eq!(texts("k: 1 # a\n# b\n# c\n"), ["a", "b\nc"]);
        assert_eq!(texts("# a\nk: 1 # b\n# c\n"), ["a", "b", "c"]);
        assert_eq!(texts("- x # a\n- y # b\n"), ["a", "b"]);
        assert_eq!(texts("k: # a\n  j: 1\n"), ["a"]);
    }

    #[test]
    fn a_hash_in_a_scalar_is_no_comment() {
        let one_line = [
            "a: \"x # y\"\n",
            "a: 'x # y'\n",
            "a: 'it''s # y'\n",
            "a: \"x \\\" # y\"\n",
            "url: a#b\n",
            "a: b#c\n",
            "\"k # e\": 1\n",
            "- &anchor#x v\n",
        ];
        for source in one_line {
            assert_eq!(texts(source), Vec::<String>::new(), "{source:?}");
            assert_eq!(texts(&format!("{source}# yes\n")), ["yes"], "{source:?}");
        }
        assert_eq!(texts("a: \"x\n# not\n\"\n# yes\n"), ["yes"]);
        assert_eq!(texts("a: 'x\n# not\n'\n# yes\n"), ["yes"]);
        assert_eq!(texts("a: \"x \\\n# not\"\n# yes\n"), ["yes"]);
        assert_eq!(texts("a: \"x\" # yes\n"), ["yes"]);
    }

    #[test]
    fn a_block_scalar_is_text_and_a_comment_after_it_is_read() {
        let script = "run: |\n  # shell\n  echo a # b\n\n  # more\n# after\nk: v\n";
        assert_eq!(texts(script), ["after"]);
        assert_eq!(texts("run: >-\n  # shell\nk: v # yes\n"), ["yes"]);
        assert_eq!(
            texts("run: |2\n    # deeper\n  # shell\n# after\n"),
            ["after"]
        );
        assert_eq!(texts("run: | # note\n  # shell\n"), ["note"]);
        assert_eq!(texts("- run: |\n    # shell\n  # after\n"), ["after"]);
        assert_eq!(texts("- |\n  # shell\n# after\n"), ["after"]);
        assert_eq!(texts("- &x |\n  # shell\n# after\n"), ["after"]);
        assert_eq!(texts("- &x k: |\n    # shell\n# after\n"), ["after"]);
        assert_eq!(texts("k: |+\n  # shell\n\n\n# after\n"), ["after"]);
        // An empty scalar is no block: the next key is YAML.
        assert_eq!(texts("k: |\nj: v # yes\n"), ["yes"]);
        // A `|` that is no header is a plain scalar.
        assert_eq!(texts("k: |x # yes\n"), ["yes"]);
    }

    #[test]
    fn a_comment_in_a_flow_collection_is_read() {
        assert_eq!(texts("k: [a, # one\n  b]\n"), ["one"]);
        assert_eq!(texts("k: {a: 1} # two\n"), ["two"]);
        assert_eq!(texts("k: [a#b]\n"), Vec::<String>::new());
        assert_eq!(texts("k: [a, 'b # c', \"d # e\"] # yes\n"), ["yes"]);
        // A value may follow the `:` of a quoted key with no space, as in JSON.
        assert_eq!(texts("k: {\"a\":\"b # c\"} # yes\n"), ["yes"]);
    }

    #[test]
    fn document_markers_and_directives() {
        assert_eq!(
            texts("%YAML 1.2 # a\n--- # b\nk: v\n... # c\n"),
            ["a", "b", "c"]
        );
        assert_eq!(texts("---\nk: 1\n---\n# a\n"), ["a"]);
        // A marker ends what is open, so a broken quote does not swallow the rest of the file.
        assert_eq!(texts("k: \"open\n---\n# yes\n"), ["yes"]);
        assert_eq!(texts("k: [open\n...\n# yes\n"), ["yes"]);
        assert_eq!(texts("k: |\n  text\n--- # yes\n"), ["yes"]);
    }

    #[test]
    fn a_plain_continuation_line_opens_no_scalar() {
        assert_eq!(texts("k: text\n  'more\n# yes\n"), ["yes"]);
        assert_eq!(texts("k: text\n  \"more\n# yes\n"), ["yes"]);
        assert_eq!(texts("k: text\n  |\n# yes\n"), ["yes"]);
        assert_eq!(texts("- - text\n   'more\n# yes\n"), ["yes"]);
        // A comment line is a comment, and the next key is YAML.
        assert_eq!(texts("k: text\n  # yes\nj: 'a # b'\n"), ["yes"]);
        assert_eq!(texts("- a: 1\n  'b # x': 2\n# yes\n"), ["yes"]);
    }

    #[test]
    fn a_line_break_of_either_kind_is_a_gap_and_a_byte_order_mark_is_not_text() {
        assert_eq!(texts("# a\r\n# b\r\n"), ["a\nb"]);
        assert_eq!(texts("# a\r\n\r\n# b\r\n"), ["a", "b"]);
        assert_eq!(texts("k: 1 # a\r\n# b\r\n"), ["a", "b"]);
        assert_eq!(texts("\u{feff}# a\n# b\n"), ["a\nb"]);
        assert_eq!(texts("\u{feff}k: 1\n# a\n# b\n"), ["a\nb"]);
    }

    #[test]
    fn a_second_hash_is_text_and_a_banner_is_cut() {
        assert_eq!(texts("## a\n## b\n"), ["# a\n# b"]);
        assert_eq!(texts("# ====\n# a\n"), ["\na"]);
        assert_eq!(texts("# ── Tests ──\n"), ["── Tests ──"]);
    }

    #[test]
    fn licence_text_and_generated_markers_are_cut_and_a_label_is_not() {
        assert_eq!(
            texts("# Copyright (c) 2020 A\n#\n# Real text.\n"),
            ["\n\nReal text."]
        );
        assert_eq!(
            texts("# @generated by a tool\n# See docs.\n"),
            ["\nSee docs."]
        );
        assert_eq!(texts("# TODO: a\n"), ["TODO: a"]);
    }

    #[test]
    fn a_file_that_is_not_yaml_is_still_read_for_its_comments() {
        // A tab in the indentation, an open `[` and then an open quote that holds the rest.
        assert_eq!(
            texts("# a\n\tk: v # b\n  - [x\n# c\n\"open\n# d\n"),
            ["a", "b", "c"]
        );
        assert_eq!(texts("# a\nk: [x # b\n# c\n"), ["a", "b", "c"]);
        assert_eq!(texts("# a\nk: v: w # b\n{{ x }} # c\n"), ["a", "b", "c"]);
    }

    #[test]
    fn the_comment_surface_decides_whether_a_comment_is_read() {
        let source = "# a\nrun: |\n  # b\n";
        let skip = |surface| List::new(Language::Yaml, stack(true).markup(surface));
        assert!(super::regions(source, &[], true, skip).is_empty());
        assert_eq!(stack(true).document(source).regions.len(), 2);
        assert_eq!(stack(false).document(source).regions.len(), 1);
    }

    /// The text of every region of `source`, read as a file is: through the reader, which scans a
    /// lone CR as an LF.
    fn read_texts(source: &str) -> Vec<String> {
        stack(true)
            .read(source)
            .regions
            .into_iter()
            .map(|region| region.inner)
            .collect()
    }

    #[test]
    fn a_lone_cr_ends_a_line_of_a_run() {
        let lf = "# file's\n# own words.\n";
        for source in [lf.replace('\n', "\r"), lf.replace('\n', "\r\n")] {
            assert_eq!(read_texts(&source), read_texts(lf), "{source:?}");
            assert_eq!(read_texts(&source), ["file's\nown words."]);
        }
        assert_eq!(read_texts("# a\r\r# b\r"), ["a", "b"]);
        assert_eq!(read_texts("# a\n# b\r# c\r\n# d\n"), ["a\nb\nc\nd"]);
    }

    #[test]
    fn a_literal_block_under_the_key_run_is_read_as_a_script() {
        for header in ["|", "|-", "|+", "|2", "|2-", "| # note", "&a |", "!!str |"] {
            let source = format!("run: {header}\n  # a\n  b # c\nk: v\n");
            let found = script_texts(&source);
            let found: Vec<&String> = found.iter().filter(|text| *text != "note").collect();
            assert_eq!(found, ["a", "c"], "{source:?}");
        }
        assert_eq!(script_texts("run : |\n  # a\n"), ["a"]);
        assert_eq!(script_texts("- run: |\n    # a\n  # yaml\n"), ["a", "yaml"]);
        assert_eq!(
            script_texts("- name: x\n  run: |\n    # a\n    # b\n- run: |\n    # c\n"),
            ["a\nb", "c"]
        );
        // The indent in the header leaves the rest of the spaces to the script.
        assert_eq!(script_texts("run: |2\n    # a\n  # b\n"), ["a", "b"]);
        assert_eq!(script_texts("run: |\n\n  \n  # a\n\n  # b\n\n"), ["a", "b"]);
        assert_eq!(script_texts("run: |\n  b # a"), ["a"]);
        for source in ["run: |\n", "run: |", "steps:\n- run: |", "run: |\n\n"] {
            assert_eq!(script_texts(source), Vec::<String>::new(), "{source:?}");
        }
        assert_eq!(script_texts("run: |\n  #!/bin/bash\n  # a\n"), ["a"]);
        assert_eq!(
            script_texts("run: |\n  # shellcheck disable=SC2086\n  # a\n"),
            ["\na"]
        );
    }

    #[test]
    fn any_other_value_is_not_read_as_a_script() {
        for source in [
            "run: >\n  # a\n",
            "run: >-\n  # a\n",
            "run: \"\n  b # a\"\n",
            "run: 'b # a'\n",
            "runs: |\n  # a\n",
            "script: |\n  # a\n",
            "\"run\": |\n  # a\n",
            "run:\n  script: |\n    # a\n",
            "- |\n  # a\n",
            "k: |\n  run: |\n    # a\n",
        ] {
            assert_eq!(
                script_texts(&format!("{source}k: v # yes\n")),
                ["yes"],
                "{source:?}"
            );
        }
        // YAML itself ends a plain value at the `#`.
        assert_eq!(script_texts("run: make # a\n"), ["a"]);
    }

    #[test]
    fn a_script_has_the_line_breaks_and_the_start_of_any_file() {
        let lf = "run: |\n  # a\n  # b\n  cat <<E\n  # not\n  E\n  c # d\nk: v # e\n";
        for source in [
            lf.to_string(),
            lf.replace('\n', "\r\n"),
            lf.replace('\n', "\r"),
            format!("\u{feff}{lf}"),
        ] {
            assert_eq!(read_texts(&source), ["a\nb", "d", "e"], "{source:?}");
        }
    }

    /// A step's `shell` may be on either side of its `run`, and is not the next step's.
    #[test]
    fn a_step_whose_shell_is_no_shell_is_not_read() {
        let step = |shell: &str| {
            let before = format!("- shell: {shell}\n  run: |\n    # a\n- run: |\n    # b\n");
            let after = format!("- run: |\n    # a\n  shell: {shell}\n- run: |\n    # b\n");
            let found = script_texts(&before);
            assert_eq!(script_texts(&after), found, "{shell}");
            found
        };
        for shell in [
            "pwsh",
            "powershell",
            "cmd",
            "python",
            "\"pwsh\"",
            "'python3 {0}'",
            "pwsh -Command \". '{0}'\"",
            "cmd # note",
        ] {
            let found = step(shell);
            assert!(!found.contains(&"a".to_string()), "{shell}: {found:?}");
            assert!(found.contains(&"b".to_string()), "{shell}: {found:?}");
        }
        for shell in [
            "bash",
            "sh",
            "\"bash -e {0}\"",
            "msys2 {0}",
            "alpine.sh {0}",
            "${{ matrix.shell }}",
        ] {
            assert_eq!(step(shell), ["a", "b"], "{shell}");
        }
        // A `-` alone on its line starts a step too.
        assert_eq!(
            script_texts("-\n  shell: cmd\n  run: |\n    # a\n-\n  run: |\n    # b\n"),
            ["b"]
        );
        assert_eq!(
            script_texts("- - shell: cmd\n    run: |\n      # a\n  - run: |\n      # b\n"),
            ["b"]
        );
        // An anchor or a tag on the first key is part of the mapping.
        for property in ["&x", "!!str", "&x !!str"] {
            for (keys, read) in [
                ("run: |\n    # a\n  shell: pwsh", false),
                ("shell: pwsh\n  run: |\n    # a", false),
                ("run: |\n    # a\n  shell: bash", true),
                ("shell: bash\n  run: |\n    # a", true),
            ] {
                let source =
                    format!("defaults:\n  run:\n    shell: pwsh\nsteps:\n- {property} {keys}\n");
                assert_eq!(script_texts(&source).len(), usize::from(read), "{source}");
            }
        }
        // With no value, it says nothing.
        assert_eq!(
            script_texts("- shell: # note\n  run: |\n    # a\n"),
            ["note", "a"]
        );
    }

    #[test]
    fn the_nearest_default_shell_decides_for_a_step_without_one() {
        let defaults = |indent: &str, shell: &str| match shell {
            "" => String::new(),
            _ => format!("{indent}defaults:\n{indent}  run:\n{indent}    shell: {shell}\n"),
        };
        // The shell of the workflow, of the job and of the step, and whether the step is read.
        for (workflow, job, step, read) in [
            ("", "", "", true),
            ("pwsh", "", "", false),
            ("pwsh", "", "bash", true),
            ("pwsh", "bash", "", true),
            ("pwsh", "bash", "cmd", false),
            ("bash", "pwsh", "", false),
            ("bash", "pwsh", "bash", true),
            ("", "pwsh", "", false),
            ("", "pwsh", "sh", true),
            ("bash", "", "python", false),
        ] {
            let (workflow_defaults, job_defaults) = (defaults("", workflow), defaults("    ", job));
            let step_shell = match step {
                "" => String::new(),
                _ => format!("        shell: {step}\n"),
            };
            let steps = format!("    steps:\n      - run: |\n          # a\n{step_shell}");
            // The defaults may come before what they are for or after it. The second job has only
            // the workflow's.
            for (first, last) in [("", &workflow_defaults[..]), (&workflow_defaults[..], "")] {
                for job in [
                    format!("{job_defaults}{steps}"),
                    format!("{steps}{job_defaults}"),
                ] {
                    let source = format!(
                        "{first}jobs:\n  one:\n{job}  two:\n    steps:\n    - run: |\n        # b\n{last}"
                    );
                    let mut expected = Vec::new();
                    expected.extend(read.then_some("a"));
                    expected.extend((workflow != "pwsh").then_some("b"));
                    assert_eq!(script_texts(&source), expected, "{source}");
                }
            }
        }
    }

    #[test]
    fn a_shell_that_is_not_of_a_step_or_of_defaults_decides_nothing() {
        for source in [
            "- with:\n    shell: pwsh\n  run: |\n    # a\n",
            "- run: |\n    # a\n  env:\n    shell: pwsh\n",
            "defaults:\n  shell: pwsh\nsteps:\n- run: |\n    # a\n",
            "run:\n  shell: pwsh\nsteps:\n- run: |\n    # a\n",
            "x:\n  defaults:\n    run:\n      shell: pwsh\nsteps:\n- run: |\n    # a\n",
            "jobs:\n  b:\n    with:\n      run:\n        shell: pwsh\n    steps:\n    - run: |\n        # a\n",
            "defaults:\n  x:\n    shell: pwsh\nsteps:\n- run: |\n    # a\n",
            "- name: |\n    shell: pwsh\n  run: |\n    # a\n",
            "- name: \"b\n    shell: pwsh\"\n  run: |\n    # a\n",
            "- name: b\n    shell: pwsh\n  run: |\n    # a\n",
            "- with: {\n    shell: pwsh\n  }\n  run: |\n    # a\n",
            "- run: |\n    shell: pwsh\n    # a\n",
            "defaults:\n  run:\n    shell: pwsh\n---\nsteps:\n- run: |\n    # a\n",
        ] {
            assert_eq!(script_texts(source), ["a"], "{source:?}");
        }
        // Nor does a job of that name, so the default of the workflow holds for it.
        let job = |header| {
            script_texts(&format!(
                "defaults:\n  run:\n    shell: pwsh\njobs:\n  {header}\n    steps:\n    - run: |\n        # a\n"
            ))
        };
        assert_eq!(job("shell:"), Vec::<String>::new());
        assert_eq!(job("shell: # n"), ["n"]);
    }

    #[test]
    fn a_here_document_ends_at_a_line_indented_with_the_block() {
        assert_eq!(
            script_texts("- run: |\n    cat <<E\n    # not\n    E\n    # a\n"),
            ["a"]
        );
        // An end line that is indented in the script is no end line.
        assert_eq!(
            script_texts("run: |\n  cat <<E\n    E\n  # not\n  E\n  # a\n"),
            ["a"]
        );
    }

    #[test]
    fn a_hash_in_a_github_expression_is_no_comment() {
        for line in [
            "echo \"${{ a == 'b' && '#' }}\" # yes",
            "x=${{ format('{0}#', y) }} # yes",
            "x=${{ a && ' # ' }} # yes",
        ] {
            assert_eq!(
                script_texts(&format!("run: |\n  {line}\n")),
                ["yes"],
                "{line}"
            );
        }
    }

    #[test]
    fn a_stray_quote_in_a_script_does_not_reach_past_it() {
        assert_eq!(
            script_texts(
                "- run: |\n    echo it's\n    # a\n# b\n- run: |\n    # c\n    echo \"x\n- k: v # d\n"
            ),
            ["a", "b", "c", "d"]
        );
    }

    #[test]
    fn the_comments_of_yaml_and_of_a_script_are_apart_and_in_the_order_of_the_file() {
        assert_eq!(
            script_texts("# a\nrun: | # b\n  # c\n  d # e\n# f\nk: v # g\n"),
            ["a", "b", "c", "e", "f", "g"]
        );
    }

    /// A xorshift generator, so a failure repeats.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    const FRAGMENTS: [&str; 38] = [
        "#",
        "# ",
        " ",
        " ",
        "\t",
        "\n",
        "\n",
        "\n",
        "\r\n",
        "\r",
        "a",
        "é",
        ":",
        ": ",
        "- ",
        "'",
        "''",
        "\"",
        "\\",
        "|",
        ">-",
        "|2",
        "[",
        "]",
        "{",
        "}",
        ",",
        "---",
        "...",
        "%",
        "&a",
        "*a",
        "!t",
        "run: |",
        "run: |\n  ",
        "shell: pwsh\n",
        "$(",
        "<<E",
    ];

    #[test]
    fn the_carrier_writes_every_region_of_random_sources_as_the_file_holds_it() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for _ in 0..20_000 {
            let mut source: String = (0..random.below(41))
                .map(|_| FRAGMENTS[random.below(FRAGMENTS.len())])
                .collect();
            if random.below(8) == 0 {
                source.insert(0, '\u{feff}');
            }
            let _ = script_texts(&source);
            let _ = stack(true).document(&source);
        }
    }

    /// The `.yml` and `.yaml` files under `dir`, in order.
    fn yaml_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries.into_iter().filter(|path| !path.is_symlink()) {
            if path.is_dir() {
                files.extend(yaml_files(&path));
            } else if path
                .extension()
                .is_some_and(|extension| extension == "yml" || extension == "yaml")
            {
                files.push(path);
            }
        }
        files
    }

    /// The byte range of each comment that `granit-parser` finds in `source`, or `None` if its
    /// scanner stops at an error, as it does at a tab in the indentation or a template.
    fn oracle(source: &str) -> Option<Vec<Range<usize>>> {
        let bytes: Vec<usize> = source
            .char_indices()
            .map(|(at, _)| at)
            .chain([source.len()])
            .collect();
        let mut found = Vec::new();
        for token in Scanner::new(StrInput::new(source)) {
            let token = token.ok()?;
            if matches!(token.token_type(), TokenType::Comment { .. }) {
                let span = token.span();
                let at = |marker: granit_parser::Marker| {
                    marker
                        .byte_offset()
                        .unwrap_or_else(|| bytes[marker.index()])
                };
                let (start, end) = (at(span.start), at(span.end));
                let end = start + source[start..end].trim_end_matches(['\r', '\n']).len();
                found.push(start..end);
            }
        }
        Some(found)
    }

    /// The YAML of the crates `make fetch-crates` vendors. Every region of every file must be
    /// written back as the file holds it, and where `granit-parser` scans a file without an error,
    /// `yaml::scan` must find the same comments. The counts are printed for the record.
    #[test]
    #[ignore = "needs make fetch-crates"]
    fn the_vendored_crates_round_trip_yaml() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = yaml_files(&manifest.join(".crates/vendor"));
        files.extend(yaml_files(&manifest.join(".crates/c/vendor")));
        assert!(!files.is_empty(), "no YAML: run make fetch-crates");
        let (mut read, mut compared, mut comments_found, mut mismatched) = (0, 0, 0, Vec::new());
        for path in &files {
            // A file that is not UTF-8 is not YAML to a reader of text.
            let Ok(source) = std::fs::read_to_string(path) else {
                continue;
            };
            read += 1;
            for region in &regions(&source, true) {
                check(&source, region);
            }
            let _ = stack(true).document(&source);
            if let Some(expected) = oracle(&source) {
                compared += 1;
                comments_found += expected.len();
                if expected != yaml::scan(&source).comments {
                    mismatched.push(path.clone());
                }
            }
        }
        println!(
            "vendored YAML: files {read} of {}, compared with granit-parser {compared}, \
             comments {comments_found}, mismatched {}",
            files.len(),
            mismatched.len()
        );
        assert!(mismatched.is_empty(), "{mismatched:#?}");
    }
}
