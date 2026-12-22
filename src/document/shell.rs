//! Finds the `#` comments of a shell script: sh, bash or zsh, which one set of rules reads.
//!
//! The scanner never fails and never panics, so a script that no shell would run is still read for
//! its comments. It walks the bytes with a stack of what is open, a [`Frame`] each, so nesting
//! cannot overflow the call stack. A script is commands, and so is what is in `( )`, `$( )` and
//! backticks, wherever they are: a comment inside `"$( ... )"` is read. A quoted string, a `${ }`
//! and an arithmetic `(( ))` hold no comment but in the commands nested in them.
//!
//! In commands, a `#` is a comment at the start of a word: at the start of the text, or after a
//! blank, a line break, a `;`, or what opens the commands. After `|`, `&`, `<`, `>` or a closing
//! `)` the shell reads one too, but what scripts hold there is a pattern, such as `(a|#)` or the
//! `(*/)#` of zsh, so it is text. So is the `#` of zsh flags, such as `(#i)`: right after a `(`,
//! with a `)` before any blank.
//!
//! What a later line depends on:
//!
//! - The `)` that ends a pattern of a `case` does not close a `(`, so the parts of a `case` are
//!   tracked. That needs where a command may start, since `case` is a plain word anywhere else.
//! - The body of a here-document is text up to its end line. One without an end line is ignored,
//!   so a `<<` that is something else does not hide the rest of the file.
//! - A string, a `${ }` or a `(( ))` that never closes hides the rest of the file too. The first
//!   time the text ends in one, the scan goes back and reads its opener as text.
//!
//! The `#!` line is not reported, nor is a first line of `#compdef` or `#autoload`, which zsh reads
//! as it does a `#!`.

use std::collections::HashMap;
use std::ops::Range;

use super::text_start;

/// How a first line starts that is for the system or for zsh, and no comment.
const FIRST_LINES: [&[u8]; 3] = [b"#!", b"#compdef", b"#autoload"];

/// The byte range of each `#` comment of `source`, a whole file, as [`comments_in`] gives them.
pub(super) fn comments(source: &str) -> Vec<Range<usize>> {
    comments_in(source, text_start(source)..source.len(), 0)
}

/// The byte range of each `#` comment of the script in `lines`, a range of whole lines of `source`,
/// each of which starts with `indent` spaces that are not the script's. A range is offsets into
/// `source`, from the `#` to the end of the line, not counting the `\r` of a CRLF, in the order of
/// the file. A lone CR is not a line end here: the caller makes each one an LF first.
pub(super) fn comments_in(source: &str, lines: Range<usize>, indent: usize) -> Vec<Range<usize>> {
    Scan::new(&source.as_bytes()[..lines.end], lines.start, indent).run()
}

/// What is open around a byte. With none open, the byte is in the commands of the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The commands in `( )` or `$( )`. The words of an array and a pattern in parentheses are
    /// read as commands too.
    Paren,
    /// The commands in backticks. A second backtick always closes the first, so no more than one
    /// is open.
    Tick,
    /// A `case`, up to its `esac`, whose bodies are commands.
    Case(Part),
    /// A string in double quotes.
    Double,
    /// A `${ }`. `quotes` is whether a `'` in it quotes, and `in_double` whether it is in a string.
    Param { quotes: bool, in_double: bool },
    /// A `$(( ))` or `(( ))`, with how many `(` are open in it.
    Arith { depth: usize, in_double: bool },
}

/// Where in a `case` a byte is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Before the `in`.
    Subject,
    /// Before a pattern, which a `(` may open.
    Before,
    /// In a pattern, which a `)` ends.
    Pattern,
    /// In the commands after a pattern, up to a `;;`.
    Body,
}

/// A here-document whose body has not begun.
#[derive(Debug, Clone)]
struct HereDoc {
    /// The text of the line that ends it.
    end: Vec<u8>,
    /// Whether it is a `<<-`, whose end line may start with tabs.
    tabs: bool,
}

/// What the scan goes back to if the text ends in a string, a `${ }` or a `(( ))`.
#[derive(Debug)]
struct Mark {
    /// Where the outermost such frame opened.
    at: usize,
    /// How many frames were open around it, and how many comments were found before it.
    depth: usize,
    found: usize,
    here_docs: Vec<HereDoc>,
}

