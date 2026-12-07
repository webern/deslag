//! Finds the comments of a Go file, and what each one is to the tools that ship with Go.
//!
//! The scanner never fails and never panics: a file that does not compile, such as a template, is
//! still read for its comments. It knows the tokens that can hide a `//` or a `/*`: an interpreted
//! string `"..."` and a rune `'...'`, which stop at their line's end when not closed, and a raw
//! string, which runs to its backquote over any number of lines. Go does not splice lines, so a
//! `\` at the end of a `//` comment does not carry it on. A lone CR is not a line end here: the
//! caller makes each one an LF first.
//!
//! A comment is one of four [`Kind`]s:
//!
//! - A doc comment is the comment group that `go/parser` makes the `Doc` of a declaration, and
//!   `go doc` shows: the group that ends on the line before the package clause, a top-level
//!   declaration, a spec in a parenthesized `import`, `const`, `var` or `type` group, or a field or
//!   method of a struct or interface declared there. A group is the comments on the lines of a run,
//!   each starting at most one line after the one before ended, none starting on the line of the
//!   token before it. A comment inside a function is never a doc comment.
//! - A cgo preamble is the doc comment of an `import "C"`: C code, which cgo compiles.
//! - A directive is a comment for a tool: what `go/ast` takes out of a doc comment's text, `//`
//!   then with no space `line `, `extern `, `export ` or a word of `a-z` and `0-9`, a `:` and one
//!   more of those, as in `//go:build` and `//nolint:errcheck`; a `/*line` comment; and the older
//!   `// +build` and a bare `//nolint`.
//! - Any other comment is a plain one.

use std::ops::Range;

/// The byte order mark, which is not text.
const BOM: &[u8] = "\u{feff}".as_bytes();

/// One comment of a Go file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Comment {
    /// Its bytes: from the `//` to the end of its line, not counting the CR of a CRLF, or from the
    /// `/*` to the `*/` or the end of the file.
    pub(super) range: Range<usize>,
    /// Whether it is `/* */` and not `//`.
    pub(super) block: bool,
    /// Whether its `*/` was found: always true for a `//` comment.
    pub(super) terminated: bool,
    /// What it is to Go's tools.
    pub(super) kind: Kind,
}

/// What a [`Comment`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The doc comment of a declaration, a spec or a field.
    Doc,
    /// Any other comment that is prose.
    Plain,
    /// The doc comment of an `import "C"`, which holds C code.
    Preamble,
    /// A line for a tool, such as `//go:build`.
    Directive,
}

/// The comments of `source`, a whole Go file, in the order of the file.
pub(super) fn comments(source: &str) -> Vec<Comment> {
    let items = lex(source.as_bytes());
    let mut kinds = vec![Kind::Plain; items.len()];
    classify(source.as_bytes(), &items, &mut kinds);
    items
        .iter()
        .zip(kinds)
        .filter_map(|(item, kind)| {
            let Token::Comment { block, terminated } = item.token else {
                return None;
            };
            let range = item.range.clone();
            let kind = if is_directive(&source.as_bytes()[range.clone()]) {
                Kind::Directive
            } else {
                kind
            };
            Some(Comment {
                range,
                block,
                terminated,
                kind,
            })
        })
        .collect()
}

/// A token, or a comment, with where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    range: Range<usize>,
    /// The line it starts on, from 0.
    line: usize,
    /// The line it ends on: the line it starts on but for a block comment or a raw string.
    end_line: usize,
    token: Token,
}

/// What an [`Item`] is. Only what the classifier needs is told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Comment {
        block: bool,
        terminated: bool,
    },
    /// A name or a keyword.
    Word,
    /// An interpreted or a raw string.
    Str,
    /// `(`, `[` or `{`.
    Open(u8),
    /// `)`, `]` or `}`.
    Close,
    /// A number or a rune.
    Literal,
    /// `++` or `--`.
    Step,
    /// `;`.
    Semicolon,
    /// Any other operator or punctuation.
    Other,
}

