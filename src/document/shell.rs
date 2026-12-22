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
//! A `(` in a word opens a group of a pattern, such as `^([^ #]+)` or `*( |#)`, where a blank does
//! not end the word and a `#` is text. So does any `(` in a pattern of a `case` or in the word
//! after a `=~`, `=`, `==` or `!=`. The exceptions are an array, `a=( )`, a process, `<( )`,
//! and the body of a function, `f()( )`.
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
//! as it does a `#!`. A line of options for a batch system, such as `#SBATCH --time=1:00`, is not
//! reported either.

use std::collections::HashMap;
use std::ops::Range;

use super::text_start;

/// How a first line starts that is for the system or for zsh, and no comment.
const FIRST_LINES: [&[u8]; 3] = [b"#!", b"#compdef", b"#autoload"];

/// How a line of options for Slurm, PBS or LSF starts.
const BATCH_OPTIONS: [&[u8]; 3] = [b"#SBATCH", b"#PBS", b"#BSUB"];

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
    /// The commands in `( )` or `$( )`. The words of an array are read as commands too.
    Paren,
    /// A group of a pattern, in `( )`.
    Group,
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
    /// Where the opener of the outermost such frame ends.
    at: usize,
    /// How many frames were open around it, and how many comments were found before it.
    depth: usize,
    found: usize,
    /// How many here-documents were read before it, and how many of those had their body skipped.
    here_docs: usize,
    skipped: usize,
}