struct Scan<'a> {
    /// The source up to the end of the script.
    text: &'a [u8],
    /// Where the script starts in `text`.
    begin: usize,
    indent: usize,
    at: usize,
    stack: Vec<Frame>,
    /// Where in the stack the open `Frame::Tick` is.
    tick: Option<usize>,
    /// Whether a `#` here starts a comment.
    comment: bool,
    /// Whether a command may start here. A word starts where a comment or a command may.
    command: bool,
    here_docs: Vec<HereDoc>,
    /// Where the last line of each text starts, as [`Scan::line`] reads it, for `<<` and for `<<-`.
    /// It is made for the first here-document.
    last_lines: Option<[HashMap<&'a [u8], usize>; 2]>,
    /// Set while a string, a `${ }` or a `(( ))` is open.
    mark: Option<Mark>,
    found: Vec<Range<usize>>,
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r')
}

fn ends_word(byte: u8) -> bool {
    is_blank(byte) || matches!(byte, b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>')
}

impl<'a> Scan<'a> {
    fn new(text: &'a [u8], begin: usize, indent: usize) -> Scan<'a> {
        let mut scan = Scan {
            text,
            begin,
            indent,
            at: begin,
            stack: Vec::new(),
            tick: None,
            comment: true,
            command: true,
            here_docs: Vec::new(),
            last_lines: None,
            mark: None,
            found: Vec::new(),
        };
        let (first, _) = scan.line(begin, false);
        if FIRST_LINES.iter().any(|start| first.starts_with(start)) {
            scan.at = scan.line_end(begin);
        }
        scan
    }

    fn run(mut self) -> Vec<Range<usize>> {
        self.read_rest();
        if let Some(mark) = self.mark.take() {
            self.truncate(mark.depth);
            self.found.truncate(mark.found);
            self.here_docs = mark.here_docs;
            self.at = mark.at + 1;
            self.mid_word();
            self.read_rest();
        }
        self.found
    }

    fn read_rest(&mut self) {
        while let Some(&byte) = self.text.get(self.at) {
            match self.stack.last().copied() {
                None | Some(Frame::Paren | Frame::Tick | Frame::Case(_)) => self.in_commands(byte),
                Some(Frame::Double) => self.in_double(byte),
                Some(Frame::Param { quotes, in_double }) => self.in_param(byte, quotes, in_double),
                Some(Frame::Arith { depth, in_double }) => self.in_arith(byte, depth, in_double),
            }
        }
    }

    fn in_commands(&mut self, byte: u8) {
        if self.stack.last() == Some(&Frame::Case(Part::Before))
            && !is_blank(byte)
            && !matches!(byte, b'\n' | b'#')
        {
            self.set_part(Part::Pattern);
            if byte == b'(' {
                self.at += 1;
                self.comment = !self.at_flags();
                return;
            }
        }
        match byte {
            b'\\' => match &self.text[self.at + 1..] {
                [b'\n', ..] => self.at += 2,
                [b'\r', b'\n', ..] => self.at += 3,
                _ => {
                    self.at += 2;
                    self.mid_word();
                }
            },
            b'\n' => {
                self.at += 1;
                self.command_start();
                self.skip_here_docs();
            }
            b'#' if self.comment => self.take_comment(),
            b'\'' => self.quote(1, false, false),
            b'"' => self.open(Frame::Double, 1),
            b'$' if self.peek(1) == Some(b'\'') => self.quote(2, true, false),
            b'$' | b'`' => self.expand(false),
            b'(' => self.open_paren(),
            b')' => self.close_paren(),
            b';' => {
                self.at += 1;
                self.command_start();
                if self.stack.last() == Some(&Frame::Case(Part::Subject)) {
                    self.pop();
                }
                if matches!(self.stack.last(), Some(Frame::Case(_)))
                    && matches!(self.peek(0), Some(b';' | b'&' | b'|'))
                {
                    self.at += 1;
                    if self.peek(0) == Some(b'&') {
                        self.at += 1;
                    }
                    self.set_part(Part::Before);
                }
            }
            b'&' | b'|' => {
                self.at += 1;
                self.comment = false;
                self.command = true;
            }
            b'<' if self.peek(1) == Some(b'<') => self.queue_here_doc(),
            b'<' | b'>' => {
                self.at += 1;
                self.mid_word();
            }
            _ if is_blank(byte) => {
                self.at += 1;
                self.comment = true;
            }
            _ => self.word(),
        }
    }

    fn in_double(&mut self, byte: u8) {
        match byte {
            b'\\' => self.at += 2,
            b'"' => self.close(1),
            b'$' | b'`' => self.expand(true),
            _ => self.at += 1,
        }
    }

    /// A `'` in a `${ }` in a string must close on its line, since it may be text all the same.
    fn in_param(&mut self, byte: u8, quotes: bool, in_double: bool) {
        match byte {
            b'\\' => self.at += 2,
            b'}' => self.close(1),
            b'"' => self.open(Frame::Double, 1),
            b'\'' if quotes => self.quote(1, false, in_double),
            b'$' if quotes && self.peek(1) == Some(b'\'') => self.quote(2, true, in_double),
            b'$' | b'`' => self.expand(in_double),
            _ => self.at += 1,
        }
    }

    fn in_arith(&mut self, byte: u8, depth: usize, in_double: bool) {
        match byte {
            b'\\' => self.at += 2,
            b'(' => {
                self.at += 1;
                self.set_depth(depth + 1);
            }
            b')' if depth > 0 => {
                self.at += 1;
                self.set_depth(depth - 1);
            }
            b')' if self.peek(1) == Some(b')') => self.close(2),
            // It was a subshell, `$((a); b)`, whose first `(` is still open.
            b')' => {
                self.close(1);
                self.stack.push(Frame::Paren);
            }
            b'"' => self.open(Frame::Double, 1),
            b'\'' => self.quote(1, false, true),
            b'$' | b'`' => self.expand(in_double),
            _ => self.at += 1,
        }
    }

    /// Reads a `$` or a backtick, which expand alike in every frame. `in_double` is whether the
    /// frame is in a string.
    fn expand(&mut self, in_double: bool) {
        match (self.text[self.at], self.peek(1), self.peek(2)) {
            (b'`', ..) => {
                if let Some(tick) = self.tick {
                    self.at += 1;
                    self.truncate(tick);
                    self.mid_word();
                } else {
                    self.open(Frame::Tick, 1);
                    self.command_start();
                }
            }
            (_, Some(b'('), Some(b'(')) => {
                let depth = 0;
                self.open(Frame::Arith { depth, in_double }, 3);
            }
            (_, Some(b'('), _) => {
                self.open(Frame::Paren, 2);
                self.command_start();
            }
            (_, Some(b'{'), _) => self.open_param(in_double),
            (_, Some(b'#' | b'$' | b'!' | b'?' | b'*' | b'@' | b'-'), _) => {
                self.at += 2;
                self.mid_word();
            }
            _ => {
                self.at += 1;
                self.mid_word();
            }
        }
    }

    /// Opens a `${`, past the flags of zsh and a `#` or `!` before the name. In a string a `'` is
    /// text, as in `"${x:-it's}"`, unless the operator after the name takes a pattern.
    fn open_param(&mut self, in_double: bool) {
        let mut name = self.at + 2;
        if self.text.get(name) == Some(&b'(')
            && let Some(end) = self.find_on_line(name, b')')
        {
            name = end + 1;
        }
        let prefix = usize::from(matches!(self.text.get(name), Some(b'#' | b'!')));
        let mut operator = name + prefix;
        operator += self.text[operator.min(self.text.len())..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        if operator == name {
            // A parameter with a name of one special character, such as `@`.
            operator += 1;
        }
        if self.text.get(operator) == Some(&b'[')
            && let Some(end) = self.find_on_line(operator, b']')
        {
            operator = end + 1;
        }
        let pattern = matches!(
            self.text.get(operator),
            Some(b'#' | b'%' | b'/' | b'^' | b',')
        );
        let quotes = !in_double || pattern;
        self.open(Frame::Param { quotes, in_double }, name + prefix - self.at);
    }

    /// Opens a `(`, or a `((` at the start of a word. A `(` in a word opens an array or a pattern,
    /// whose first word is no command, unless it is the `<(` or `>(` of a process.
    fn open_paren(&mut self) {
        let word_start = self.comment || self.command;
        if word_start && self.peek(1) == Some(b'(') {
            let (depth, in_double) = (0, false);
            self.open(Frame::Arith { depth, in_double }, 2);
            return;
        }
        let process = self.at > self.begin && matches!(self.text[self.at - 1], b'<' | b'>');
        self.open(Frame::Paren, 1);
        self.comment = !self.at_flags();
        self.command = word_start || process;
    }

    /// Reads a `)`, which ends a pattern of a `case` or closes the nearest `(`. A `case` that has
    /// not met its `esac` is closed with the `(` around it. A `)` with no `(` is text.
    fn close_paren(&mut self) {
        self.at += 1;
        if self.stack.last() == Some(&Frame::Case(Part::Pattern)) {
            self.set_part(Part::Body);
            self.command_start();
            return;
        }
        let around = |frame: &Frame| !matches!(frame, Frame::Case(_));
        if let Some(open) = self.stack.iter().rposition(around)
            && self.stack[open] == Frame::Paren
        {
            self.truncate(open);
        }
        self.mid_word();
    }

    /// Reads a word that matters, whole, or else one byte of a word.
    fn word(&mut self) {
        // The length is taken once a word, so that a long one is read in linear time.
        if !(self.comment || self.command) {
            self.at += 1;
            return;
        }
        let rest = &self.text[self.at..];
        let len = rest
            .iter()
            .position(|byte| ends_word(*byte) || *byte == b'`')
            .unwrap_or(rest.len());
        let part = match self.stack.last() {
            Some(Frame::Case(part)) => Some(*part),
            _ => None,
        };
        let command = self.command;
        self.mid_word();
        match (&rest[..len], part) {
            (b"in", Some(Part::Subject)) => self.set_part(Part::Before),
            (b"esac", Some(Part::Pattern)) => self.pop(),
            (b"esac", Some(Part::Body)) if command => self.pop(),
            (b"case", _) if command => self.stack.push(Frame::Case(Part::Subject)),
            // After the name of a function, a `{` is not where a command may start.
            (b"{", _) => self.command = true,
            (
                b"if" | b"then" | b"else" | b"elif" | b"while" | b"until" | b"do" | b"time" | b"!",
                _,
            ) if command => self.command = true,
            _ => {
                self.at += 1;
                return;
            }
        }
        self.at += len;
    }

    fn take_comment(&mut self) {
        let mut end = self.line_end(self.at);
        // A backtick ends the commands it closes, and a comment in them.
        if self.tick.is_some()
            && let Some(tick) = self.find_on_line(self.at, b'`')
        {
            end = tick;
        }
        let line = &self.text[self.at..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        self.found.push(self.at..self.at + line.len());
        self.at = end;
    }

    /// Skips a string whose `'` ends the opener, `width` bytes from here, or only the opener if the
    /// string does not close.
    fn quote(&mut self, width: usize, escapes: bool, one_line: bool) {
        self.at += width;
        let mut at = self.at;
        while let Some(&byte) = self.text.get(at) {
            match byte {
                b'\'' => {
                    self.at = at + 1;
                    break;
                }
                b'\n' if one_line => break,
                b'\\' if escapes => at += 2,
                _ => at += 1,
            }
        }
        self.mid_word();
    }

    /// Reads a `<<` and the word after it, which names the line that ends the here-document. A
    /// `<<<` does not start one, and neither does a `<<` with no word.
    fn queue_here_doc(&mut self) {
        self.mid_word();
        self.at += 2;
        if self.peek(0) == Some(b'<') {
            self.at += 1;
            return;
        }
        let tabs = self.peek(0) == Some(b'-');
        self.at += usize::from(tabs);
        while matches!(self.peek(0), Some(b' ' | b'\t')) {
            self.at += 1;
        }
        let word = self.at;
        let mut end = Vec::new();
        while let Some(byte) = self.peek(0) {
            match byte {
                _ if ends_word(byte) || byte == b'`' && self.tick.is_some() => break,
                b'\\' => {
                    end.extend(self.peek(1));
                    self.at += 2;
                }
                b'\'' | b'"' => {
                    self.at += 1;
                    if let Some(close) = self.find_on_line(self.at, byte) {
                        end.extend_from_slice(&self.text[self.at..close]);
                        self.at = close + 1;
                    }
                }
                b'$' if matches!(self.peek(1), Some(b'\'' | b'"')) => self.at += 1,
                _ => {
                    end.push(byte);
                    self.at += 1;
                }
            }
        }
        if self.at > word {
            self.here_docs.push(HereDoc { end, tabs });
        }
    }

    /// Skips the body of each here-document that is waiting, at the start of a line. The search for
    /// an end line is made only when there is one, so the scan stays linear.
    fn skip_here_docs(&mut self) {
        for here_doc in std::mem::take(&mut self.here_docs) {
            if self.last_lines.is_none() {
                self.last_lines = Some([self.last_lines(false), self.last_lines(true)]);
            }
            let last = self
                .last_lines
                .as_ref()
                .and_then(|lines| lines[usize::from(here_doc.tabs)].get(here_doc.end.as_slice()));
            if last.is_none_or(|last| *last < self.at) {
                continue;
            }
            while self.at < self.text.len() {
                let (line, next) = self.line(self.at, here_doc.tabs);
                self.at = next;
                if line == here_doc.end {
                    break;
                }
            }
        }
    }

    /// Where the last line of each text starts.
    fn last_lines(&self, tabs: bool) -> HashMap<&'a [u8], usize> {
        let mut lines = HashMap::new();
        let mut at = self.begin;
        while at < self.text.len() {
            let (line, next) = self.line(at, tabs);
            lines.insert(line, at);
            at = next;
        }
        lines
    }

    /// The line that starts at `at`, without the indent that is not the script's, its leading tabs
    /// if `tabs`, and its line break; and where the next line starts.
    fn line(&self, at: usize, tabs: bool) -> (&'a [u8], usize) {
        let end = self.line_end(at);
        let line = &self.text[at..end];
        let mut line = line.strip_suffix(b"\r").unwrap_or(line);
        for _ in 0..self.indent {
            line = line.strip_prefix(b" ").unwrap_or(line);
        }
        while tabs && let Some(rest) = line.strip_prefix(b"\t") {
            line = rest;
        }
        (line, (end + 1).min(self.text.len()))
    }

    /// Where the line that holds `at` ends, before its LF.
    fn line_end(&self, at: usize) -> usize {
        let rest = &self.text[at..];
        at + rest
            .iter()
            .position(|byte| *byte == b'\n')
            .unwrap_or(rest.len())
    }

    /// Where the first `wanted` from `at` on is, if it is on the same line.
    fn find_on_line(&self, at: usize, wanted: u8) -> Option<usize> {
        let rest = &self.text[at..];
        let found = rest
            .iter()
            .position(|byte| *byte == wanted || *byte == b'\n')?;
        (rest[found] == wanted).then_some(at + found)
    }

    /// Whether the text here, right after a `(`, is flags or a qualifier of zsh, such as `#i)`.
    fn at_flags(&self) -> bool {
        self.peek(0) == Some(b'#')
            && self.text[self.at..]
                .iter()
                .find(|byte| is_blank(**byte) || matches!(byte, b'\n' | b')'))
                == Some(&b')')
    }

    fn peek(&self, ahead: usize) -> Option<u8> {
        self.text.get(self.at + ahead).copied()
    }

    /// Opens `frame`, whose opener is the next `width` bytes.
    fn open(&mut self, frame: Frame, width: usize) {
        match frame {
            Frame::Tick => self.tick = Some(self.stack.len()),
            Frame::Double | Frame::Param { .. } | Frame::Arith { .. } if self.mark.is_none() => {
                self.mark = Some(Mark {
                    at: self.at,
                    depth: self.stack.len(),
                    found: self.found.len(),
                    here_docs: self.here_docs.clone(),
                });
            }
            _ => {}
        }
        self.stack.push(frame);
        self.at += width;
    }

    /// Closes the innermost frame, whose closer is the next `width` bytes.
    fn close(&mut self, width: usize) {
        self.at += width;
        self.pop();
        self.mid_word();
    }

    fn pop(&mut self) {
        self.truncate(self.stack.len().saturating_sub(1));
    }

    /// Closes every frame but the outermost `depth`.
    fn truncate(&mut self, depth: usize) {
        self.stack.truncate(depth);
        self.tick = self.tick.filter(|tick| *tick < depth);
        self.mark = self.mark.take().filter(|mark| mark.depth < depth);
    }

    fn set_part(&mut self, to: Part) {
        if let Some(Frame::Case(part)) = self.stack.last_mut() {
            *part = to;
        }
    }

    fn set_depth(&mut self, to: usize) {
        if let Some(Frame::Arith { depth, .. }) = self.stack.last_mut() {
            *depth = to;
        }
    }

    /// Neither a comment nor a command starts here.
    fn mid_word(&mut self) {
        self.comment = false;
        self.command = false;
    }

    /// Both a comment and a command may start here.
    fn command_start(&mut self) {
        self.comment = true;
        self.command = true;
    }
}