/// The tokens and comments of `bytes`.
fn lex(bytes: &[u8]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut line = 0;
    let mut at = if bytes.starts_with(BOM) { BOM.len() } else { 0 };
    while let Some(&byte) = bytes.get(at) {
        let start = at;
        let start_line = line;
        let token = match byte {
            b'\n' => {
                line += 1;
                at += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | 0x0c | 0x0b => {
                at += 1;
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = line_end(bytes, at);
                Token::Comment {
                    block: false,
                    terminated: true,
                }
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                let close = find(bytes, at + 2, b"*/");
                at = close.map_or(bytes.len(), |close| close + 2);
                Token::Comment {
                    block: true,
                    terminated: close.is_some(),
                }
            }
            b'"' | b'\'' => {
                at = quoted(bytes, at, byte);
                if byte == b'"' {
                    Token::Str
                } else {
                    Token::Literal
                }
            }
            b'`' => {
                at = find(bytes, at + 1, b"`").map_or(bytes.len(), |close| close + 1);
                Token::Str
            }
            b'(' | b'[' | b'{' => {
                at += 1;
                Token::Open(byte)
            }
            b')' | b']' | b'}' => {
                at += 1;
                Token::Close
            }
            _ if is_word(byte) => {
                at += 1;
                while bytes
                    .get(at)
                    .is_some_and(|&b| is_word(b) || b.is_ascii_digit())
                {
                    at += 1;
                }
                Token::Word
            }
            _ if byte.is_ascii_digit()
                || byte == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) =>
            {
                at = number(bytes, at);
                Token::Literal
            }
            b'+' | b'-' if bytes.get(at + 1) == Some(&byte) => {
                at += 2;
                Token::Step
            }
            b';' => {
                at += 1;
                Token::Semicolon
            }
            _ => {
                at += 1;
                Token::Other
            }
        };
        line += bytes[start..at].iter().filter(|&&b| b == b'\n').count();
        items.push(Item {
            range: start..at,
            line: start_line,
            end_line: line,
            token,
        });
    }
    items
}

/// Whether `byte` may start a name: a letter, `_`, or a byte of a character that is not ASCII,
/// which Go allows when it is a letter. A file that holds another one does not compile, and taking
/// it as part of a name does not change a comment.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

/// Where the line that `at` is on ends: at its LF, or the CR of its CRLF.
fn line_end(bytes: &[u8], at: usize) -> usize {
    let end = find(bytes, at, b"\n").unwrap_or(bytes.len());
    if end > at && bytes[end - 1] == b'\r' {
        end - 1
    } else {
        end
    }
}

/// Where `needle` first is in `bytes` at or after `from`.
fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}

/// The end of the string or rune that opens with `quote` at `at`: after its closing quote, or at
/// its line's end if it is not closed. A backslash escapes the byte after it, but not a line end.
fn quoted(bytes: &[u8], at: usize, quote: u8) -> usize {
    let mut i = at + 1;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'\n' => return line_end(bytes, i),
            b'\\' if bytes.get(i + 1).is_some_and(|&b| b != b'\n') => i += 2,
            _ if byte == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The end of the number that starts at `at`: its digits, letters, `_` and `.`, and a sign after an
/// exponent's `e` or `p`. It may take an operator too, as in `0xe+1`, which does not change a
/// comment: the number and the operand after it both end a statement at the end of a line.
fn number(bytes: &[u8], at: usize) -> usize {
    let mut i = at;
    while let Some(&byte) = bytes.get(i) {
        let sign = matches!(byte, b'+' | b'-') && matches!(bytes[i - 1], b'e' | b'E' | b'p' | b'P');
        if !(byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' || sign) {
            break;
        }
        i += 1;
    }
    i
}

/// Whether the comment `text` is a line for a tool, as the module doc says.
fn is_directive(text: &[u8]) -> bool {
    if text.starts_with(b"/*") {
        return text.starts_with(b"/*line ");
    }
    let Some(rest) = text.strip_prefix(b"//") else {
        return false;
    };
    if [b"line ".as_slice(), b"extern ", b"export "]
        .iter()
        .any(|prefix| rest.starts_with(prefix))
    {
        return true;
    }
    // `go/ast`: a word of `a-z` and `0-9`, a `:`, and one more such byte.
    let tool = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if let Some(colon) = rest.iter().position(|&b| b == b':')
        && colon > 0
        && rest[..colon].iter().all(tool)
        && rest.get(colon + 1).is_some_and(tool)
    {
        return true;
    }
    let ends_word = |rest: &[u8]| rest.first().is_none_or(|b| matches!(b, b' ' | b'\t'));
    let trimmed = rest.trim_ascii_start();
    trimmed.strip_prefix(b"+build").is_some_and(ends_word)
        || rest.strip_prefix(b"nolint").is_some_and(ends_word)
}

/// What the brackets around a token are, for the doc comments of what they hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bracket {
    /// The `(` of a declaration group; `true` for an `import` one.
    Group { import: bool },
    /// The `{` of a struct or interface type.
    Fields,
    /// Any other bracket, such as a function's body or its parameters.
    Other,
}

