//! The profile: what each sentence of a document asks of its reader, as counts.
//!
//! [`Measures`] holds the counts of one sentence, or the sums over many. They are of two families.
//!
//! The **level** counts say where a sentence points. A **particular** is a code span, a URL, a
//! name from code or a number: something the code or the machine holds, which a reader can check
//! only there. A **packed** sentence holds [`PACKED`] particulars or more. The share of a
//! document's tokens that are particulars, and the share of its sentences that hold one, fall as a
//! document moves from restating the code towards describing the design.
//!
//! The **load** counts say what a sentence makes a reader hold. A **new term** is a first mention
//! in the [`Ledger`], and a **dropped term** is a new term the document never mentions again. A
//! **run** is a stretch of words with no function word in it, the words that say how the others
//! relate, so a long run is compressed prose. A **joint** is a mark that bolts one clause or aside
//! onto another: a colon, a semicolon, an opening parenthesis or a dash, with more of the sentence
//! after it and not between two numbers. A **stack** is a run of nouns that ends at the head of a
//! noun phrase, the head among them, from [`Phrases`], and a **stacked** sentence holds one of
//! [`STACKED`] nouns or more.
//!
//! No count is a verdict on a sentence. Each is evidence at the size of a paragraph or a document,
//! where the sums are large enough to compare with a limit or with another document.
//!
//! A sentence is **counted** when it has at least [`MIN_TOKENS`] tokens and its block is not a
//! heading or part of a table. A heading, a table cell and a label such as `Usage:` are read but
//! not counted, and the sums leave them out.

use std::ops::{AddAssign, Range};

use crate::document::{BlockKind, Body, Document, Token, TokenKind};
use crate::ledger::{self, Ledger};
use crate::phrase::{Kind, Phrases};
use crate::tag::{Tag, TagSet};

/// The fewest words, numbers, code spans and URLs a counted sentence has.
pub const MIN_TOKENS: usize = 3;

/// The fewest nouns of a stack that makes its sentence stacked.
pub const STACKED: usize = 3;

/// The fewest particulars a packed sentence has.
pub const PACKED: usize = 3;

/// The tags of the function words: the words that say how the other words relate.
const FUNCTION: TagSet = TagSet::of(Tag::Determiner)
    .with(Tag::Adposition)
    .with(Tag::Pronoun)
    .with(Tag::Auxiliary)
    .with(Tag::Conjunction)
    .with(Tag::Particle);

/// The counts of one sentence, or the sums of several. In a sum, each `longest_` field is the
/// greatest of the sentences', and `runs` adds each sentence's longest run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Measures {
    /// The sentences summed: 1 for a sentence.
    pub sentences: usize,
    /// The words.
    pub words: usize,
    /// The words, numbers, code spans and URLs: what a share of tokens is a share of.
    pub tokens: usize,
    /// The words that are function words.
    pub function_words: usize,
    /// The tokens that are particulars.
    pub particulars: usize,
    /// The sentences that hold a particular.
    pub with_particular: usize,
    /// The mentions of terms.
    pub mentions: usize,
    /// The mentions that introduce their term.
    pub new_terms: usize,
    /// The new terms the document never mentions again.
    pub dropped_terms: usize,
    /// The sentences with at least [`PACKED`] particulars.
    pub packed: usize,
    /// The joints.
    pub joints: usize,
    /// The longest run of tokens with no function word among them.
    pub longest_run: usize,
    /// The longest run of each sentence, added up.
    pub runs: usize,
    /// The longest stack of nouns.
    pub longest_stack: usize,
    /// The sentences with a stack of at least [`STACKED`] nouns.
    pub stacked: usize,
}

impl AddAssign for Measures {
    fn add_assign(&mut self, other: Measures) {
        self.sentences += other.sentences;
        self.words += other.words;
        self.tokens += other.tokens;
        self.function_words += other.function_words;
        self.particulars += other.particulars;
        self.with_particular += other.with_particular;
        self.mentions += other.mentions;
        self.new_terms += other.new_terms;
        self.dropped_terms += other.dropped_terms;
        self.packed += other.packed;
        self.joints += other.joints;
        self.longest_run = self.longest_run.max(other.longest_run);
        self.runs += other.runs;
        self.longest_stack = self.longest_stack.max(other.longest_stack);
        self.stacked += other.stacked;
    }
}

