//! Finds the `#` comments of a YAML file, and the shell scripts in its `run` blocks.
//!
//! The scanner never fails and never panics: a file that is not valid YAML, such as a template or
//! a file with a tab in its indentation, is still read for its comments. A parser would stop at
//! the first error and drop every comment after it. This one reads a line at a time and carries
//! what a later line needs:
//!
//! - `flow`: how deep it is in `[` and `{`, which a line may leave open.
//! - `quote`: whether it is in a quoted scalar, which may span lines.
//! - `block`: whether it is in a block scalar, a `|` or `>` and the lines indented under it. Its
//!   lines are text to YAML, as is every `#` in them.
//! - `plain`: whether the last line ended in a plain scalar, whose more indented next line is
//!   a continuation of it, so that a quote that starts it does not open a scalar.
//!
//! A `#` is a comment when it is outside a quoted and a block scalar, and starts the line or
//! follows a space or a tab. So `url: a#b` and `"a # b"` hold no comment, and `a: b # c` does. A
//! document marker, `---` or `...` at the start of a line, resets what is open, and a directive,
//! a line that starts with `%`, holds only a trailing comment.
//!
//! A script is a literal block, a `|`, under the plain key `run`, for the shell scanner to read. In
//! a folded block, a `>`, YAML joins the lines, so a `#` would comment out the rest of it.
//!
//! A block that a GitHub workflow runs with something other than a shell is left out. What runs it
//! is the nearest of the `shell` of its step, the `defaults.run.shell` of its job and that of the
//! workflow. So the scan keeps `open`, the block mappings around a line, a [`Mapping`] each, and
//! settles the blocks of one when it closes, since a `shell` may come after its `run`.

use std::ops::Range;

/// The byte order mark, which is not text.
const BOM: &[u8] = "\u{feff}".as_bytes();

/// How the `shell` of a GitHub workflow starts when it names something that is not a shell.
const NOT_SHELLS: [&[u8]; 4] = [b"pwsh", b"powershell", b"cmd", b"python"];

/// What a YAML file holds.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// The byte range of each `#` comment, from the `#` to the end of its line, not counting the
    /// `\r` of a CRLF, in the order of the file.
    pub(super) comments: Vec<Range<usize>>,
    /// The `run` blocks to read as shell, in no set order: each is added when it is settled.
    pub(super) scripts: Vec<Script>,
}

/// A shell script that is a block scalar.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Script {
    /// The byte range of its lines, from the one after the header to the last that is not blank,
    /// without the LF of that one.
    pub(super) lines: Range<usize>,
    /// How many spaces YAML takes off the start of each line.
    pub(super) indent: usize,
}

/// Finds the comments and the scripts of `source`. A lone CR is not a line end here: the caller
/// makes each one an LF first.
pub(super) fn scan(source: &str) -> Found {
    let mut comments = Vec::new();
    let mut scan = Scan::default();
    let mut offset = 0;
    for (number, raw) in source.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw).as_bytes();
        let begin = if number == 0 && line.starts_with(BOM) {
            BOM.len()
        } else {
            0
        };
        if let Some(at) = scan.line(line, begin, offset..offset + raw.len()) {
            comments.push(offset + at..offset + line.len());
        }
        offset += raw.len() + 1;
    }
    scan.close_all();
    let mut scripts = scan.scripts;
    scripts.retain(|script| !script.lines.is_empty());
    Found { comments, scripts }
}

#[derive(Clone, Copy, PartialEq)]
enum Quote {
    Single,
    Double,
}

/// A block scalar, from the line after its header.
#[derive(Clone, Copy)]
struct Block {
    /// The indent of the collection the scalar is in, which its text must be indented past. It is
    /// -1 for a scalar that is not in one, such as the one after `---`.
    parent: isize,
    /// The indent of its text: written in the header, or set by the first line that is not blank.
    content: Option<isize>,
    /// Whether it is the last script of the innermost open mapping.
    script: bool,
}

