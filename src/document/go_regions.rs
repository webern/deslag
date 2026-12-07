//! Reads the comments of a Go file as regions of prose.
//!
//! The scanner in `go` finds the comments and says what each one is. A doc comment, the comment
//! group that `go doc` shows for a declaration, a spec or a field, is the doc comment surface; any
//! other comment is the comment surface. A cgo preamble, the C code before an `import "C"`, and a
//! directive such as `//go:build` are not prose and are no region. A `/* */` comment that is not
//! closed is no region either.
//!
//! Whole-line `//` comments of one surface at one column, on consecutive lines, are one region.
//! Only whitespace and a line break may lie between two of them, so a directive between two parts
//! them. A comment after code on its line is a region of its own, and so is a `/* */` comment. The
//! `//` or `/*` and `*/`, and the least indent, are stripped as `region_build` strips them. Both
//! surfaces are read as plain text: the syntax of a Go doc comment, such as an indented code block
//! or a `[Name]` link, is not Markdown.
//!
//! A lone CR ends a line, as an LF does: `read` scans a copy with each one made an LF, and the
//! document stays on the bytes of the file.

use super::go::{Comment, Kind, comments};
use super::region::{Region, Surface};
use super::region_build::{Row, block_region, line_region, line_start, whole_line};
use super::skip::List;
use super::{Document, Language, Stack};

/// The bytes of the `//` and `/*` that open a comment.
const MARKER: usize = 2;

/// Reads `source` into the first layer: one region block for each comment, or run of comments, of
/// a surface in `surfaces`.
pub(super) fn read<'a>(stack: &Stack, surfaces: &[Surface], source: &'a str) -> Document<'a> {
    let skip = |surface| List::new(Language::Go, stack.markup(surface));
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
    let read: Vec<(Comment, Surface)> = comments(source)
        .into_iter()
        .filter(|comment| !comment.block || comment.terminated)
        .filter_map(|comment| {
            let surface = match comment.kind {
                Kind::Doc => Surface::DocComment,
                Kind::Plain => Surface::Comment,
                Kind::Preamble | Kind::Directive => return None,
            };
            Some((comment, surface))
        })
        .collect();
    let mut regions = Vec::new();
    let mut at = 0;
    while let Some((first, surface)) = read.get(at) {
        let end = run_end(source, &read, at);
        let run = &read[at..end];
        at = end;
        if !surfaces.contains(surface) {
            continue;
        }
        regions.extend(if first.block {
            block_region(
                source,
                *surface,
                first.range.clone(),
                MARKER,
                skip(*surface),
            )
        } else {
            line_region(source, *surface, MARKER, &rows(source, run), skip(*surface))
        });
    }
    regions
}

/// The index after the run that `read[first]` starts. A block comment, and a comment after code,
/// is a run of its own.
fn run_end(source: &str, read: &[(Comment, Surface)], first: usize) -> usize {
    let column = |comment: &Comment| comment.range.start - line_start(source, comment.range.start);
    let joins = |(last, last_surface): &(Comment, Surface),
                 (next, surface): &(Comment, Surface)| {
        let gap = &source[last.range.end..next.range.start];
        !next.block
            && surface == last_surface
            && whole_line(source, next.range.start)
            && column(next) == column(last)
            && gap.bytes().all(|b| b.is_ascii_whitespace())
            && gap.matches('\n').count() == 1
    };
    let (start, _) = &read[first];
    if start.block || !whole_line(source, start.range.start) {
        return first + 1;
    }
    let mut end = first + 1;
    while read
        .get(end)
        .is_some_and(|next| joins(&read[end - 1], next))
    {
        end += 1;
    }
    end
}

