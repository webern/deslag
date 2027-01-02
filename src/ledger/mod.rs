//! The ledger: what a document mentions, and where each thing is first mentioned.
//!
//! A **term** is something a document can mention again: a noun, or a name written as code. A
//! **mention** is one place a term is written. The ledger lists every mention in the order of the
//! file, and marks the mention that introduces its term. A reader holds a new term until the text
//! uses it again or drops it, so the ledger is what says how much a sentence asks a reader to take
//! on, and whether the document ever comes back to it.
//!
//! A term is one of two kinds. A **particular** is a name the code or the machine holds: a code
//! span, a URL, or a word whose [`Origin`] is not English, such as an identifier, a path, a flag
//! or a command. Any other term is a **word**. The split is what tells a sentence about the design
//! from a sentence that restates the code, when it is counted over a document.
//!
//! A particular is matched by its exact text. A word is matched by a stem of its folded text, so a
//! plural is its singular and an owner such as *the walk's* is *walk*. Two words for one thing are
//! two terms, and one word for two things is one: the ledger does not read meaning. Every noun of a
//! noun phrase's stack is a mention, so *the corpus image digest* mentions three terms.

use std::collections::HashMap;
use std::ops::Range;

use crate::document::{Document, Token, TokenKind};
use crate::phrase::{Kind, Phrases};
use crate::tag::{Origin, Tag};

/// Something a document mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Its text where it is first mentioned: a word folded, a particular as written.
    pub text: String,
    /// Whether the code holds it or the prose does.
    pub kind: TermKind,
    /// How many times the document mentions it.
    pub mentions: usize,
}

/// What kind of term a term is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermKind {
    /// A noun of the prose.
    Word,
    /// A name the code or the machine holds.
    Particular,
}

/// One place a term is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// Its term, in [`Ledger::terms`].
    pub term: usize,
    /// Its token, in the document's row.
    pub token: usize,
    /// Whether it is the first mention of its term in the document.
    pub first: bool,
}

/// The terms and mentions of a document.
#[derive(Debug, Clone, Default)]
pub struct Ledger {
    /// Every term, in the order of its first mention.
    pub terms: Vec<Term>,
    /// Every mention, in the order of the file.
    pub mentions: Vec<Mention>,
    /// For each sentence of the document, where its mentions sit in `mentions`.
    sentences: Vec<Range<usize>>,
}

impl Ledger {
    /// Reads the mentions of `document` from its `phrases`.
    pub fn of(document: &Document<'_>, phrases: &Phrases) -> Ledger {
        let mut ledger = Ledger::default();
        let mut index: HashMap<(String, TermKind), usize> = HashMap::new();
        for at in 0..document.sentences.len() {
            let start = ledger.mentions.len();
            for phrase in phrases.of_sentence(at) {
                let Kind::Noun { stack, .. } = &phrase.kind else {
                    continue;
                };
                // An owner stands before the stack, as in `the walk's config`, and is mentioned too.
                let owners = (phrase.tokens.start..stack.start)
                    .filter(|token| owner(&document.tokens, *token).is_some());
                for token in owners.chain(stack.clone()) {
                    let Some((text, key, kind)) = term_of(&document.tokens, token) else {
                        continue;
                    };
                    let next = ledger.terms.len();
                    let term = *index.entry((key, kind)).or_insert(next);
                    if term == next {
                        ledger.terms.push(Term {
                            text,
                            kind,
                            mentions: 0,
                        });
                    }
                    ledger.terms[term].mentions += 1;
                    ledger.mentions.push(Mention {
                        term,
                        token,
                        first: term == next,
                    });
                }
            }
            ledger.sentences.push(start..ledger.mentions.len());
        }
        ledger
    }

    /// The mentions of the sentence at `index` in [`Document::sentences`].
    pub fn of_sentence(&self, index: usize) -> &[Mention] {
        &self.mentions[self.sentences[index].clone()]
    }
}

/// Whether `token` writes a particular: a code span, a URL, or a word that is a name from code.
pub fn is_particular(token: &Token<'_>) -> bool {
    match token.kind {
        TokenKind::Code | TokenKind::Url => true,
        TokenKind::Word => token.origin != Origin::English,
        _ => false,
    }
}