/// A block mapping that is open.
struct Mapping<'a> {
    /// The column of its keys.
    column: usize,
    /// Its latest key, as the file writes it.
    key: &'a [u8],
    /// Whether what its `shell` names is a shell, if it has one. The `defaults.run.shell` of a
    /// job or a workflow is the `shell` of the mapping that holds the `defaults`.
    shell: Option<bool>,
    /// The scripts in it that no `shell` has settled.
    scripts: Vec<Script>,
}

/// Where a line is, as it goes along.
#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    /// A node may begin here.
    Start,
    /// In a plain scalar.
    Plain,
    /// After a node that is not a plain scalar: a quoted scalar, a collection or an alias.
    After,
}

#[derive(Default)]
struct Scan<'a> {
    flow: usize,
    quote: Option<Quote>,
    block: Option<Block>,
    /// The indent that the next line must exceed to continue the plain scalar the last line ended
    /// in.
    plain: Option<usize>,
    /// The block mappings around the line, the innermost last, each at a greater column than the
    /// one before it.
    open: Vec<Mapping<'a>>,
    /// The scripts that are settled and kept.
    scripts: Vec<Script>,
}

impl<'a> Scan<'a> {
    /// Scans `line`, whose text starts at `begin`, and gives the offset of its comment, if any.
    /// `at` is where the source holds the line, with its CR and without its LF.
    fn line(&mut self, line: &'a [u8], begin: usize, at: Range<usize>) -> Option<usize> {
        let rest = line.get(begin..).unwrap_or_default();
        let blank = rest.iter().all(|&b| is_space(b));
        let indent = rest.iter().take_while(|&&b| b == b' ').count();
        let mut i = begin;
        let mut ctx = Ctx::Start;
        let mut continues = None;
        if indent == 0 && is_marker(rest) {
            self.block = None;
            self.quote = None;
            self.flow = 0;
            self.plain = None;
            self.close_all();
            i = begin + 3;
        } else {
            if let Some(block) = self.block {
                if blank {
                    return None;
                }
                let indent = indent as isize;
                let content = block.content.unwrap_or(indent.max(block.parent + 1));
                if indent >= content {
                    self.block = Some(Block {
                        content: Some(content),
                        ..block
                    });
                    if block.script {
                        self.extend_script(at.end, content.unsigned_abs());
                    }
                    return None;
                }
                self.block = None;
            }
            if self.quote.is_none() {
                if blank {
                    return None;
                }
                if rest.first() == Some(&b'%') && self.flow == 0 {
                    self.plain = None;
                    return (begin + 1..line.len())
                        .find(|&at| line[at] == b'#' && is_space(line[at - 1]));
                }
                if let Some(parent) = self.plain.filter(|&parent| indent > parent) {
                    continues = Some(parent);
                    ctx = Ctx::Plain;
                    i = begin + indent;
                }
            }
        }

        // Where the first node of the line starts, and where its last indicator, for the indent
        // of what is under them.
        let mut first = continues.map(|_| indent);
        let mut indicator = None;
        let mut colon = false;
        // Whether a block collection may start or go on in the line, and what says it does: the
        // column of an indicator before the first node, and the first node, if it is a key.
        let fresh = self.flow == 0 && self.quote.is_none() && continues.is_none();
        let mut item = None;
        let mut key: Option<Range<usize>> = None;
        // The column of an anchor or a tag before the first node.
        let mut property = None;
        let mut comment = None;
        while i < line.len() {
            if let Some(quote) = self.quote {
                let b = line[i];
                match quote {
                    Quote::Double if b == b'\\' => i += 2,
                    Quote::Double if b == b'"' => {
                        self.quote = None;
                        ctx = Ctx::After;
                        i += 1;
                    }
                    Quote::Single if b == b'\'' => {
                        if line.get(i + 1) == Some(&b'\'') {
                            i += 2;
                        } else {
                            self.quote = None;
                            ctx = Ctx::After;
                            i += 1;
                        }
                    }
                    _ => i += 1,
                }
                continue;
            }
            let b = line[i];
            if b == b'#' && (i == begin || is_space(line[i - 1])) {
                comment = Some(i);
                break;
            }
            let column = i - begin;
            if ctx == Ctx::Start {
                match b {
                    b' ' | b'\t' => i += 1,
                    b'\'' | b'"' => {
                        first.get_or_insert(column);
                        self.quote = Some(if b == b'"' {
                            Quote::Double
                        } else {
                            Quote::Single
                        });
                        i += 1;
                    }
                    b'-' | b'?' | b':' if ends_token(line, i + 1) => {
                        indicator = Some(column);
                        if first.is_none() {
                            item.get_or_insert(column);
                        }
                        i += 1;
                    }
                    b'[' | b'{' => {
                        self.flow = self.flow.saturating_add(1);
                        i += 1;
                    }
                    b']' | b'}' => {
                        self.flow = self.flow.saturating_sub(1);
                        ctx = Ctx::After;
                        i += 1;
                    }
                    b',' if self.flow > 0 => i += 1,
                    b'&' | b'!' => {
                        if first.is_none() {
                            property.get_or_insert(column);
                        }
                        i = skip_token(line, i, self.flow > 0);
                    }
                    b'*' => {
                        i = skip_token(line, i, self.flow > 0);
                        ctx = Ctx::After;
                    }
                    b'|' | b'>' if self.flow == 0 => match header(line, i) {
                        Some((end, digit)) => {
                            let parent = match first {
                                Some(first) => first as isize,
                                None => indicator.map_or(-1, |column| column as isize),
                            };
                            self.block = Some(Block {
                                parent,
                                content: digit.map(|digit| parent + digit as isize),
                                script: b == b'|'
                                    && key.as_ref().is_some_and(|key| {
                                        line[key.clone()].trim_ascii_end() == b"run"
                                    }),
                            });
                            i = end;
                        }
                        None => {
                            first.get_or_insert(column);
                            ctx = Ctx::Plain;
                            i += 1;
                        }
                    },
                    _ => {
                        first.get_or_insert(column);
                        ctx = Ctx::Plain;
                    }
                }
            } else {
                match b {
                    // In a flow collection, the value may follow the `:` with no space after a
                    // quoted key or a collection, as in JSON: `{"a":"b"}`.
                    b':' if ends_token(line, i + 1)
                        || (self.flow > 0
                            && (ctx == Ctx::After
                                || matches!(
                                    line.get(i + 1),
                                    Some(b',' | b'[' | b']' | b'{' | b'}')
                                ))) =>
                    {
                        if fresh && self.flow == 0 && key.is_none() {
                            key = first.map(|first| begin + first..i);
                            // The mapping is at the column of what is before its first key.
                            first = property.or(first);
                        }
                        colon = true;
                        ctx = Ctx::Start;
                    }
                    b',' if self.flow > 0 => ctx = Ctx::Start,
                    b'[' | b'{' if self.flow > 0 => {
                        self.flow = self.flow.saturating_add(1);
                        ctx = Ctx::Start;
                    }
                    b']' | b'}' if self.flow > 0 => {
                        self.flow -= 1;
                        ctx = Ctx::After;
                    }
                    _ => {}
                }
                i += 1;
            }
        }

        if let Some(item) = item.filter(|_| fresh) {
            self.close_past(item);
        }
        if let (Some(column), Some(key)) = (first, key) {
            let value = &line[key.end + 1..comment.unwrap_or(line.len())];
            self.key(column, &line[key], value.trim_ascii());
            if self.block.is_some_and(|block| block.script) {
                self.open_script(at.end + 1);
            }
        }

        let in_plain = comment.is_none()
            && ctx == Ctx::Plain
            && self.flow == 0
            && self.quote.is_none()
            && self.block.is_none();
        self.plain = in_plain.then(|| {
            continues.unwrap_or_else(|| match indicator {
                Some(indicator) if !colon => indicator,
                _ => first.unwrap_or(indent),
            })
        });
        comment
    }

