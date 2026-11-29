//! Reads the comments of a Makefile as regions of prose.
//!
//! There is no lexer for make to lean on, so this module finds the comments itself, by what the
//! GNU make manual and its behaviour say. [`comments`] reads one logical line at a time, a
//! physical line plus every line that a backslash carries onto it, and finds the `#` that starts a
//! comment. Then the comments are grouped as [`toml_regions`] groups them, and `region_build`
//! trims them:
//!
//! 1. A comment starts at a `#` that make reads as one, and runs to the end of its logical line.
//!    A recipe line, which make hands to the shell, is not read, and neither is the body of a
//!    `define`, which make keeps as the value of its variable. A `#` inside `$(...)` or `${...}`,
//!    a `$#`, and a `#` after an odd number of backslashes are text. A recipe line is a line that
//!    starts with a tab after a rule: the rest of a line after a rule's `;` is recipe too. A
//!    target-specific variable, such as `a: X = 1`, is an assignment and no rule.
//!    `.RECIPEPREFIX` is not supported; a recipe is taken to start with a tab.
//! 2. Whole-line comments at one column, on consecutive lines, are one run, and a run is one
//!    region. A comment is whole-line when it is the first thing of its logical line, so a `#` on
//!    the second line of a continued assignment is not. A blank line, or any other line between
//!    two comments, parts them. A comment that follows a rule, a variable or a directive is a
//!    region of its own.
//! 3. A comment that ends in a backslash and a line break goes on in the next line, as a C++ `//`
//!    comment does with a line splice. It has a row for each physical line, and the backslash is
//!    the ending of the row it closes. The next row does not start with a `#`.
//! 4. The `#` and the least indent of the region's lines are stripped from every line. A second
//!    `#` is text, so `target: ## Builds it` reads as `# Builds it`.
//!
//! A region with no text, such as `#` alone, is skipped, and so is a line that the skip list
//! masks. A region is read as plain text.
//!
//! A lone CR ends a line, as an LF does: `read` scans a copy with each one made an LF, and the
//! document stays on the bytes of the file.
//!
//! [`toml_regions`]: super::toml_regions

use std::ops::Range;

use super::region::{Region, Surface};
use super::region_build::{Row, line_region, line_start};
use super::skip::List;
use super::{Document, Language, Stack, text_start};

/// The words that open or close a conditional. The rest of their line is not a rule or an
/// assignment.
const CONDITIONALS: [&str; 6] = ["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif"];

/// The other directives. A line that starts with one is neither a rule nor an assignment, unless an
/// assignment operator follows it: `define = 1` assigns to a variable named `define`.
const DIRECTIVES: [&str; 13] = [
    "include", "-include", "sinclude", "export", "unexport", "override", "private", "vpath",
    "undefine", "load", "-load", "define", "endef",
];

/// The words that may come before `define` on the line that opens its body.
const DEFINE_PREFIXES: [&str; 3] = ["override", "export", "private"];

/// The operators that assign to a variable, after its name.
const OPERATORS: [&str; 7] = ["=", ":=", "::=", ":::=", "+=", "?=", "!="];

/// Reads `source` into the first layer: one region block for each comment, or run of comments, if
/// `surfaces` has the comment surface.
pub(super) fn read<'a>(stack: &Stack, surfaces: &[Surface], source: &'a str) -> Document<'a> {
    let skip = |surface| List::new(Language::Make, stack.markup(surface));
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
    let found = comments(source);
    let mut regions = Vec::new();
    let mut at = 0;
    while at < found.len() {
        let end = run_end(source, &found, at);
        regions.extend(line_region(
            source,
            Surface::Comment,
            1,
            &rows(source, &found[at..end]),
            skip(Surface::Comment),
        ));
        at = end;
    }
    regions
}

/// A comment that make strips: from its `#` to the end of its logical line, before the last line
/// break.
struct Found {
    range: Range<usize>,
    /// Whether only blanks come before the `#` in its logical line.
    whole: bool,
}

/// The index after the run that `comments[first]` starts: the comment, and each whole-line comment
/// after it that starts on the next line at its column. A comment that follows code is a run of its
/// own.
fn run_end(source: &str, comments: &[Found], first: usize) -> usize {
    let column = |comment: &Found| comment.range.start - line_start(source, comment.range.start);
    if !comments[first].whole {
        return first + 1;
    }
    let mut end = first + 1;
    while let Some(next) = comments.get(end) {
        let between = &source[comments[end - 1].range.end..next.range.start];
        let next_line = between.matches('\n').count() == 1
            && between
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
        if !(next.whole && next_line && column(next) == column(&comments[first])) {
            break;
        }
        end += 1;
    }
    end
}