impl Measures {
    /// The particulars in each 100 tokens.
    pub fn particulars_per_100(&self) -> f64 {
        per(100 * self.particulars, self.tokens)
    }

    /// The share of the sentences that hold a particular, from 0 to 1.
    pub fn share_with_particular(&self) -> f64 {
        per(self.with_particular, self.sentences)
    }

    /// The share of the words that are function words, from 0 to 1.
    pub fn function_share(&self) -> f64 {
        per(self.function_words, self.words)
    }

    /// The new terms in each sentence.
    pub fn new_terms_per_sentence(&self) -> f64 {
        per(self.new_terms, self.sentences)
    }

    /// The terms introduced and never mentioned again, in each sentence.
    pub fn dropped_terms_per_sentence(&self) -> f64 {
        per(self.dropped_terms, self.sentences)
    }

    /// The share of the sentences that are packed, from 0 to 1.
    pub fn share_packed(&self) -> f64 {
        per(self.packed, self.sentences)
    }

    /// The joints in each sentence.
    pub fn joints_per_sentence(&self) -> f64 {
        per(self.joints, self.sentences)
    }

    /// The share of the sentences that are stacked, from 0 to 1.
    pub fn share_stacked(&self) -> f64 {
        per(self.stacked, self.sentences)
    }

    /// The longest run of a sentence, on average.
    pub fn run_per_sentence(&self) -> f64 {
        per(self.runs, self.sentences)
    }

    /// The words in each sentence.
    pub fn words_per_sentence(&self) -> f64 {
        per(self.words, self.sentences)
    }
}

/// `count` over `of`, or 0 when `of` is 0.
fn per(count: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        count as f64 / of as f64
    }
}

/// The measures of every sentence of a document.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    /// The measures of each sentence, in the order of [`Document::sentences`].
    pub sentences: Vec<Measures>,
    /// Whether each sentence is counted.
    pub counted: Vec<bool>,
}

impl Profile {
    /// Measures every sentence of `document`, which the tagger has read, with its `phrases` and
    /// its `ledger`.
    pub fn of(document: &Document<'_>, phrases: &Phrases, ledger: &Ledger) -> Profile {
        let sentences: Vec<Measures> = (0..document.sentences.len())
            .map(|at| measure(document, phrases, ledger, at))
            .collect();
        let mut counted = vec![false; sentences.len()];
        for (block, _) in document.walk() {
            let Body::Text {
                sentences: range, ..
            } = &block.body
            else {
                continue;
            };
            let prose = !matches!(
                block.kind,
                BlockKind::Heading { .. }
                    | BlockKind::TableCell
                    | BlockKind::TableHead
                    | BlockKind::TableRow
            );
            for at in range.clone() {
                counted[at] = prose && sentences[at].tokens >= MIN_TOKENS;
            }
        }
        Profile { sentences, counted }
    }

    /// The sum over the counted sentences among `sentences`, a range of [`Document::sentences`].
    pub fn sum(&self, sentences: Range<usize>) -> Measures {
        let mut sum = Measures::default();
        for at in sentences {
            if self.counted[at] {
                sum += self.sentences[at];
            }
        }
        sum
    }

    /// The sum over every counted sentence.
    pub fn total(&self) -> Measures {
        self.sum(0..self.sentences.len())
    }
}

/// The measures of the sentence at `at` in [`Document::sentences`].
fn measure(document: &Document<'_>, phrases: &Phrases, ledger: &Ledger, at: usize) -> Measures {
    let tokens = &document.tokens[document.sentences[at].tokens.clone()];
    let mut measures = Measures {
        sentences: 1,
        ..Measures::default()
    };
    let mut run = 0;
    for (index, token) in tokens.iter().enumerate() {
        let particular = ledger::is_particular(token) || token.kind == TokenKind::Number;
        measures.particulars += usize::from(particular);
        if is_joint(tokens, index) {
            measures.joints += 1;
        }
        if !matches!(
            token.kind,
            TokenKind::Word | TokenKind::Number | TokenKind::Code | TokenKind::Url
        ) {
            continue;
        }
        measures.tokens += 1;
        measures.words += usize::from(token.kind == TokenKind::Word);
        if is_function_word(token) {
            measures.function_words += 1;
            run = 0;
        } else {
            run += 1;
            measures.longest_run = measures.longest_run.max(run);
        }
    }
    measures.runs = measures.longest_run;
    measures.with_particular = usize::from(measures.particulars > 0);
    measures.packed = usize::from(measures.particulars >= PACKED);
    let mentions = ledger.of_sentence(at);
    measures.mentions = mentions.len();
    measures.new_terms = mentions.iter().filter(|mention| mention.first).count();
    measures.dropped_terms = mentions
        .iter()
        .filter(|mention| mention.first && ledger.terms[mention.term].mentions == 1)
        .count();
    measures.longest_stack = phrases
        .of_sentence(at)
        .iter()
        .filter_map(|phrase| match &phrase.kind {
            Kind::Noun { nouns, .. } => Some(*nouns),
            Kind::Verb { .. } => None,
        })
        .max()
        .unwrap_or(0);
    measures.stacked = usize::from(measures.longest_stack >= STACKED);
    measures
}