/// The term the token at `at` mentions, when it is a word or a name: its text, what it is matched
/// by, and its kind.
fn term_of(tokens: &[Token<'_>], at: usize) -> Option<(String, String, TermKind)> {
    let token = &tokens[at];
    if is_particular(token) {
        let text = token.text.to_string();
        return Some((text.clone(), text, TermKind::Particular));
    }
    if token.kind != TokenKind::Word {
        return None;
    }
    let text = owner(tokens, at).unwrap_or_else(|| token.folded());
    let key = stem(&text);
    Some((text, key, TermKind::Word))
}

/// What the token at `at` names when it owns what follows it: a noun without its `'s`, folded, or
/// a code span that `'s` follows.
fn owner(tokens: &[Token<'_>], at: usize) -> Option<String> {
    let token = &tokens[at];
    if token.kind == TokenKind::Code {
        let owns = tokens.get(at + 1).is_some_and(|next| &*next.text == "'")
            && tokens.get(at + 2).is_some_and(|next| next.folded() == "s");
        return owns.then(|| token.text.to_string());
    }
    let noun = token
        .reading
        .is_some_and(|reading| matches!(reading.tag, Tag::Noun | Tag::ProperNoun));
    let folded = token.folded();
    let named = folded.strip_suffix("'s")?;
    noun.then(|| named.to_string())
}

/// What a word is matched by: its text without a plural's ending, by spelling alone, so that
/// `caches` and `cache`, `entries` and `entry`, `aliases` and `alias` each match. It is a key and
/// not a word: the stem of `entry` is `entri`.
fn stem(word: &str) -> String {
    let singular = ["us", "is", "as", "ss"]
        .iter()
        .any(|ending| word.ends_with(ending));
    let mut stem = match word.strip_suffix("es") {
        _ if singular => word,
        Some(stem) => stem,
        None => word.strip_suffix('s').unwrap_or(word),
    };
    stem = stem.strip_suffix('e').unwrap_or(stem);
    match stem.strip_suffix('y').or_else(|| stem.strip_suffix('i')) {
        Some(stem) => format!("{stem}i"),
        None => stem.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mentions of `text`: each term's text, `*` after a particular, `+` after a first
    /// mention.
    fn mentions(text: &str) -> Vec<Vec<String>> {
        let document = Document::markdown(text);
        let phrases = Phrases::of(&document);
        let ledger = Ledger::of(&document, &phrases);
        (0..document.sentences.len())
            .map(|at| {
                ledger
                    .of_sentence(at)
                    .iter()
                    .map(|mention| {
                        let term = &ledger.terms[mention.term];
                        let kind = match term.kind {
                            TermKind::Word => "",
                            TermKind::Particular => "*",
                        };
                        let first = if mention.first { "+" } else { "" };
                        format!("{}{kind}{first}", term.text)
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_term_is_new_once_and_a_plural_is_its_singular() {
        assert_eq!(
            mentions("The walk lists the files. Each file has a budget."),
            [vec!["walk+", "files+"], vec!["files", "budget+"]]
        );
    }

    #[test]
    fn an_owner_mentions_what_it_names() {
        assert_eq!(
            mentions("The walk reads the files. It reads the walk's config."),
            [vec!["walk+", "files+"], vec!["walk", "config+"]]
        );
    }

    #[test]
    fn a_code_span_that_owns_is_mentioned_and_its_s_is_not() {
        assert_eq!(
            mentions("The `Tree`'s size is fixed."),
            [vec!["Tree*+", "size+"]]
        );
    }

    #[test]
    fn a_stem_joins_a_plural_to_its_singular() {
        for (plural, singular) in [
            ("caches", "cache"),
            ("entries", "entry"),
            ("aliases", "alias"),
            ("statuses", "status"),
            ("matches", "match"),
            ("movies", "movie"),
            ("classes", "class"),
        ] {
            assert_eq!(stem(plural), stem(singular), "{plural}");
        }
        assert_ne!(stem("file"), stem("field"));
    }

    #[test]
    fn every_noun_of_a_stack_is_a_mention() {
        assert_eq!(
            mentions("It reads the corpus image digest."),
            [vec!["corpus+", "image+", "digest+"]]
        );
    }

    #[test]
    fn a_name_from_code_is_a_particular() {
        assert_eq!(
            mentions("The `Tree` is read once. Then `Tree` is dropped."),
            [vec!["Tree*+"], vec!["Tree*"]]
        );
    }

    #[test]
    fn a_term_counts_its_mentions() {
        let text = "The walk lists the files. Each file has a budget.";
        let document = Document::markdown(text);
        let ledger = Ledger::of(&document, &Phrases::of(&document));
        let counts: Vec<(&str, usize)> = ledger
            .terms
            .iter()
            .map(|term| (term.text.as_str(), term.mentions))
            .collect();
        assert_eq!(counts, [("walk", 1), ("files", 2), ("budget", 1)]);
    }
}
