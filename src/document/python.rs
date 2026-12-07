//! Finds the `#` comments and the docstrings of a Python file.
//!
//! The scanner never fails and never panics: a file that is not valid Python, such as one with an
//! unclosed bracket, is still read for its comments. It reads the tokens that decide what is a
//! comment and what is a string, and skips the rest a character at a time:
//!
//! - A string is a quote, one or three of `'` or `"`, after a prefix of the letters `r`, `u`, `b`,
//!   `f` and `t` in any case. A backslash escapes the byte after it, in a raw string too, where it
//!   stays in the value but still keeps a quote from closing the string. A string in one quote
//!   that meets the end of its line ends there, as Python's tokenizer stops there.
//! - The replacement fields of an f-string or a t-string are code: the `{`, not `{{`, opens one,
//!   and it may hold strings, brackets and fields of its own, as Python 3.12 reads them. After its
//!   `:` comes the format spec, which is text again but for its own fields.
//! - A `#` outside a string is a comment, to the end of its line.
//! - A docstring is a string that is a statement of its own: the first token of a logical line, or
//!   the first after the `:` of a `def` or `class` line, followed by the end of the line, a `;` or
//!   a comment. That holds the docstring of a module, a class and a function, the string after an
//!   attribute that Sphinx reads as its doc, and a string written as a block comment. A bytes
//!   string, an f-string and a t-string are not docstrings to Python, and are not read.
//!
//! A logical line ends at a line break outside brackets that no backslash escapes.

use std::ops::Range;

/// The byte order mark, which is not text.
const BOM: &[u8] = "\u{feff}".as_bytes();

/// A docstring: the string token, and the bytes of its opener and its closer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Docstring {
    /// From the first byte of its prefix to the last of its closing quotes.
    pub(super) range: Range<usize>,
    /// The bytes of the prefix and the opening quotes.
    pub(super) open: usize,
    /// The bytes of the closing quotes.
    pub(super) close: usize,
}

/// What [`scan`] finds, each in the order of the file.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// The byte range of each `#` comment, from the `#` to the end of its line, not counting the
    /// `\r` of a CRLF.
    pub(super) comments: Vec<Range<usize>>,
    /// The docstrings.
    pub(super) docstrings: Vec<Docstring>,
}

/// The comments and docstrings of `source`. A lone CR is not a line end here: the caller makes
/// each one an LF first.
pub(super) fn scan(source: &str) -> Found {
    let mut scan = Scan {
        bytes: source.as_bytes(),
        found: Found::default(),
        depth: 0,
        statement: true,
        header: Header::Other,
        pending: None,
    };
    let start = if scan.bytes.starts_with(BOM) {
        BOM.len()
    } else {
        0
    };
    scan.run(start);
    scan.found
}

/// The first word of a logical line, which decides whether a `:` at the top of the line opens a
/// body whose first statement can be a docstring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Header {
    /// `def`, `class` or `async`.
    Definition,
    /// Any other, or none yet.
    Other,
}

struct Scan<'a> {
    bytes: &'a [u8],
    found: Found,
    /// How many brackets are open.
    depth: usize,
    /// Whether the next token starts a statement.
    statement: bool,
    /// The first word of the logical line.
    header: Header,
    /// A string that started a statement, kept if the statement ends with it.
    pending: Option<Docstring>,
}

/// How a string is written.
#[derive(Debug, Clone, Copy)]
struct Quote {
    /// `'` or `"`.
    byte: u8,
    /// Whether it is three of them.
    triple: bool,
    /// Whether `{` opens a replacement field: an f-string or a t-string.
    fields: bool,
}