/// Whether `token` is a word that says how other words relate, and is not a name from code.
fn is_function_word(token: &Token<'_>) -> bool {
    token.kind == TokenKind::Word
        && !ledger::is_particular(token)
        && token
            .reading
            .is_some_and(|reading| FUNCTION.contains(reading.tag))
}

/// Whether the token at `at` is a mark that joins a clause or an aside onto its sentence: not the
/// colon a sentence ends on, and not the mark of `10:30` or of a range of numbers.
fn is_joint(tokens: &[Token<'_>], at: usize) -> bool {
    let token = &tokens[at];
    if token.kind != TokenKind::Punctuation
        || !matches!(&*token.text, ";" | ":" | "(" | "\u{2014}" | "\u{2013}")
    {
        return false;
    }
    let number = |index: Option<usize>| {
        index
            .and_then(|index| tokens.get(index))
            .is_some_and(|token| token.kind == TokenKind::Number)
    };
    let worded = |token: &Token<'_>| {
        matches!(
            token.kind,
            TokenKind::Word | TokenKind::Number | TokenKind::Code | TokenKind::Url
        )
    };
    tokens[at + 1..].iter().any(worded) && !(number(at.checked_sub(1)) && number(Some(at + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(text: &str) -> Profile {
        let document = Document::markdown(text);
        let phrases = Phrases::of(&document);
        let ledger = Ledger::of(&document, &phrases);
        Profile::of(&document, &phrases, &ledger)
    }

    #[test]
    fn a_sentence_counts_its_particulars_terms_joints_and_runs() {
        let profile = profile("The walk reads `Cargo.lock` (once): 3 crate registry entries.");
        let measures = profile.sentences[0];
        assert_eq!(measures.words, 7);
        assert_eq!(measures.tokens, 9);
        // `Cargo.lock` and `3`.
        assert_eq!(measures.particulars, 2);
        assert_eq!(measures.with_particular, 1);
        // `(` and `:`.
        assert_eq!(measures.joints, 2);
        // `The` is the only function word, so the run is the eight tokens after it.
        assert_eq!(measures.function_words, 1);
        assert_eq!(measures.longest_run, 8);
        assert_eq!(measures.longest_stack, 3);
        assert_eq!(measures.new_terms, measures.mentions);
    }

    #[test]
    fn a_heading_a_table_cell_and_a_label_are_not_counted() {
        let text = "# The walk reads files\n\nUsage:\n\nThe walk reads every file.\n\n\
                    | a cell of words here |\n| --- |\n| another cell of words |\n";
        let profile = profile(text);
        let counted: usize = profile.counted.iter().filter(|counted| **counted).count();
        assert_eq!(counted, 1);
        assert_eq!(profile.total().sentences, 1);
        assert_eq!(profile.total().words, 5);
    }

    #[test]
    fn a_closing_colon_and_a_time_are_not_joints() {
        let profile = profile("It runs at 10:30 with these three files:");
        assert_eq!(profile.sentences[0].joints, 0);
    }

    #[test]
    fn a_sum_adds_the_counts_and_keeps_the_longest() {
        let profile = profile("The walk reads files. It skips the corpus image digest cache.");
        let total = profile.total();
        assert_eq!(total.sentences, 2);
        assert_eq!(total.words, 11);
        assert_eq!(total.longest_stack, 4);
        // `walk reads files` and `corpus image digest cache`.
        assert_eq!((total.longest_run, total.runs), (4, 7));
        assert_eq!(total.particulars_per_100(), 0.0);
        assert_eq!(total.new_terms_per_sentence(), 3.0);
        // Each of the six terms is mentioned once.
        assert_eq!(total.dropped_terms, 6);
    }
}