/// The rows of a run of comments: one for each physical line, since a comment that ends in a
/// backslash goes on in the next line.
fn rows(source: &str, run: &[Found]) -> Vec<Row> {
    let bytes = source.as_bytes();
    let mut rows = Vec::new();
    for (at, comment) in run.iter().enumerate() {
        let end = comment.range.end;
        let mut lead = if at == 0 {
            comment.range.start
        } else {
            line_start(source, comment.range.start)
        };
        let mut text = comment.range.start + 1;
        let mut i = text;
        // The comment holds a line break only where a backslash carries it on. A lone CR is text
        // here; `read` has made it an LF.
        while let Some(offset) = bytes[i..end].iter().position(|&b| b == b'\n') {
            let newline = i + offset;
            let carriage = newline > text && bytes[newline - 1] == b'\r';
            let mark = newline - usize::from(carriage);
            debug_assert_eq!(
                bytes[mark - 1],
                b'\\',
                "a line break in a comment is carried on"
            );
            rows.push(Row {
                lead,
                rest: text..mark - 1,
                ending: mark - 1..newline + 1,
            });
            (lead, text, i) = (newline + 1, newline + 1, newline + 1);
        }
        let next = run
            .get(at + 1)
            .map_or(end, |next| line_start(source, next.range.start));
        rows.push(Row {
            lead,
            rest: text..end,
            ending: end..next,
        });
    }
    rows
}

/// The end of the logical line that starts at `at`, before its last line break, and where the next
/// one starts. A line break is carried on by an odd number of backslashes right before it, and the
/// CR of a CRLF is not part of the line.
fn logical_line(bytes: &[u8], at: usize) -> (usize, usize) {
    let mut from = at;
    loop {
        let Some(offset) = bytes[from..].iter().position(|&b| b == b'\n') else {
            return (bytes.len(), bytes.len());
        };
        let newline = from + offset;
        let end = if newline > at && bytes[newline - 1] == b'\r' {
            newline - 1
        } else {
            newline
        };
        if !escaped(bytes, at, end) {
            return (end, newline + 1);
        }
        from = newline + 1;
    }
}

/// Whether an odd number of backslashes end `bytes[start..end]`: the last of them is not escaped,
/// and it escapes what follows. Two make a backslash, and the `#` or line break after them is
/// plain.
fn escaped(bytes: &[u8], start: usize, end: usize) -> bool {
    let count = bytes[start..end]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    count % 2 == 1
}

/// The first word of `text` past its blanks, and what follows the word.
fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim_start_matches([' ', '\t']);
    let end = text.find([' ', '\t', '\n', '\r']).unwrap_or(text.len());
    text.split_at(end)
}

/// Whether `rest`, what follows a word, starts with an assignment operator past its blanks.
fn assigns(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t', '\\', '\n', '\r']);
    OPERATORS.iter().any(|operator| rest.starts_with(operator))
}

/// How many bytes the reference at `at`, a `$`, spans before `end`: `$$` and `$x` are two, `$(...)`
/// and `${...}` go to the close that matches, counting the opens of the same bracket inside, and an
/// unterminated one goes to `end`.
fn reference(bytes: &[u8], at: usize, end: usize) -> usize {
    let Some(&open) = bytes.get(at + 1).filter(|_| at + 1 < end) else {
        return 1;
    };
    let close = match open {
        b'(' => b')',
        b'{' => b'}',
        _ => return 2,
    };
    let mut depth = 0usize;
    for (offset, &b) in bytes[at + 2..end].iter().enumerate() {
        if b == open {
            depth += 1;
        } else if b == close {
            if depth == 0 {
                return offset + 3;
            }
            depth -= 1;
        }
    }
    end - at
}

/// What a logical line is, as far as the context of the next one goes.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Nothing but blanks, and maybe a comment.
    Blank,
    /// Something that is no rule and no assignment.
    Other,
    Assignment,
    Rule,
}