impl Scan<'_> {
    fn run(&mut self, mut at: usize) {
        let len = self.bytes.len();
        while at < len {
            let byte = self.bytes[at];
            match byte {
                b' ' | b'\t' | b'\x0c' | b'\r' => at += 1,
                b'\\' => {
                    // A backslash before a line break joins the lines; any other is a stray.
                    at += 1;
                    if self.bytes[at..].starts_with(b"\r\n") {
                        at += 2;
                    } else if self.bytes.get(at) == Some(&b'\n') {
                        at += 1;
                    } else {
                        self.token();
                    }
                }
                b'\n' => {
                    if self.depth == 0 {
                        self.end_of_statement();
                    }
                    at += 1;
                }
                b'#' => {
                    let end = line_end(self.bytes, at);
                    self.found.comments.push(at..end);
                    at = end;
                }
                b'\'' | b'"' => at = self.string(at, at),
                b'(' | b'[' | b'{' => {
                    self.token();
                    self.depth += 1;
                    at += 1;
                }
                b')' | b']' | b'}' => {
                    self.token();
                    self.depth = self.depth.saturating_sub(1);
                    at += 1;
                }
                b';' if self.depth == 0 => {
                    self.end_of_statement();
                    at += 1;
                }
                b':' if self.depth == 0 && self.header == Header::Definition => {
                    // The body of a definition may start on this line.
                    self.pending = None;
                    self.statement = true;
                    self.header = Header::Other;
                    at += 1;
                }
                _ if is_word(byte) => {
                    let end = at + self.bytes[at..].iter().take_while(|&&b| is_word(b)).count();
                    if matches!(self.bytes.get(end), Some(b'\'' | b'"'))
                        && prefix(&self.bytes[at..end]).is_some()
                    {
                        at = self.string(at, end);
                    } else {
                        if self.statement {
                            self.header = match &self.bytes[at..end] {
                                b"def" | b"class" | b"async" => Header::Definition,
                                _ => Header::Other,
                            };
                        }
                        self.token();
                        at = end;
                    }
                }
                _ => {
                    self.token();
                    at += 1;
                }
            }
        }
        self.end_of_statement();
    }

    /// A token that is not a string: a statement that holds one is not a docstring.
    fn token(&mut self) {
        self.pending = None;
        self.statement = false;
    }

    /// The end of a statement, which keeps a docstring that is all of it.
    fn end_of_statement(&mut self) {
        if let Some(docstring) = self.pending.take() {
            self.found.docstrings.push(docstring);
        }
        self.statement = true;
        self.header = Header::Other;
    }

    /// Reads the string whose prefix starts at `start` and whose quote is at `quote`, and returns
    /// where it ends.
    fn string(&mut self, start: usize, quote: usize) -> usize {
        let letters = prefix(&self.bytes[start..quote]).unwrap_or_default();
        let byte = self.bytes[quote];
        let triple = self.bytes[quote..].starts_with(&[byte; 3]);
        let shape = Quote {
            byte,
            triple,
            fields: letters.fields,
        };
        let open = quote - start + if triple { 3 } else { 1 };
        let (end, closed) = self.body(start + open, shape);
        let docstring = self.statement && !letters.bytes && !letters.fields && closed;
        self.token();
        if docstring {
            self.pending = Some(Docstring {
                range: start..end,
                open,
                close: if triple { 3 } else { 1 },
            });
        }
        end
    }

    /// Reads the body of a string from `at` to past its closing quotes, and returns that end and
    /// whether the quotes were there. A string in one quote ends unclosed before a line break, and
    /// any string at the end of the file.
    fn body(&mut self, mut at: usize, quote: Quote) -> (usize, bool) {
        let len = self.bytes.len();
        while at < len {
            match self.bytes[at] {
                b'\\' => {
                    // The escaped byte is skipped, a line break too; a CRLF is two bytes.
                    at += 1;
                    if self.bytes[at..].starts_with(b"\r\n") {
                        at += 2;
                    } else {
                        at += 1;
                    }
                }
                b'\n' if !quote.triple => return (at, false),
                byte if byte == quote.byte => {
                    if !quote.triple {
                        return (at + 1, true);
                    }
                    if self.bytes[at..].starts_with(&[byte; 3]) {
                        return (at + 3, true);
                    }
                    at += 1;
                }
                b'{' if quote.fields => {
                    if self.bytes.get(at + 1) == Some(&b'{') {
                        at += 2;
                    } else {
                        match self.field(at + 1, quote) {
                            Field::Closed(end) => at = end,
                            Field::Ended(end, closed) => return (end, closed),
                        }
                    }
                }
                _ => at += 1,
            }
        }
        (len, false)
    }

    /// Reads a replacement field from `at`, past its `{`, to past its `}`. A field that meets the
    /// end of its string, which no valid one does, ends the string there.
    fn field(&mut self, mut at: usize, quote: Quote) -> Field {
        let len = self.bytes.len();
        let mut depth = 0usize;
        while at < len {
            let byte = self.bytes[at];
            match byte {
                b'\n' if !quote.triple => return Field::Ended(at, false),
                // Python 3.12 nests a string in a field in any quote, the outer one's too.
                b'\'' | b'"' => at = self.inner_string(at, at),
                b'#' => at = line_end(self.bytes, at),
                b'(' | b'[' | b'{' => {
                    depth += 1;
                    at += 1;
                }
                b')' | b']' => {
                    depth = depth.saturating_sub(1);
                    at += 1;
                }
                b'}' if depth == 0 => return Field::Closed(at + 1),
                b'}' => {
                    depth -= 1;
                    at += 1;
                }
                b':' if depth == 0 => return self.spec(at + 1, quote),
                _ if is_word(byte) => {
                    let end = at + self.bytes[at..].iter().take_while(|&&b| is_word(b)).count();
                    if matches!(self.bytes.get(end), Some(b'\'' | b'"'))
                        && prefix(&self.bytes[at..end]).is_some()
                    {
                        at = self.inner_string(at, end);
                    } else {
                        at = end;
                    }
                }
                _ => at += 1,
            }
        }
        Field::Ended(len, false)
    }

    /// Reads a string inside a field, from its prefix at `start` and its quote at `quote`, and
    /// returns where it ends. It is no docstring.
    fn inner_string(&mut self, start: usize, quote: usize) -> usize {
        let letters = prefix(&self.bytes[start..quote]).unwrap_or_default();
        let byte = self.bytes[quote];
        let triple = self.bytes[quote..].starts_with(&[byte; 3]);
        let shape = Quote {
            byte,
            triple,
            fields: letters.fields,
        };
        let open = quote + if triple { 3 } else { 1 };
        self.body(open, shape).0
    }

    /// Reads a format spec from `at`, past its `:`, to past the `}` of its field. It is text but
    /// for the fields it holds.
    fn spec(&mut self, mut at: usize, quote: Quote) -> Field {
        let len = self.bytes.len();
        while at < len {
            let byte = self.bytes[at];
            match byte {
                b'\n' if !quote.triple => return Field::Ended(at, false),
                b'}' => return Field::Closed(at + 1),
                b'{' => match self.field(at + 1, quote) {
                    Field::Closed(end) => at = end,
                    ended @ Field::Ended(..) => return ended,
                },
                _ if byte == quote.byte
                    && (!quote.triple || self.bytes[at..].starts_with(&[byte; 3])) =>
                {
                    let end = at + if quote.triple { 3 } else { 1 };
                    return Field::Ended(end, true);
                }
                _ => at += 1,
            }
        }
        Field::Ended(len, false)
    }
}

