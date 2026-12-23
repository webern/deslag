//! Reads the comments of a shell script as regions of prose.
//!
//! The scanner in `shell` finds the `#` comments, and says what is one. The comments are grouped as
//! `region_build::hash_comment_regions` groups them, as `toml_regions` documents: a run of
//! whole-line comments at one column is one region, a comment after a command is a region of its
//! own, and the `#` and the least indent are stripped. A region is read as plain text.
//!
//! A lone CR ends a line, as an LF does: `read` scans a copy with each one made an LF, and the
//! document stays on the bytes of the file.

use super::region::{Region, Surface};
use super::region_build::hash_comment_regions;
use super::shell::comments;
use super::skip::List;
use super::{Document, Language, Stack};

/// Reads `source` into the first layer: one region block for each comment, or run of comments, if
/// `surfaces` has the comment surface.
pub(super) fn read<'a>(stack: &Stack, surfaces: &[Surface], source: &'a str) -> Document<'a> {
    let skip = |surface| List::new(Language::Shell, stack.markup(surface));
    let copy = super::lone_returns_as_newlines(source);
    let scanned = copy.as_deref().unwrap_or(source);
    Document::of_regions(stack, source, regions(scanned, surfaces, skip))
}

/// The regions of `source` of the surfaces asked for, in the order of the file. `skip` gives the
/// list that says what is not prose in the comments of a surface.
pub(super) fn regions(
    source: &str,
    surfaces: &[Surface],
    skip: impl Fn(Surface) -> List,
) -> Vec<Region> {
    if !surfaces.contains(&Surface::Comment) {
        return Vec::new();
    }
    hash_comment_regions(source, &comments(source), skip(Surface::Comment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Reader;
    use crate::document::map::SegmentKind;
    use crate::document::shell::comments_in;

    const COMMENT: [Surface; 1] = [Surface::Comment];

    fn stack() -> Stack {
        Stack::new(Reader::Shell {
            surfaces: COMMENT.to_vec(),
        })
    }

    /// The regions of `source`, read as a script is.
    fn regions(source: &str) -> Vec<Region> {
        let stack = stack();
        super::regions(source, &COMMENT, |surface| {
            List::new(Language::Shell, stack.markup(surface))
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

    /// The text of every region of `source`, after checking each one.
    fn texts(source: &str) -> Vec<String> {
        let found = regions(source);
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

    /// Checks that the regions of each source are the ones beside it, and that a comment on a line
    /// after the source is still read. It is after a command, so it is not part of a run.
    fn reads(cases: &[(&str, &[&str])]) {
        for (source, expected) in cases {
            let mut expected = expected.to_vec();
            expected.push("yes");
            assert_eq!(
                texts(&format!("{source}\n: # yes\n")),
                expected,
                "{source:?}"
            );
        }
    }

    #[test]
    fn lines_at_one_column_on_consecutive_lines_are_one_region() {
        assert_eq!(texts("# a\n# b"), ["a\nb"]);
        assert_eq!(texts("  # a\n  # b\n"), ["a\nb"]);
        assert_eq!(texts("# a\n\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\n  # b\n"), ["a", "b"]);
        assert_eq!(texts("# a\nx=1 # b\n# c\n# d\n"), ["a", "b", "c\nd"]);
        assert_eq!(texts("a # b\nc # d\n"), ["b", "d"]);
    }

    #[test]
    fn a_hash_at_the_start_of_a_word_is_a_comment_and_one_in_a_word_is_not() {
        reads(&[
            ("#a", &["a"]),
            ("a;#b", &["b"]),
            ("a\t#b", &["b"]),
            ("(#b\na)", &["b"]),
            ("x=$(#b\na)", &["b"]),
            ("x=$(#b)\na)", &["b)"]),
            ("x=`#b\na`", &["b"]),
            ("f() { # b\na; }", &["b"]),
            ("a && # b\nc", &["b"]),
            ("a#b", &[]),
            ("\"x\"#b 'x'#b", &[]),
            ("$x#b ${x}#b $(x)#b `x`#b", &[]),
            ("echo $((16#ff)) 16#ff", &[]),
            ("echo \\# b", &[]),
        ]);
    }

    #[test]
    fn a_hash_in_a_pattern_is_no_comment() {
        reads(&[
            ("[[ $a = (a|#) ]]", &[]),
            (
                "[[ $a =~ ^# && $a =~ \\# && $a =~ \"#\" && $a =~ (#|b) ]]",
                &[],
            ),
            ("print (*/)#x(.)", &[]),
            ("[[ $a = (#i)x ]]; print *(#qN.) (#b)(*)", &[]),
            ("case $a in (#i)x) a ;; esac", &[]),
        ]);
    }

    #[test]
    fn a_hash_after_a_blank_in_a_group_of_a_pattern_is_no_comment() {
        reads(&[
            ("[[ $a =~ ^([^ #]+) ]] && b # c", &["c"]),
            ("[[ $a =~ ^([^ #]+)$ ]]; x=\"b\nc\" # d", &["d"]),
            ("[[ $a =~ ^(#+ )(.*) ]] # b", &["b"]),
            ("[[ $a =~ (# |x) ]] # b", &["b"]),
            ("[[ $a =~ ((b| #) c) ]] # d", &["d"]),
            ("[[ $a =~ ^b|( #) ]] # c", &["c"]),
            (
                "[[ $a = (b| #) || $a != (b| #) || $a == (b| #) ]] # c",
                &["c"],
            ),
            ("[[ $a = +([ #])* ]]; b=${a##+([ #])} # c", &["c"]),
            ("[[ $a = *(\" # \"|' # '|$(b # c\n)| #) ]] # d", &["c", "d"]),
            (
                "x=$(case $a in *([ #])*) b ;; !( #)|( #)) c ;; esac) # d",
                &["d"],
            ),
            ("x=$(case $a in b|case) c ;; esac) # d", &["d"]),
            // What is not a pattern.
            ("[[ -n $a && ( # b\n $c ) ]]", &["b"]),
            ("[[ $a = b && ( # c\n $d ) ]]", &["c"]),
            ("x=( # b\n c # d\n) # e", &["b", "d", "e"]),
            ("x+=( # b\n)", &["b"]),
            ("f() ( # a\n b\n) # c", &["a", "c"]),
            ("f()( # a\n b\n) # c", &["a", "c"]),
            ("f ()(a 'b\n# \"c\"\n') # d", &["d"]),
            ("f()((a << b)) # c\n# d\nb", &["c", "d"]),
            ("a <( # b\n c) > >( # d\n e)", &["b", "d"]),
            ("a =(b 'c\n# d' # e\n) f", &["e"]),
            ("(test a = b)||( # c\n d)", &["c"]),
            ("(test a = b)|( # c\n d)", &["c"]),
            ("[[ a = b||( # c\n d) ]]", &["c"]),
            ("test a = b&&( # c\n d)", &["c"]),
            ("if !( # a\n b); then c; fi", &["a"]),
            // A group that its line does not close is read as commands from the next line on.
            ("a(b(c\n# d\n) # e\n) # f", &["d", "e", "f"]),
        ]);
    }

    #[test]
    fn a_backslash_and_a_line_break_join_two_lines_of_code() {
        reads(&[
            ("a \\\n# c", &["c"]),
            ("a \\\r\n# c", &["c"]),
            ("a\\\n#c", &[]),
            ("a\\\r\n#c", &[]),
            // A comment is not carried on.
            ("# a \\\nb # c", &["a \\", "c"]),
        ]);
    }

    #[test]
    fn a_quoted_string_is_text() {
        reads(&[
            ("a 'b # c\n# d\n' # e", &["e"]),
            ("a 'b\\' # c", &["c"]),
            ("a $'b\\' # c' # d", &["d"]),
            ("a \"b # c\n# d\n\\\" # e\" # f", &["f"]),
            ("a \"it's # b\" # c", &["c"]),
            ("a $\"b # c\" # d", &["d"]),
            ("a \"$' # b\" # c", &["c"]),
        ]);
        // A quote that does not close is a byte of text.
        assert_eq!(texts("it's # a\n# b\n"), ["a", "b"]);
        assert_eq!(texts("a $'b\\' # c\n"), ["c"]);
    }

    #[test]
    fn a_parameter_expansion_is_text() {
        reads(&[
            ("a $# # b", &["b"]),
            ("a $$ $! $? $* $@ $- # b", &["b"]),
            ("a ${#x} ${x#y} ${x## # } ${x%#} ${x:- # b} # c", &["c"]),
            ("a ${x:-'}'} ${x:-\\} # } # b", &["b"]),
            ("a ${x:-{ # b} # c", &["c"]),
            ("a ${x:-${y:- # b} # c} # d", &["d"]),
            ("a ${x:-\"}\" # b} # c", &["c"]),
            // In a string, a quote is text unless the operator takes a pattern.
            ("a \"${x:-it's}\" # b\nc 'd'", &["b"]),
            ("a \"${x#'}'}\" # b", &["b"]),
            ("a \"${x[1]%'}\" # no'}\" # b", &["b"]),
            ("a \"${!x/'}'}\" # b", &["b"]),
            ("a \"${x^'}\" # no'}\" # b", &["b"]),
            ("a \"${x,'}\" # no'}\" # b", &["b"]),
            ("a \"${@#'}'}\" # b", &["b"]),
            ("a \"${x#it's}\" # b\nc 'd'", &["b"]),
            // The flags of zsh.
            ("a ${(s:#:)x} ${(s:\":)x} ${(s:':)x} # b", &["b"]),
            ("a \"${(s:}:)x#'}'}\" # b", &["b"]),
        ]);
    }

    #[test]
    fn arithmetic_is_text() {
        reads(&[
            ("a $(( 1 # b\n)) # c", &["c"]),
            ("a $(( (1 << 2) # b\n)) # c", &["c"]),
            ("(( x << 2 )) # b\n# c", &["b", "c"]),
            ("(( x == '#' || x == \")\" )) # b", &["b"]),
            ("if a && ((x << y)); then # b\nc; fi", &["b"]),
            // A quote in arithmetic that does not close on its line.
            ("(( it's )) # b\na 'c'", &["b"]),
            // A subshell first in `$( )` or in a subshell.
            ("a $((b); c # d\n) # e", &["d", "e"]),
            ("((a); b # c\n) # d", &["c", "d"]),
        ]);
    }

    #[test]
    fn commands_in_a_string_an_expansion_or_arithmetic_are_read() {
        reads(&[
            ("a \"b $( # c\nd) # e\" # f", &["c", "f"]),
            ("a \"`# c\nd` # e\" # f", &["c", "f"]),
            ("a ${x:-$( # b\nc)} # d", &["b", "d"]),
            ("a $(( $( # b\nc) )) # d", &["b", "d"]),
            ("a \"$(b \"$( # c\nd)\" # e\n)\" # f", &["c", "e", "f"]),
        ]);
    }

    #[test]
    fn a_backtick_ends_a_comment_in_the_commands_it_closes() {
        reads(&[
            ("a `b # c` # d", &["c", "d"]),
            ("a `(b # c` # d", &["c", "d"]),
            ("a `b \\`c\\` # d` # e", &["d", "e"]),
            ("a # b `c` d", &["b `c` d"]),
            ("a `b # \\`c\\` d` # e", &["\\`c\\` d", "e"]),
        ]);
    }

    #[test]
    fn the_paren_of_a_case_pattern_closes_nothing() {
        reads(&[
            (
                "x=$(case $a in # b\n  a) # c\n    d ;; # e\n  (b|c) # f\n  esac # g\n) # h",
                &["b", "c", "e", "f", "g", "h"],
            ),
            ("x=\"$(case $a in a) b;; esac)\" # c", &["c"]),
            (
                "x=\"$(case $a in a)# b\nc;& b) d;;& c) e;| d) f; esac)\" # g",
                &["b", "g"],
            ),
            (
                "x=$(case $(b) in a) case c in d) e;; esac;; b) f;; esac) # g",
                &["g"],
            ),
            (
                "x=\"$(if a; then case b in c) \"p # no\";; esac; fi)\" # e",
                &["e"],
            ),
            ("x=\"$(a|case b in c) \"p # no\";; esac)\" # e", &["e"]),
            (
                "x=\"$(a <(case b in c) d;; e) \"p # no\";; esac))\" # e",
                &["e"],
            ),
            (
                "x=\"$(f() { case b in c) \"p # no\";; esac; })\" # e",
                &["e"],
            ),
            ("x=\"$(case b in c) d;| e) \"p # no\";; esac)\" # f", &["f"]),
            // A pattern of zsh may go on after a group.
            ("x=\"$(case $a in (b|c)*) \"p # no\";; esac)\" # d", &["d"]),
            ("a <(case b in c) d;; esac) \"# e\" # f", &["f"]),
            // `case` is a plain word where no command may start, and as the first word of an array.
            ("x=$(echo case b in c) # d", &["d"]),
            ("x=(case b in c) # d", &["d"]),
            ("x=\"$(y=(case b in c) \"p # no\")\" # d", &["d"]),
            ("x=\"$(case $a in\n case) \"p # no\";; esac)\" # d", &["d"]),
            // A `case` with no `esac` ends with the `$( )` it is in.
            ("x=\"$(case a in b) c;; d) e)\" # f", &["f"]),
            ("a) # b", &["b"]),
        ]);
    }

    #[test]
    fn a_case_may_follow_a_word_that_starts_a_command() {
        for word in [
            "if", "then", "else", "elif", "while", "until", "do", "time", "!", "{",
        ] {
            let source = format!("x=\"$({word} case a in b) \"p # no\";; esac)\" # c\n");
            assert_eq!(texts(&source), ["c"], "{word}");
        }
    }

    #[test]
    fn the_body_of_a_here_document_is_text() {
        reads(&[
            ("a <<E # b\n# c\nit's \"\nE\n# d", &["b", "d"]),
            ("a << 'E F'\n# c\nE F\n# d", &["d"]),
            ("a <<\\E <<\"F\" # b\n# c\nE\n# d\nF\n# e", &["b", "e"]),
            ("a <<-E\n\t# c\n\t\tE\n# d", &["d"]),
            ("a <<E\n\tE\n# c\nE\n# d", &["d"]),
            ("a <<E\r\n# c\r\nE\r\n# d", &["d"]),
            ("x=$(a <<E\n# c )\nE\n) # d", &["d"]),
            ("a <<E \\\n b\n# c\nE\n# d", &["d"]),
            ("a <<''\n# c\n\n# d", &["d"]),
            ("a <<< E # b\n# c\nE", &["b", "c"]),
            ("a <<\n# c", &["c"]),
            // No line ends it, or only a line before it.
            ("E\na <<E\n# c", &["c"]),
        ]);
    }

    #[test]
    fn a_backtick_may_follow_the_end_of_a_here_document() {
        reads(&[
            (
                "U=`cat <<EOT\nIt's a tool.\n# Print a \"heading\" here\nEOT`\n# one\necho 'x' # two",
                &["one", "two"],
            ),
            ("x=`a <<-E\n\t# b\n\tE` # c", &["c"]),
            ("x=`a <<E\n# b \\`c\\`\nE\n# d` # e", &["d", "e"]),
            // A body with no end line before the backtick is ignored, as one in a file is.
            ("x=`a <<E\n# b` # c\nE", &["b", "c"]),
        ]);
        assert_eq!(
            script("---\n  x=`a <<E\n  # it's\n  E`\n  # b\n---\n", 2),
            ["# b"]
        );
    }

    #[test]
    fn a_string_or_an_expansion_that_never_closes_does_not_hide_the_rest() {
        assert_eq!(texts("# a\nb \" # c\n# d\n"), ["a", "c", "d"]);
        assert_eq!(texts("# a\nb ${c # d\n# e\n"), ["a", "d", "e"]);
        assert_eq!(texts("# a\nb $((c # d\n# e\n"), ["a", "d", "e"]);
        // The here-document that waited when the string opened still waits.
        assert_eq!(texts("b <<E \"c $( # d\n) # e\n# f\nE\n# g\n"), ["d", "g"]);
        // An index past the end.
        assert_eq!(texts("# a\nb \\"), ["a"]);
        assert_eq!(texts("# a\nb \"\\"), ["a"]);
        assert_eq!(texts("# a\nb <<\\"), ["a"]);
    }

    #[test]
    fn a_first_line_for_the_system_or_for_zsh_is_no_comment() {
        assert_eq!(texts("#!/bin/sh\n# a\n"), ["a"]);
        assert_eq!(texts("#!/bin/sh"), Vec::<String>::new());
        assert_eq!(texts("\u{feff}#!/bin/sh\r\n# a\n"), ["a"]);
        assert_eq!(texts("#compdef git\n# a\n"), ["a"]);
        assert_eq!(texts("#autoload\n# a\n"), ["a"]);
        assert_eq!(texts("# compdef git\n"), ["compdef git"]);
        assert_eq!(texts("# a\n#!b\n"), [" a\n!b"]);
    }

    #[test]
    fn a_directive_of_a_tool_is_masked_and_prose_about_it_is_not() {
        for line in [
            "shellcheck disable=SC2086 # word splitting is wanted",
            "shellcheck source=lib/a.sh",
            "-*- mode: sh -*-",
            "vim: set ft=zsh:",
            "vim: ft=zsh",
            "vim:ft=zsh",
        ] {
            assert_eq!(
                texts(&format!("# {line}\n")),
                Vec::<String>::new(),
                "{line}"
            );
        }
        for line in [
            "Run shellcheck.",
            "Set vim: the editor of this script.",
            "The PBS - an old scheduler.",
            "The SBATCH -- lines, and the BSUB - ones.",
        ] {
            assert_eq!(texts(&format!("# {line}\n")), [line]);
        }
        for line in ["#SBATCH --time=1:00", "#PBS -l nodes=1", "#BSUB\t-J a"] {
            assert_eq!(texts(&format!("{line}\n# a\n")), ["a"], "{line}");
        }
        assert_eq!(texts("#PBS - a scheduler\n"), ["PBS - a scheduler"]);
    }

    #[test]
    fn a_line_break_of_either_kind_is_a_gap_and_a_byte_order_mark_is_not_text() {
        assert_eq!(texts("# a\r\n# b\r\n"), ["a\nb"]);
        assert_eq!(texts("a # b\r\n# c\r\n"), ["b", "c"]);
        assert_eq!(texts("\u{feff}# a\n# b\n"), ["a\nb"]);
    }

    #[test]
    fn a_lone_cr_ends_a_line_of_a_run() {
        let read_texts = |source: &str| -> Vec<String> {
            let regions = stack().read(source).regions;
            regions.into_iter().map(|region| region.inner).collect()
        };
        assert_eq!(
            read_texts("# file's\r# own words.\r"),
            ["file's\nown words."]
        );
        assert_eq!(read_texts("a <<E\r# b\rE\r# c\r"), ["c"]);
    }

    #[test]
    fn the_comment_surface_decides_whether_a_comment_is_read() {
        let skip = |surface| List::new(Language::Shell, stack().markup(surface));
        assert!(super::regions("# a\n", &[], skip).is_empty());
        assert_eq!(stack().document("# a\n").regions.len(), 1);
    }

    /// The text of each comment of the script in the lines of `source` between two lines of `---`.
    fn script(source: &str, indent: usize) -> Vec<&str> {
        let start = source.find("---\n").unwrap() + 4;
        let end = source.rfind("---").unwrap();
        comments_in(source, start..end, indent)
            .into_iter()
            .map(|range| &source[range])
            .collect()
    }

    #[test]
    fn a_script_in_some_lines_of_a_file_is_read_without_its_indent() {
        let source =
            "k: 'a # b\n---\n    #!/bin/sh\n    a <<E # c\n    # d\n    E\n    # e\n---\n# f\n";
        assert_eq!(script(source, 4), ["# c", "# e"]);
        let tabs = "---\n  a <<-E\n  # b\n  \t\tE\n  # c\n---\n";
        assert_eq!(script(tabs, 2), ["# c"]);
        // An indent of its own keeps a line from ending the here-document.
        let deeper = "---\n  a <<E\n    E\n  # b\n  E\n  # c\n---\n";
        assert_eq!(script(deeper, 2), ["# c"]);
        // A line that ends it after the script does not count, and an open quote stays inside.
        assert_eq!(script("---\n  a <<E 'b\n  # c\n---\nE'\n", 2), ["# c"]);
        assert_eq!(script("---\n---\n", 2), Vec::<&str>::new());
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

    const FRAGMENTS: [&str; 42] = [
        "#",
        "# ",
        "# a",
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
        "'",
        "$'",
        "\"",
        "\\",
        "`",
        "$(",
        "(",
        ")",
        "$((",
        "((",
        "))",
        "${",
        "${(",
        "}",
        "[",
        "#",
        "<<E",
        "<<-E",
        "E",
        "<",
        "case x in",
        "in",
        "esac",
        ";;",
        ";",
        "|",
        "&",
        "{",
        "then",
    ];

    #[test]
    fn the_carrier_writes_every_region_of_random_scripts_as_the_file_holds_it() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for _ in 0..20_000 {
            let mut source: String = (0..random.below(41))
                .map(|_| FRAGMENTS[random.below(FRAGMENTS.len())])
                .collect();
            if random.below(8) == 0 {
                source.insert(0, '\u{feff}');
            }
            let _ = texts(&source);
            let _ = stack().document(&source);
        }
    }
}