/// Scans `start..end` for the `#` that starts a comment. With `syntax` it also tells a rule from an
/// assignment by the first `=` or `:` outside a reference, and stops at the `;` of a rule, since
/// the rest of the line is recipe.
fn scan(bytes: &[u8], start: usize, end: usize, syntax: bool) -> (Kind, Option<usize>) {
    let mut kind = Kind::Blank;
    let mut i = start;
    while i < end {
        let undecided = matches!(kind, Kind::Blank | Kind::Other);
        match bytes[i] {
            b'$' => {
                if kind == Kind::Blank {
                    kind = Kind::Other;
                }
                i += reference(bytes, i, end);
                continue;
            }
            b'#' if !escaped(bytes, start, i) => return (kind, Some(i)),
            // An `=` after a rule's `:` and before its `;` makes the line a target-specific
            // variable: its value runs to the comment, a `;` in it is text, and no recipe follows.
            b'=' if syntax && kind != Kind::Assignment => kind = Kind::Assignment,
            b':' if syntax && undecided => {
                let rest = &bytes[i + 1..end];
                kind = if rest.starts_with(b"=")
                    || rest.starts_with(b":=")
                    || rest.starts_with(b"::=")
                {
                    Kind::Assignment
                } else {
                    Kind::Rule
                };
            }
            b';' if syntax && kind == Kind::Rule => return (kind, None),
            b' ' | b'\t' | b'\r' | b'\n' | b'\\' => {}
            _ => {
                if kind == Kind::Blank {
                    kind = Kind::Other;
                }
            }
        }
        i += 1;
    }
    (kind, None)
}