/// How a replacement field ended.
#[derive(Debug, Clone, Copy)]
enum Field {
    /// At its `}`: the end is past it, and the string goes on.
    Closed(usize),
    /// At the end of its string, past the closing quotes if they were there.
    Ended(usize, bool),
}

/// What a string's prefix says about it.
#[derive(Debug, Clone, Copy, Default)]
struct Letters {
    bytes: bool,
    fields: bool,
}

/// What the prefix `word` says about its string, or `None` if it is not a prefix. A prefix is up
/// to two letters of `r`, `u`, `b`, `f` and `t` in any case: `r` goes with any of the others but
/// `u`, and `u` stands alone.
fn prefix(word: &[u8]) -> Option<Letters> {
    let lower = word.to_ascii_lowercase();
    let letters = Letters {
        bytes: lower.contains(&b'b'),
        fields: lower.contains(&b'f') || lower.contains(&b't'),
    };
    match lower.as_slice() {
        b"r" | b"u" | b"b" | b"f" | b"t" => Some(letters),
        b"br" | b"rb" | b"fr" | b"rf" | b"tr" | b"rt" => Some(letters),
        _ => None,
    }
}

/// Whether `byte` is part of a name or a number. A byte past ASCII is part of a name.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Where the line holding `at` ends: at its LF, or at the CR of a CRLF.
fn line_end(bytes: &[u8], at: usize) -> usize {
    let end = bytes[at..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |end| at + end);
    if end > at && bytes[end - 1] == b'\r' {
        end - 1
    } else {
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of each comment and docstring of `source`.
    fn found(source: &str) -> (Vec<&str>, Vec<&str>) {
        let Found {
            comments,
            docstrings,
        } = scan(source);
        let comments = comments.into_iter().map(|range| &source[range]).collect();
        let docstrings = docstrings
            .into_iter()
            .map(|docstring| &source[docstring.range])
            .collect();
        (comments, docstrings)
    }

    fn comments(source: &str) -> Vec<&str> {
        found(source).0
    }

    fn docstrings(source: &str) -> Vec<&str> {
        found(source).1
    }

    #[test]
    fn a_hash_outside_a_string_is_a_comment_to_the_end_of_its_line() {
        assert_eq!(comments("# a\nx = 1  # b\r\n"), ["# a", "# b"]);
        assert_eq!(comments("x = (1,  # a\n  2)  # b\n"), ["# a", "# b"]);
        assert_eq!(comments("\u{feff}# a"), ["# a"]);
    }

    #[test]
    fn a_hash_in_a_string_is_no_comment() {
        for source in [
            "x = '# a'\n",
            "x = \"# a\"\n",
            "x = '''\n# a\n'''\n",
            "x = \"\"\"\n# a\n\"\"\"\n",
            "x = 'it\\'s # a'\n",
            "x = r'\\' # a'\n",
            "x = b'# a'\n",
            "x = f'{y} # a'\n",
            "x = f'{y!r:#x} # a'\n",
            "x = f'{\"#\"} # a'\n",
            "x = f'{y[\"k\"]} # a'\n",
            "x = rb\"# a\"\n",
            "x = '\\\n# a'\n",
        ] {
            assert_eq!(comments(source), Vec::<&str>::new(), "{source:?}");
            assert_eq!(comments(&format!("{source}# b\n")), ["# b"], "{source:?}");
        }
    }

    #[test]
    fn a_string_in_one_quote_ends_at_its_line() {
        assert_eq!(comments("x = 'open\n# a\n"), ["# a"]);
        assert_eq!(comments("x = f'{open\n# a\n"), ["# a"]);
        assert_eq!(comments("x = f'{y:open\n# a\n"), ["# a"]);
    }

    #[test]
    fn a_word_that_is_no_prefix_is_a_name() {
        assert_eq!(comments("x = ur'a' # a\n"), ["# a"]);
        assert_eq!(comments("print('a') # a\n"), ["# a"]);
    }

    #[test]
    fn the_first_string_of_a_module_class_or_function_is_a_docstring() {
        let source = concat!(
            "\"\"\"Module.\"\"\"\n",
            "class A:\n",
            "    '''Class.'''\n",
            "    def f(self):\n",
            "        r\"\"\"Function.\"\"\"\n",
            "        return 1\n",
            "async def g(): \"G.\"\n",
        );
        assert_eq!(
            docstrings(source),
            [
                "\"\"\"Module.\"\"\"",
                "'''Class.'''",
                "r\"\"\"Function.\"\"\"",
                "\"G.\""
            ]
        );
    }

    #[test]
    fn a_string_statement_is_a_docstring_and_one_in_an_expression_is_not() {
        assert_eq!(
            docstrings("x = 1\n\"\"\"Of x.\"\"\"\n"),
            ["\"\"\"Of x.\"\"\""]
        );
        assert_eq!(docstrings("'a'; 'b'\n"), ["'a'", "'b'"]);
        assert_eq!(docstrings("'a'  # c\n"), ["'a'"]);
        assert_eq!(docstrings("U'a'\n"), ["U'a'"]);
        for source in [
            "x = 'a'\n",
            "'a'.join(b)\n",
            "'a' 'b'\n",
            "'a' \\\n  'b'\n",
            "f('a')\n",
            "('a')\n",
            "x: 'int' = 1\n",
            "b'a'\n",
            "f'a'\n",
            "t'a'\n",
            "'open\n",
            "\"\"\"open\n",
            "def f() -> 'A': pass\n",
            "if x: 'a'\n",
        ] {
            assert_eq!(docstrings(source), Vec::<&str>::new(), "{source:?}");
        }
    }

    #[test]
    fn python_3_12_nests_a_string_in_the_quote_of_its_field() {
        assert_eq!(comments("x = f\"{a[\"k\"]} # no\" # yes\n"), ["# yes"]);
        assert_eq!(comments("x = f\"{f\"{1}\"} # no\" # yes\n"), ["# yes"]);
        assert_eq!(comments("x = f\"a{b}\" # yes\n"), ["# yes"]);
        assert_eq!(comments("x = f\"{b}\" + \"#\" # yes\n"), ["# yes"]);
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

    const FRAGMENTS: [&str; 30] = [
        "#", "# ", " ", "\t", "\n", "\n", "\r\n", "\\", "a", "é", ":", ";", "'", "\"", "'''",
        "\"\"\"", "f", "r", "b", "{", "}", "{{", "(", ")", "[", "]", "def ", "class ", "x = ",
        "!r",
    ];

    #[test]
    fn random_sources_scan_to_ranges_in_order() {
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        for _ in 0..20_000 {
            let source: String = (0..random.below(41))
                .map(|_| FRAGMENTS[random.below(FRAGMENTS.len())])
                .collect();
            let Found {
                comments,
                docstrings,
            } = scan(&source);
            for comment in &comments {
                assert_eq!(&source[comment.start..][..1], "#", "{source:?}");
                assert!(!source[comment.clone()].contains('\n'), "{source:?}");
            }
            for docstring in &docstrings {
                let range = &docstring.range;
                assert!(range.start + docstring.open + docstring.close <= range.end);
                assert!(source.is_char_boundary(range.end), "{source:?}");
            }
            let mut all: Vec<Range<usize>> = comments;
            all.extend(docstrings.into_iter().map(|docstring| docstring.range));
            all.sort_by_key(|range| range.start);
            assert!(
                all.windows(2).all(|pair| pair[0].end <= pair[1].start),
                "{source:?}"
            );
        }
    }
}