/// The rows of a run of `//` comments, one for each line.
fn rows(source: &str, run: &[(Comment, Surface)]) -> Vec<Row> {
    run.iter()
        .enumerate()
        .map(|(at, (comment, _))| {
            let lead = if at == 0 {
                comment.range.start
            } else {
                line_start(source, comment.range.start)
            };
            let end = comment.range.end;
            let next = run
                .get(at + 1)
                .map_or(end, |(next, _)| line_start(source, next.range.start));
            Row {
                lead,
                rest: comment.range.start + MARKER..end,
                ending: end..next,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Reader;
    use crate::document::map::SegmentKind;
    use Surface::{Comment as Plain, DocComment as Doc};

    const BOTH: [Surface; 2] = [Doc, Plain];

    fn stack() -> Stack {
        Stack::new(Reader::Go {
            surfaces: BOTH.to_vec(),
        })
    }

    /// The surface and text of every region of `source`, after checking that the carrier of each
    /// writes it as the file holds it, that its map tiles its text, and that each verbatim stretch
    /// is the file's bytes.
    fn texts(source: &str) -> Vec<(Surface, String)> {
        let stack = stack();
        let found = super::regions(source, &BOTH, |surface| {
            List::new(Language::Go, stack.markup(surface))
        });
        for region in &found {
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
        }
        found
            .into_iter()
            .map(|region| (region.surface, region.inner))
            .collect()
    }

    fn doc(text: &str) -> (Surface, String) {
        (Doc, text.to_string())
    }

    fn plain(text: &str) -> (Surface, String) {
        (Plain, text.to_string())
    }

    #[test]
    fn the_comment_before_a_declaration_is_its_doc_comment() {
        assert_eq!(
            texts("// Package a is.\npackage a\n\n// F does.\n// It returns.\nfunc F() {}\n"),
            [doc("Package a is."), doc("F does.\nIt returns.")]
        );
        assert_eq!(texts("/* T is. */\ntype T int\n"), [doc("T is.")]);
        assert_eq!(
            texts("package a\n\n// A blank line.\n\nfunc F() {}\n"),
            [plain("A blank line.")]
        );
        // Only the last group is the doc comment, and a comment on the line before is not in it.
        assert_eq!(
            texts("package a // the clause\n// a\n\n// b\nvar V = 1\n"),
            [plain("the clause"), plain("a"), doc("b")]
        );
        assert_eq!(texts("package a\n// trailing\n"), [plain("trailing")]);
    }

    #[test]
    fn a_spec_of_a_group_and_a_field_have_doc_comments_and_a_function_body_does_not() {
        let source = "package a\n\nconst (\n\t// A is.\n\tA = 1 // one\n\t// end\n)\n\ntype T struct {\n\t// F is.\n\tF struct {\n\t\t// G is.\n\t\tG int\n\t}\n}\n\ntype I interface {\n\t// M does.\n\tM()\n}\n\nfunc F() {\n\t// a plain one\n\tvar x int\n\t_ = x\n}\n";
        assert_eq!(
            texts(source),
            [
                doc("A is."),
                plain("one"),
                plain("end"),
                doc("F is."),
                doc("G is."),
                doc("M does."),
                plain("a plain one"),
            ]
        );
    }

    #[test]
    fn a_comment_inside_a_declaration_that_goes_on_is_plain() {
        assert_eq!(
            texts("const X = a ||\n\t// why\n\tb\n\nvar (\n\tc,\n\t// why\n\td int\n)\n"),
            [plain("why"), plain("why")]
        );
        assert_eq!(
            texts("var V = []int{\n\t// one\n\t1,\n}\n\nfunc F(\n\t// x\n\tx int,\n) {}\n"),
            [plain("one"), plain("x")]
        );
    }

    #[test]
    fn a_string_a_raw_string_or_a_rune_holds_no_comment() {
        assert_eq!(
            texts("var a = \"// no \\\" /* no\" // yes\n"),
            [plain("yes")]
        );
        assert_eq!(
            texts("var a = `\n// no\n/* no` + '/' + '\\'' // yes\n"),
            [plain("yes")]
        );
        // A string that is not closed stops at its line's end.
        assert_eq!(texts("var a = \"open\n// yes\n"), [plain("yes")]);
    }

    #[test]
    fn a_directive_and_a_cgo_preamble_are_not_read() {
        assert_eq!(
            texts("//go:build linux\n// +build linux\n\n// Package a.\npackage a\n"),
            [doc("Package a.")]
        );
        assert_eq!(
            texts("// F does.\n//\n//go:noinline\nfunc F() {}\n"),
            [doc("F does.\n")]
        );
        assert_eq!(
            texts(
                "func F() {\n\tx() //nolint:errcheck // why\n\ty() //nolint\n\t// nolint is a word\n}\n"
            ),
            [plain("nolint is a word")]
        );
        // `// go:x` has a space, so it is prose; `/*line` is a directive.
        assert_eq!(texts("// go:x\n/*line a.go:1*/\n"), [plain("go:x")]);
        for source in [
            "package a\n\n// #include <stdio.h>\nimport \"C\"\n",
            "package a\n\n/*\n#include <stdio.h>\n*/\nimport \"C\"\n",
            "package a\n\n// #include <stdio.h>\nimport (\n\t\"C\"\n)\n",
            "package a\n\nimport (\n\t// #include <stdio.h>\n\t\"C\"\n\t\"fmt\"\n)\n",
        ] {
            assert_eq!(texts(source), [], "{source:?}");
        }
    }

    #[test]
    fn lines_of_one_surface_at_one_column_are_one_region() {
        assert_eq!(
            texts("func F() {\n\t// a\n\t// b\n\n\t// c\n\t  // d\n\tx() // e\n\t// f\n}\n"),
            [
                plain("a\nb"),
                plain("c"),
                plain("d"),
                plain("e"),
                plain("f")
            ]
        );
        assert_eq!(
            texts("/*\n * a\n * b\n */\nfunc F() {}\n/* c */ /* d */\n"),
            [doc("a\nb"), plain("c"), plain("d")]
        );
        // A block comment that is not closed is no region.
        assert_eq!(texts("// a\n/* b\n"), [plain("a")]);
    }

    #[test]
    fn a_line_break_of_any_kind_ends_a_line_and_a_byte_order_mark_is_not_text() {
        let lf = "// F is the\n// function.\nfunc F() {}\n";
        let read = |source: &str| -> Vec<String> {
            stack()
                .read(source)
                .regions
                .into_iter()
                .map(|region| region.inner)
                .collect()
        };
        for source in [lf.replace('\n', "\r"), lf.replace('\n', "\r\n")] {
            assert_eq!(read(&source), ["F is the\nfunction."], "{source:?}");
        }
        assert_eq!(
            texts(&format!("\u{feff}{lf}")),
            [doc("F is the\nfunction.")]
        );
    }

    #[test]
    fn the_surfaces_decide_which_comments_are_read() {
        let source = "// F does.\nfunc F() {\n\t// a\n}\n";
        let read = |surfaces: &[Surface]| -> Vec<Surface> {
            let stack = stack();
            super::regions(source, surfaces, |surface| {
                List::new(Language::Go, stack.markup(surface))
            })
            .into_iter()
            .map(|region| region.surface)
            .collect()
        };
        assert_eq!(read(&[]), []);
        assert_eq!(read(&[Doc]), [Doc]);
        assert_eq!(read(&[Plain]), [Plain]);
        assert_eq!(read(&BOTH), [Doc, Plain]);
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

    const FRAGMENTS: [&str; 36] = [
        "//", "// ", "/*", "*/", " ", "\t", "\n", "\n", "\n", "\r\n", "\r", "a", "é", "\"", "'",
        "`", "\\", "(", ")", "{", "}", "[", "]", ",", ";", "=", "+", "++", "1", "import", "\"C\"",
        "func", "struct", "type", "//go:x", "package",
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
            let found = texts(&source);
            let comments = comments(&source);
            assert!(
                comments
                    .windows(2)
                    .all(|pair| pair[0].range.end <= pair[1].range.start),
                "{source:?}"
            );
            assert!(found.len() <= comments.len(), "{source:?}");
            let _ = stack().document(&source);
        }
    }
}