/// Sets `kinds[i]` for each comment of `items`, the items of `bytes`, that is a doc comment or a
/// cgo preamble. The rest stay [`Kind::Plain`].
fn classify(bytes: &[u8], items: &[Item], kinds: &mut [Kind]) {
    let text = |at: usize| &bytes[items[at].range.clone()];
    let mut brackets: Vec<Bracket> = Vec::new();
    // The last token that is not a comment, and where the comments after it start.
    let mut before: Option<usize> = None;
    let mut since = 0;
    for (at, item) in items.iter().enumerate() {
        if matches!(item.token, Token::Comment { .. }) {
            continue;
        }
        let comments = since..at;
        since = at + 1;
        // Every bracket around the token is a group or a struct or interface type, the token does
        // not close one, and it starts a statement: it starts a declaration, a spec or a field.
        let starts = before.is_none_or(|before| {
            let before = &items[before];
            match before.token {
                Token::Open(_) | Token::Semicolon => true,
                _ => before.end_line < item.line && ends_statement(bytes, before),
            }
        });
        let declares = starts && !brackets.contains(&Bracket::Other) && item.token != Token::Close;
        if declares && let Some(group) = lead(items, before, comments) {
            let import_group = brackets.last() == Some(&Bracket::Group { import: true });
            kinds[group].fill(if preamble(bytes, items, at, import_group) {
                Kind::Preamble
            } else {
                Kind::Doc
            });
        }
        match item.token {
            Token::Open(open) => {
                let keyword = before
                    .filter(|&before| items[before].token == Token::Word)
                    .map(text)
                    .unwrap_or_default();
                brackets.push(match (open, keyword) {
                    (b'(', b"import") => Bracket::Group { import: true },
                    (b'(', b"const" | b"var" | b"type") => Bracket::Group { import: false },
                    (b'{', b"struct" | b"interface") => Bracket::Fields,
                    _ => Bracket::Other,
                });
            }
            Token::Close => {
                brackets.pop();
            }
            _ => {}
        }
        before = Some(at);
    }
}

/// Whether Go puts a semicolon after `item` when its line ends there: after a name, a literal,
/// `break`, `continue`, `fallthrough`, `return`, `++`, `--` and a closing bracket. A token after
/// one that does not end a statement goes on with it, as an operand after `||` or a name after `,`.
fn ends_statement(bytes: &[u8], item: &Item) -> bool {
    /// The keywords after which Go does not put a semicolon.
    const GOES_ON: &[&[u8]] = &[
        b"case",
        b"chan",
        b"const",
        b"default",
        b"defer",
        b"else",
        b"for",
        b"func",
        b"go",
        b"goto",
        b"if",
        b"import",
        b"interface",
        b"map",
        b"package",
        b"range",
        b"select",
        b"struct",
        b"switch",
        b"type",
        b"var",
    ];
    match item.token {
        Token::Word => !GOES_ON.contains(&&bytes[item.range.clone()]),
        Token::Str | Token::Literal | Token::Step | Token::Close => true,
        Token::Comment { .. } | Token::Open(_) | Token::Semicolon | Token::Other => false,
    }
}

/// The comments of `comments` that are the lead comment of the token after them, as `go/parser`
/// finds it. The comments that start on the line where the token `before` ends, and each that
/// starts on the line where the last of them ended, are its line comment. The rest fall into
/// groups, each comment starting at most one line after the one before it ended. The last group
/// is the lead comment if it ends on the line before the token.
fn lead(items: &[Item], before: Option<usize>, comments: Range<usize>) -> Option<Range<usize>> {
    let after = items.get(comments.end)?;
    let mut start = comments.start;
    if let Some(before) = before
        && start < comments.end
        && items[start].line == items[before].end_line
    {
        let mut end = items[start].end_line;
        start += 1;
        while start < comments.end && items[start].line <= end {
            end = items[start].end_line;
            start += 1;
        }
    }
    if start == comments.end {
        return None;
    }
    let mut first = comments.end - 1;
    while first > start && items[first].line <= items[first - 1].end_line + 1 {
        first -= 1;
    }
    (items[comments.end - 1].end_line + 1 == after.line).then_some(first..comments.end)
}

/// Whether the token at `at` is an `import "C"`: the word `import` and the path `"C"`, alone or in
/// parentheses, or the path `"C"` in an import group, which `import_group` says it is in.
fn preamble(bytes: &[u8], items: &[Item], at: usize, import_group: bool) -> bool {
    let tokens: Vec<&[u8]> = items[at..]
        .iter()
        .filter(|item| !matches!(item.token, Token::Comment { .. }))
        .take(4)
        .map(|item| &bytes[item.range.clone()])
        .collect();
    match tokens.as_slice() {
        [b"\"C\"", ..] => import_group,
        [b"import", b"\"C\"", ..] | [b"import", b"(", b"\"C\"", b")"] => true,
        _ => false,
    }
}