/// The comments of `source`, in order.
fn comments(source: &str) -> Vec<Found> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut at = text_start(source);
    // How deep inside `define` bodies the line is, and whether the last rule is still the context.
    let (mut depth, mut in_rule) = (0usize, false);
    while at < bytes.len() {
        let (end, next) = logical_line(bytes, at);
        let line = &source[at..end];
        let body = end - line.trim_start_matches([' ', '\t']).len();
        let (word, rest) = first_word(line);
        let rest_at = end - rest.len();
        let mut push = |hash: Option<usize>| {
            if let Some(hash) = hash {
                found.push(Found {
                    range: hash..end,
                    whole: hash == body,
                });
            }
        };
        if depth > 0 {
            // Only a line that does not start with a tab is looked at, and nothing in it is read
            // but the comment of the `endef` that closes the body.
            if !line.starts_with('\t') {
                if word == "define" {
                    depth += 1;
                } else if word == "endef" {
                    depth -= 1;
                    if depth == 0 {
                        push(scan(bytes, rest_at, end, false).1);
                    }
                }
            }
        } else if line.starts_with('\t') && in_rule {
            // A recipe line, which make hands to the shell.
        } else if CONDITIONALS.contains(&word) && !assigns(rest) {
            push(scan(bytes, rest_at, end, false).1);
        } else if DIRECTIVES.contains(&word) && !assigns(rest) {
            let (second, after) = first_word(rest);
            let opens = word == "define"
                || (DEFINE_PREFIXES.contains(&word) && second == "define" && !assigns(after));
            push(scan(bytes, rest_at, end, false).1);
            if opens {
                depth = 1;
            }
            in_rule = false;
        } else {
            let (kind, hash) = scan(bytes, body, end, true);
            push(hash);
            match kind {
                Kind::Rule => in_rule = true,
                Kind::Blank => {}
                Kind::Other | Kind::Assignment => in_rule = false,
            }
        }
        at = next;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Reader;
    use crate::document::map::SegmentKind;

    const COMMENT: [Surface; 1] = [Surface::Comment];

    fn stack() -> Stack {
        Stack::new(Reader::Make {
            surfaces: COMMENT.to_vec(),
        })
    }

    /// The regions of `source`, read as a Makefile is.
    fn regions(source: &str) -> Vec<Region> {
        let stack = stack();
        super::regions(source, &COMMENT, |surface| {
            List::new(Language::Make, stack.markup(surface))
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

    /// The raw comments of `source`, each from its `#` to the end of its logical line.
    fn raw(source: &str) -> Vec<&str> {
        comments(source)
            .into_iter()
            .map(|found| &source[found.range])
            .collect()
    }

    #[test]
    fn lines_at_one_column_on_consecutive_lines_are_one_region() {
        assert_eq!(texts("# a\n# b\n"), ["a\nb"]);
        assert_eq!(texts("# a\n# b"), ["a\nb"]);
        assert_eq!(texts("  # a\n  # b\n"), ["a\nb"]);
        assert_eq!(texts("#a\n# b\n"), ["a\n b"]);
    }

    #[test]
    fn a_blank_line_a_rule_or_another_column_parts_regions() {
        assert_eq!(texts("# a\n\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\nall:\n# b\n"), ["a", "b"]);
        assert_eq!(texts("# a\n  # b\n"), ["a", "b"]);
        assert_eq!(texts("  # a\n# b\n"), ["a", "b"]);
    }

    #[test]
    fn a_comment_after_a_rule_a_variable_or_a_directive_is_a_region_of_its_own() {
        assert_eq!(texts("X = 1 # a\n# b\n# c\n"), ["a", "b\nc"]);
        assert_eq!(texts("all: dep # a\n"), ["a"]);
        assert_eq!(texts("endif # a\n"), ["a"]);
        assert_eq!(texts("include x.mk # a\n"), ["a"]);
    }

    #[test]
    fn a_recipe_line_is_the_shells_and_the_rule_context_ends_at_a_make_line() {
        // After a rule, a tab starts a recipe, whether it follows a comment or a conditional.
        assert_eq!(raw("all:\n\t# a\n\techo b # c\n# d\n\t# e\n"), ["# d"]);
        assert_eq!(
            raw("all:\n\n# a\nifeq (1,1)\n\t# b\nendif\n\t# c\n"),
            ["# a"]
        );
        assert_eq!(
            raw("ifeq (a,a)\nall:\n\t# r\nendif\n\t# r2\n"),
            Vec::<&str>::new()
        );
        // After a make line, a line that starts with a tab is an ordinary make line.
        assert_eq!(raw("X = 1\n\t# a\n"), ["# a"]);
        assert_eq!(raw("ifeq ($(A),b:c) # a\n\t# b\nendif\n"), ["# a", "# b"]);
        assert_eq!(raw("export PATH := a:b # a\n\t# b\n"), ["# a", "# b"]);
        assert_eq!(raw("X ::= y # a\n\t# b\n"), ["# a", "# b"]);
        assert_eq!(raw("a:: b # a\n\t# r\n"), ["# a"]);
        assert_eq!(raw("$(foo): bar # a\n\t# r\n"), ["# a"]);
        // A target-specific variable is an assignment: a `;` in its value is text, and the line
        // after it is a make line.
        assert_eq!(raw("a: X = 1 ; y # a\n\t# b\n"), ["# a", "# b"]);
        assert_eq!(raw("all:\n\t# r\nall: X := a:b\n\t# a\n"), ["# a"]);
        // On a rule line, the first of `;` and `#` decides.
        assert_eq!(raw("all: ; echo x # a\n"), Vec::<&str>::new());
        assert_eq!(raw("all: # a ; echo\n"), ["# a ; echo"]);
        // A line the shell continues is not a comment of make.
        assert_eq!(raw("all:\n\techo a \\\n# not make\n# a\n"), ["# a"]);
    }

    #[test]
    fn a_hash_make_reads_as_text_is_no_comment() {
        assert_eq!(raw("A = x \\# y\n"), Vec::<&str>::new());
        assert_eq!(raw("B = x \\\\# y\n"), ["# y"]);
        assert_eq!(raw("C = $(subst a,#,b) # c\n"), ["# c"]);
        assert_eq!(raw("D = ${x #}\n"), Vec::<&str>::new());
        assert_eq!(raw("E = $$# e\n"), ["# e"]);
        assert_eq!(raw("F = $# f\n"), Vec::<&str>::new());
        assert_eq!(raw("G = $(a (#) b)\n"), Vec::<&str>::new());
        // Quotes mean nothing to make.
        assert_eq!(raw("F = '#' q\n"), ["#' q"]);
        // The name of a variable may be a word that is a directive.
        assert_eq!(raw("define = 1 # a\n# b\n"), ["# a", "# b"]);
    }

    #[test]
    fn a_backslash_carries_a_comment_onto_the_next_line() {
        // The backslash is the ending of its row, so it is not text; the next row is not stripped
        // of a `#`, since it does not start with one.
        assert_eq!(texts("# a \\\n  b\nX = 1\n"), ["a \n b"]);
        assert_eq!(texts("# a \\\n# b\n"), [" a \n# b"]);
        assert_eq!(texts("# a \\\\\nX = 1 # b\n"), ["a \\\\", "b"]);
        assert_eq!(texts("X = a \\\n  # b\n# c\n"), ["b", "c"]);
        assert_eq!(texts("# a \\\r\nX = 1\r\n# b"), [" a \nX = 1\n b"]);
        assert_eq!(texts("# a \\\r\nX = 1\r\n\r\n# b"), [" a \nX = 1", "b"]);
        assert_eq!(raw("# a \\\n  b\nX = 1\n"), ["# a \\\n  b"]);
    }

    #[test]
    fn the_body_of_a_define_is_not_read() {
        let nested = "define V\n# a\n  define W\n  # b\n  endef\n# c\nendef # d\n# e\n";
        assert_eq!(raw(nested), ["# d", "# e"]);
        assert_eq!(raw("override define V\n# a\nendef\n"), Vec::<&str>::new());
        assert_eq!(raw("define V # a\nx\nendef\n"), ["# a"]);
        assert_eq!(raw("define V\nendef#x\n# a\nendef\n# b\n"), ["# b"]);
        assert_eq!(
            raw("define V\n  override define W\n  endef\n# a\n"),
            ["# a"]
        );
        assert_eq!(raw("define V\n\t# a\nendef\n"), Vec::<&str>::new());
    }

    #[test]
    fn a_line_break_of_either_kind_is_a_gap_and_a_byte_order_mark_is_not_text() {
        assert_eq!(texts("# a\r\n# b\r\n"), ["a\nb"]);
        assert_eq!(texts("# a\r\n\r\n# b\r\n"), ["a", "b"]);
        assert_eq!(texts("X = 1 # a\r\n# b\r\n"), ["a", "b"]);
        assert_eq!(texts("\u{feff}# a\n# b\n"), ["a\nb"]);
        assert_eq!(texts("\u{feff}X = 1\n# a\n# b\n"), ["a\nb"]);
    }

    #[test]
    fn a_second_hash_is_text_and_a_banner_is_cut() {
        assert_eq!(texts("## a\n## b\n"), ["# a\n# b"]);
        assert_eq!(texts("all: ## Builds it\n"), ["# Builds it"]);
        assert_eq!(texts("# ====\n# a\n"), ["\na"]);
        assert_eq!(texts("####\n"), Vec::<String>::new());
    }

    #[test]
    fn a_region_with_no_text_is_skipped_and_blank_lines_keep_their_place() {
        assert_eq!(texts("#\n"), Vec::<String>::new());
        assert_eq!(texts("#\n# a\n#\n"), ["\na\n"]);
    }

    #[test]
    fn the_comment_surface_decides_whether_a_comment_is_read() {
        let skip = |surface| List::new(Language::Make, stack().markup(surface));
        assert!(super::regions("# a\n", &[], skip).is_empty());
        assert_eq!(stack().document("# a\n").regions.len(), 1);
    }

    /// The text of every region of `source`, read as a file is: through the reader, which scans a
    /// lone CR as an LF.
    fn read_texts(source: &str) -> Vec<String> {
        stack()
            .read(source)
            .regions
            .into_iter()
            .map(|region| region.inner)
            .collect()
    }

    #[test]
    fn a_lone_cr_ends_a_line_of_a_run() {
        let lf = "# file's\n# words.\n";
        for source in [lf.replace('\n', "\r"), lf.replace('\n', "\r\n")] {
            assert_eq!(read_texts(&source), read_texts(lf), "{source:?}");
            assert_eq!(read_texts(&source), ["file's\nwords."]);
        }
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

    const FRAGMENTS: [&str; 28] = [
        "#", "#", "##", "# ", " ", "\t", "\t", "\n", "\n", "\r\n", "\r", "\\", "\\", "a", "é", "=",
        ":", ";", "$", "$(", ")", "{", "}", "define ", "endef", "all:", "X = 1", "\u{feff}",
    ];

    #[test]
    fn the_carrier_writes_every_region_of_random_sources_as_the_file_holds_it() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for _ in 0..20_000 {
            let source: String = (0..random.below(41))
                .map(|_| FRAGMENTS[random.below(FRAGMENTS.len())])
                .collect();
            let _ = texts(&source);
            let _ = stack().document(&source);
            let _ = read_texts(&source);
        }
    }
}