/// Where a search from `from` stopped. A search from anywhere between the two stops there too, so
/// many searches on one line read it once.
#[derive(Debug, Clone, Copy)]
struct Stop {
    from: usize,
    at: usize,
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
    /// Whether this is in the word after an operator such as `=~`, which is a pattern.
    pattern: bool,
    /// Every here-document so far, and how many of them had their body skipped. The rest wait for
    /// the next line.
    here_docs: Vec<HereDoc>,
    skipped: usize,
    /// Where each line starts, by its text as [`Scan::line`] reads it, for `<<` and for `<<-`. It
    /// is made for the first here-document.
    lines: Option<[HashMap<&'a [u8], Vec<usize>>; 2]>,
    /// The last searches for the `)` of zsh flags after a `${`, for the `]` of a subscript, for the
    /// `)` of flags after a `(`, and for the backtick that closes the open one.
    flags_stop: Option<Stop>,
    subscript_stop: Option<Stop>,
    group_stop: Option<Stop>,
    tick_stop: Option<Stop>,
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

/// Whether `comment` gives an option to a batch system: its name, a blank and an option.
fn is_batch_options(comment: &[u8]) -> bool {
    BATCH_OPTIONS.iter().any(|name| {
        comment.strip_prefix(*name).is_some_and(|rest| {
            let option = rest.trim_ascii_start();
            let letters = option.strip_prefix(b"--").or(option.strip_prefix(b"-"));
            option.len() < rest.len()
                && letters
                    .is_some_and(|letters| letters.first().is_some_and(u8::is_ascii_alphabetic))
        })
    })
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
            pattern: false,
            here_docs: Vec::new(),
            skipped: 0,
            lines: None,
            flags_stop: None,
            subscript_stop: None,
            group_stop: None,
            tick_stop: None,
            mark: None,
            found: Vec::new(),
        };
        let first = scan.line(begin, scan.line_end(begin), false);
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
            self.here_docs.truncate(mark.here_docs);
            self.skipped = mark.skipped;
            self.pattern = false;
            self.at = mark.at;
            self.mid_word();
            self.read_rest();
        }
        self.found
    }

    fn read_rest(&mut self) {
        while let Some(&byte) = self.text.get(self.at) {
            match self.stack.last().copied() {
                None | Some(Frame::Paren | Frame::Tick | Frame::Case(_)) => self.in_commands(byte),
                Some(Frame::Group) => self.in_group(byte),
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
            self.command = false;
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
                // A `|` alone may be in a pattern, as in `a|(b)`.
                if byte == b'&' || self.peek(1) == Some(b'|') {
                    self.pattern = false;
                }
                self.at += 1;
                self.comment = false;
                self.command = !self.is_pattern();
            }
            b'<' if self.peek(1) == Some(b'<') => self.queue_here_doc(),
            b'<' | b'>' => {
                self.at += 1;
                self.mid_word();
            }
            _ if is_blank(byte) => {
                self.at += 1;
                self.comment = true;
                self.pattern = false;
            }
            _ => self.word(),
        }
    }

    /// Reads a byte of a group. A group that its line does not close was no pattern, so the lines
    /// after it are read as commands.
    fn in_group(&mut self, byte: u8) {
        match byte {
            b'\\' => self.at += 2,
            b'\n' => {
                let groups = self.stack.iter_mut().rev();
                for frame in groups.take_while(|frame| **frame == Frame::Group) {
                    *frame = Frame::Paren;
                }
            }
            b'(' => self.open(Frame::Group, 1),
            b')' => self.close(1),
            b'\'' => self.quote(1, false, true),
            b'"' => self.open(Frame::Double, 1),
            b'$' if self.peek(1) == Some(b'\'') => self.quote(2, true, true),
            b'$' | b'`' => self.expand(false),
            _ => self.at += 1,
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
        if self.text.get(name) == Some(&b'(') {
            let end = self.seek(self.flags_stop, name, |byte| matches!(byte, b')' | b'\n'));
            self.flags_stop = Some(end);
            if self.text.get(end.at) == Some(&b')') {
                name = end.at + 1;
            }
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
        if self.text.get(operator) == Some(&b'[') {
            let end = self.seek(self.subscript_stop, operator, |byte| {
                matches!(byte, b']' | b'\n')
            });
            self.subscript_stop = Some(end);
            if self.text.get(end.at) == Some(&b']') {
                operator = end.at + 1;
            }
        }
        let pattern = matches!(
            self.text.get(operator),
            Some(b'#' | b'%' | b'/' | b'^' | b',')
        );
        let quotes = !in_double || pattern;
        self.open(Frame::Param { quotes, in_double }, name + prefix - self.at);
    }

    /// Opens a `(`: a group of a pattern, commands, an array, or the `((` of arithmetic.
    fn open_paren(&mut self) {
        let before = &self.text[self.begin..self.at];
        let word_start = self.comment || self.command || before.ends_with(b"()");
        let before = before.last();
        let nested = matches!(before, Some(b'=' | b'<' | b'>'));
        if self.is_pattern() || !(word_start || nested) {
            self.open(Frame::Group, 1);
            return;
        }
        if word_start && self.peek(1) == Some(b'(') {
            let (depth, in_double) = (0, false);
            self.open(Frame::Arith { depth, in_double }, 2);
            return;
        }
        // The first word of an array is no command.
        self.command = word_start || before != Some(&b'=');
        self.open(Frame::Paren, 1);
        self.comment = !self.at_flags();
    }

    /// Whether a `(` here opens a group, since this is in a pattern.
    fn is_pattern(&self) -> bool {
        self.pattern || self.stack.last() == Some(&Frame::Case(Part::Pattern))
    }

    /// Reads a `)`, which ends a pattern of a `case` or closes the nearest `(`. A `case` that has
    /// not met its `esac` is closed, with the `(` around it if there is one. A `)` with no `(` is
    /// text.
    fn close_paren(&mut self) {
        self.at += 1;
        if self.stack.last() == Some(&Frame::Case(Part::Pattern)) {
            // In zsh a pattern may go on after a group, as in `(a|b)*)`. No command starts so.
            if matches!(self.peek(0), Some(b'*' | b'?' | b'|')) {
                self.mid_word();
                return;
            }
            self.set_part(Part::Body);
            self.command_start();
            return;
        }
        self.pattern = false;
        let around = |frame: &Frame| !matches!(frame, Frame::Case(_));
        let open = self.stack.iter().rposition(around);
        self.truncate(match open {
            Some(open) if self.stack[open] == Frame::Paren => open,
            Some(open) => open + 1,
            None => 0,
        });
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
            (b"=~" | b"=" | b"==" | b"!=", _) => {
                self.at += len;
                while matches!(self.peek(0), Some(b' ' | b'\t')) {
                    self.at += 1;
                    self.comment = true;
                }
                // With no blank it is no operator, such as the `=` of a process, `=( )`, in zsh.
                self.pattern = self.comment;
                return;
            }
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

    /// Reads a comment, up to the end of the line, or of the commands in backticks it is in.
    fn take_comment(&mut self) {
        let start = self.at;
        while let Some(byte) = self.peek(0) {
            match byte {
                b'\n' => break,
                b'`' if self.tick.is_some() => break,
                // An escaped backtick is one of the comment.
                b'\\' if self.tick.is_some() && self.peek(1) == Some(b'`') => self.at += 2,
                _ => self.at += 1,
            }
        }
        let line = &self.text[start..self.at];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if !is_batch_options(line) {
            self.found.push(start..start + line.len());
        }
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

    /// Skips the body of each here-document that is waiting, at the start of a line. In backticks
    /// the end line may stop at the backtick that closes them, and no body goes past it.
    fn skip_here_docs(&mut self) {
        while let Some(here_doc) = self.here_docs.get(self.skipped).cloned() {
            self.skipped += 1;
            let lines = match self.lines.take() {
                Some(lines) => lines,
                None => [self.lines(false), self.lines(true)],
            };
            let end_line = lines[usize::from(here_doc.tabs)]
                .get(here_doc.end.as_slice())
                .and_then(|starts| {
                    let next = starts.partition_point(|start| *start < self.at);
                    starts.get(next).copied()
                });
            self.lines = Some(lines);
            let tick = self.tick.map(|_| self.closing_tick());
            if let Some(start) = end_line.filter(|start| tick.is_none_or(|tick| *start < tick.from))
            {
                self.at = (self.line_end(start) + 1).min(self.text.len());
            } else if let Some(tick) = tick
                && tick.from >= self.at
                && self.line(tick.from, tick.at, here_doc.tabs) == here_doc.end
            {
                self.at = tick.at;
            }
        }
    }

    /// The backtick that closes the open one, and in `from` where its line starts, for a scan at
    /// the start of a line.
    fn closing_tick(&mut self) -> Stop {
        if let Some(stop) = self.tick_stop.filter(|stop| stop.at >= self.at) {
            return stop;
        }
        let mut stop = Stop {
            from: self.at,
            at: self.at,
        };
        while let Some(byte) = self.text.get(stop.at) {
            match byte {
                b'`' => break,
                b'\\' if self.text.get(stop.at + 1) != Some(&b'\n') => stop.at += 2,
                b'\n' => {
                    stop.at += 1;
                    stop.from = stop.at;
                }
                _ => stop.at += 1,
            }
        }
        stop.at = stop.at.min(self.text.len());
        self.tick_stop = Some(stop);
        stop
    }

    /// Where each line starts, by its text.
    fn lines(&self, tabs: bool) -> HashMap<&'a [u8], Vec<usize>> {
        let mut lines: HashMap<_, Vec<usize>> = HashMap::new();
        let mut at = self.begin;
        while at < self.text.len() {
            let end = self.line_end(at);
            lines.entry(self.line(at, end, tabs)).or_default().push(at);
            at = end + 1;
        }
        lines
    }

    /// The line from `start` to `end`, without the indent that is not the script's, its leading
    /// tabs if `tabs`, and its line break.
    fn line(&self, start: usize, end: usize, tabs: bool) -> &'a [u8] {
        let line = &self.text[start..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let spaces = line.iter().take(self.indent);
        let line = &line[spaces.take_while(|byte| **byte == b' ').count()..];
        let tab = |byte: &&u8| tabs && **byte == b'\t';
        &line[line.iter().take_while(tab).count()..]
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

    /// Where the first byte from `at` on is that `ends` takes, or the end of the text. `last` is
    /// the last search for it.
    fn seek(&self, last: Option<Stop>, at: usize, ends: impl Fn(u8) -> bool) -> Stop {
        if let Some(stop) = last.filter(|stop| stop.from <= at && at <= stop.at) {
            return stop;
        }
        let rest = &self.text[at..];
        let len = rest.iter().position(|byte| ends(*byte));
        Stop {
            from: at,
            at: at + len.unwrap_or(rest.len()),
        }
    }

    /// Whether the text here, right after a `(`, is flags or a qualifier of zsh, such as `#i)`.
    fn at_flags(&mut self) -> bool {
        if self.peek(0) != Some(b'#') {
            return false;
        }
        let ends = |byte| is_blank(byte) || matches!(byte, b'\n' | b')');
        let stop = self.seek(self.group_stop, self.at, ends);
        self.group_stop = Some(stop);
        self.text.get(stop.at) == Some(&b')')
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
                    at: self.at + width,
                    depth: self.stack.len(),
                    found: self.found.len(),
                    here_docs: self.here_docs.len(),
                    skipped: self.skipped,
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
        self.pattern = false;
    }
}
