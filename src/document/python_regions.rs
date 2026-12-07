//! Reads the comments and docstrings of a Python file as regions of prose.
//!
//! The scanner in `python` finds them. It never fails, so a file that is not valid Python is still
//! read. A `#` inside a string, an f-string's fields included, is part of the value and no comment.
//!
//! The `#` comments are of the comment surface. They are grouped as
//! `region_build::hash_comment_regions` groups them, as `toml_regions` documents: a run of
//! whole-line comments at one column is one region, a comment after code is a region of its own,
//! and the `#` and the least indent are stripped. The `#!` line that opens a script and the
//! encoding line, a comment on one of the first two lines that holds `coding:` or `coding=`, are
//! read by the system and the interpreter and not by people, so they are not read.
//!
//! The docstrings are of the doc comment surface: each string that is a statement of its own, such
//! as the first statement of a module, a class or a function, is a region, trimmed as PEP 257
//! trims one. Both surfaces are read as plain text: a docstring is reStructuredText or a habit of
//! it more often than Markdown.
//!
//! A lone CR ends a line, as an LF does: `read` scans a copy with each one made an LF, and the
//! document stays on the bytes of the file.

use super::python::scan;
use super::region::{Region, Surface};
use super::region_build::{hash_comment_regions, line_start, string_region, whole_line};
use super::skip::List;
use super::{Document, Language, Stack, text_start};

/// Reads `source` into the first layer: one region block for each comment, or run of comments,
/// and each docstring, of a surface in `surfaces`.
pub(super) fn read<'a>(stack: &Stack, surfaces: &[Surface], source: &'a str) -> Document<'a> {
    let skip = |surface| List::new(Language::Python, stack.markup(surface));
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
    let found = scan(source);
    let mut regions = Vec::new();
    if surfaces.contains(&Surface::Comment) {
        let comments: Vec<_> = found
            .comments
            .into_iter()
            .filter(|comment| !for_the_machine(source, comment.start))
            .collect();
        regions.extend(hash_comment_regions(
            source,
            &comments,
            skip(Surface::Comment),
        ));
    }
    if surfaces.contains(&Surface::DocComment) {
        let skip = skip(Surface::DocComment);
        regions.extend(found.docstrings.into_iter().filter_map(|docstring| {
            string_region(
                source,
                Surface::DocComment,
                docstring.range,
                docstring.open,
                docstring.close,
                skip,
            )
        }));
    }
    regions.sort_by_key(|region| region.outer.start);
    regions
}