    /// Reads a key of a block mapping, at `column`, with the `value` after it on its line.
    fn key(&mut self, column: usize, key: &'a [u8], value: &[u8]) {
        let key = key.trim_ascii_end();
        self.close_past(column);
        match self.open.last_mut() {
            Some(mapping) if mapping.column == column => mapping.key = key,
            _ => self.open.push(Mapping {
                column,
                key,
                shell: None,
                scripts: Vec::new(),
            }),
        }
        if key == b"shell" && !value.is_empty() {
            let name = value.strip_prefix(b"\"").or(value.strip_prefix(b"'"));
            let name = name.unwrap_or(value);
            let shell = !NOT_SHELLS.iter().any(|other| name.starts_with(other));
            match self.open.as_mut_slice() {
                [.., mapping, run, _] if mapping.key == b"defaults" && run.key == b"run" => {
                    mapping.shell = Some(shell);
                }
                [.., mapping] => mapping.shell = Some(shell),
                [] => {}
            }
        }
    }

    /// Opens a script in the innermost mapping, whose first line starts at `start`.
    fn open_script(&mut self, start: usize) {
        if let Some(mapping) = self.open.last_mut() {
            mapping.scripts.push(Script {
                lines: start..start,
                indent: 0,
            });
        }
    }

    /// Takes the open script up to `end`.
    fn extend_script(&mut self, end: usize, indent: usize) {
        if let Some(script) = self.open.last_mut().and_then(|it| it.scripts.last_mut()) {
            script.lines.end = end;
            script.indent = indent;
        }
    }