/// Whether the comment at `at` is the `#!` line of a script or the encoding line, which the system
/// and the interpreter read.
fn for_the_machine(source: &str, at: usize) -> bool {
    if at == text_start(source) && source[at..].starts_with("#!") {
        return true;
    }
    let line = source[..line_start(source, at)].matches('\n').count();
    let text = &source[at..];
    let text = &text[..text.find('\n').unwrap_or(text.len())];
    line < 2 && whole_line(source, at) && (text.contains("coding:") || text.contains("coding="))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::map::SegmentKind;
    use crate::document::{Edit, Reader, Refusal};
    use Surface::{Comment, DocComment};

    const BOTH: [Surface; 2] = [DocComment, Comment];

    fn stack() -> Stack {
        Stack::new(Reader::Python {
            surfaces: BOTH.to_vec(),
        })
    }

    /// Checks a region of `source`: `encode` writes it as the file holds it, its map tiles its
    /// text, and each verbatim stretch is the file's bytes.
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
    }

    /// The surface and text of every region of `source`, after checking each one.
    fn texts(source: &str) -> Vec<(Surface, String)> {
        let stack = stack();
        let found = super::regions(source, &BOTH, |surface| {
            List::new(Language::Python, stack.markup(surface))
        });
        for region in &found {
            check(source, region);
        }
        assert!(
            found
                .windows(2)
                .all(|pair| pair[0].outer.end <= pair[1].outer.start),
            "{source:?}"
        );
        found
            .into_iter()
            .map(|region| (region.surface, region.inner))
            .collect()
    }

    fn doc(text: &str) -> (Surface, String) {
        (DocComment, text.to_string())
    }

    fn plain(text: &str) -> (Surface, String) {
        (Comment, text.to_string())
    }

    #[test]
    fn comments_are_grouped_as_toml_comments_are() {
        assert_eq!(texts("# a\n# b\n"), [plain("a\nb")]);
        assert_eq!(texts("# a\n\n# b\n"), [plain("a"), plain("b")]);
        assert_eq!(texts("x = 1  # a\n# b\n"), [plain("a"), plain("b")]);
        assert_eq!(texts("def f():\n    # a\n    # b\n"), [plain("a\nb")]);
    }

    #[test]
    fn a_docstring_is_trimmed_as_pep_257_trims_it() {
        assert_eq!(texts("\"\"\"One line.\"\"\"\n"), [doc("One line.")]);
        assert_eq!(texts("'''  Spaced.  '''\n"), [doc("Spaced.")]);
        let source = concat!(
            "def f():\n",
            "    \"\"\"Summary.\n",
            "\n",
            "    More text,\n",
            "      indented.\n",
            "    \"\"\"\n",
        );
        assert_eq!(texts(source), [doc("Summary.\n\nMore text,\n  indented.")]);
        let source = "class A:\n    \"\"\"\n    Summary.\n    \"\"\"\n";
        assert_eq!(texts(source), [doc("Summary.")]);
        assert_eq!(texts("r'''a\\b'''\n"), [doc("a\\b")]);
        assert_eq!(texts("\"\"\"a\r\n  b\r\n\"\"\"\r\n"), [doc("a\nb")]);
    }

    #[test]
    fn an_empty_docstring_is_no_region() {
        assert_eq!(texts("\"\"\"\"\"\"\n''\n'''  \n  '''\n"), []);
    }

    #[test]
    fn comments_and_docstrings_are_in_the_order_of_the_file() {
        let source = "# a\n\"\"\"Doc.\"\"\"  # b\nx = 1\n'More.'\n";
        assert_eq!(
            texts(source),
            [plain("a"), doc("Doc."), plain("b"), doc("More.")]
        );
    }

    #[test]
    fn the_script_line_and_the_encoding_line_are_not_read() {
        let source = "#!/usr/bin/env python3\n# -*- coding: utf-8 -*-\n# Real.\n";
        assert_eq!(texts(source), [plain("Real.")]);
        assert_eq!(texts("# coding=latin-1\n"), []);
        assert_eq!(texts("\u{feff}#!/bin/python\n# a\n"), [plain("a")]);
        // On the third line, or after code, it is prose.
        assert_eq!(
            texts("# a\n\n# on coding: style\n"),
            [plain("a"), plain("on coding: style")]
        );
        assert_eq!(texts("x = 1  # coding: here\n"), [plain("coding: here")]);
        assert_eq!(texts("x = 1\n#!a\n"), [plain("!a")]);
    }

    #[test]
    fn tool_directives_are_not_prose() {
        assert_eq!(texts("import os  # noqa: F401\n"), []);
        assert_eq!(texts("x = f()  # type: ignore[attr]\n"), []);
        assert_eq!(texts("# pylint: disable=invalid-name\n"), []);
        assert_eq!(texts("# fmt: off\n"), []);
        assert_eq!(texts("if x:  # pragma: no cover\n"), []);
    }

    #[test]
    fn a_doctest_prompt_is_not_prose() {
        let source = "\"\"\"Add.\n\n>>> add(1, 2)\n\"\"\"\n";
        assert_eq!(texts(source), [doc("Add.\n\n")]);
    }

    #[test]
    fn the_surfaces_decide_what_is_read() {
        let source = "\"\"\"Doc.\"\"\"\n# a\n";
        let only = |surfaces: &[Surface]| {
            let stack = stack();
            super::regions(source, surfaces, |surface| {
                List::new(Language::Python, stack.markup(surface))
            })
            .into_iter()
            .map(|region| region.inner)
            .collect::<Vec<_>>()
        };
        assert_eq!(only(&[Comment]), ["a"]);
        assert_eq!(only(&[DocComment]), ["Doc."]);
        assert!(only(&[]).is_empty());
    }

    #[test]
    fn a_quote_written_next_to_the_closing_quotes_is_refused_when_the_file_is_read_again() {
        let source = "\"\"\"Say \u{201c}hi\u{201d}\"\"\"\n";
        let document = stack().document(source);
        let edit = |text: &str| {
            let at = source.find(text).unwrap();
            Edit {
                range: at..at + text.len(),
                replacement: "\"".to_string(),
            }
        };

        let applied = document
            .apply(&[edit("\u{201c}"), edit("\u{201d}")])
            .unwrap();

        assert_eq!(applied.refused, [None, Some(Refusal::Structure)]);
        assert_eq!(applied.text, "\"\"\"Say \"hi\u{201d}\"\"\"\n");
    }

    #[test]
    fn a_lone_cr_ends_a_line() {
        let read = |source: &str| -> Vec<String> {
            stack()
                .read(source)
                .regions
                .into_iter()
                .map(|region| region.inner)
                .collect()
        };
        let lf = "# a\n# b\n\"\"\"c\n  d\n\"\"\"\n";
        for source in [lf.replace('\n', "\r"), lf.replace('\n', "\r\n")] {
            assert_eq!(read(&source), read(lf), "{source:?}");
        }
        assert_eq!(read(lf), ["a\nb", "c\nd"]);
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

    const FRAGMENTS: [&str; 26] = [
        "#", "# ", " ", "  ", "\t", "\n", "\n", "\r\n", "\r", "a", "é", "\u{a0}", ":", "'", "\"",
        "'''", "\"\"\"", "r", "f", "{", "}", "\\", "def f():", "class A:", "    ", ">>> ",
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
            let scanned = crate::document::lone_returns_as_newlines(&source);
            let _ = texts(scanned.as_deref().unwrap_or(&source));
            let _ = stack().document(&source);
        }
    }
}