    /// Closes each mapping whose keys are past `column`.
    fn close_past(&mut self, column: usize) {
        while self.open.last().is_some_and(|it| it.column > column) {
            self.close();
        }
    }

    fn close_all(&mut self) {
        while !self.open.is_empty() {
            self.close();
        }
    }

    /// Closes the innermost mapping. Its `shell` settles its scripts; with none, they are left to
    /// the mapping around it, and with none around it they are kept.
    fn close(&mut self) {
        let Some(mut mapping) = self.open.pop() else {
            return;
        };
        match (mapping.shell, self.open.last_mut()) {
            (Some(false), _) => {}
            (None, Some(around)) => around.scripts.append(&mut mapping.scripts),
            (Some(true), _) | (None, None) => self.scripts.append(&mut mapping.scripts),
        }
    }
}

/// Whether a space, a tab or the end of the line is at `at`.
fn ends_token(line: &[u8], at: usize) -> bool {
    line.get(at).is_none_or(|&b| is_space(b))
}

fn is_space(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// Whether `rest`, the line from its first byte, is a document marker: `---` or `...` alone or
/// followed by a space or a tab.
fn is_marker(rest: &[u8]) -> bool {
    (rest.starts_with(b"---") || rest.starts_with(b"...")) && ends_token(rest, 3)
}

/// The end of the anchor, tag or alias that starts at `at`.
fn skip_token(line: &[u8], at: usize, flow: bool) -> usize {
    let mut end = at + 1;
    while let Some(&b) = line.get(end) {
        if is_space(b) || (flow && matches!(b, b',' | b'[' | b']' | b'{' | b'}')) {
            break;
        }
        end += 1;
    }
    end
}

/// The end of the header of a block scalar that starts at `at`, and the indent it writes, if the
/// `|` or `>` is a header: up to two indicators, a digit from 1 to 9 and a `+` or a `-`, in either
/// order, then a space, a tab or the end of the line. Otherwise it is part of a plain scalar.
fn header(line: &[u8], at: usize) -> Option<(usize, Option<usize>)> {
    let mut end = at + 1;
    let mut digit = None;
    let mut chomp = false;
    for _ in 0..2 {
        match line.get(end) {
            Some(&d @ b'1'..=b'9') if digit.is_none() => digit = Some(usize::from(d - b'0')),
            Some(b'+' | b'-') if !chomp => chomp = true,
            _ => break,
        }
        end += 1;
    }
    ends_token(line, end).then_some((end, digit))
}
