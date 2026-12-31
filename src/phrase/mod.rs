//! Phrases: the noun phrases and verb groups of each sentence, read from the tags.
//!
//! A **noun phrase** is a noun with what leads up to it: a determiner, adjectives, numbers, and
//! the nouns stacked in front of it, as in *the corpus image digest*. Its **head** is its last
//! noun, and its **stack** is the run of nouns that ends at the head. A **verb group** is a verb
//! with its auxiliaries, `to`, `not` and the adverbs between them, as in *has not yet been read*.
//! Its head is its last verb, and it is **finite** when it can carry a clause.
//!
//! [`Phrases::of`] reads a tagged document one sentence at a time, left to right, and takes the
//! longest phrase that starts at each word. It does not attach one phrase to another: which noun a
//! preposition hangs from, and which verb a clause belongs to, are not read. A word between
//! phrases, such as a preposition, a pronoun or a conjunction, is in no phrase.
//!
//! An owner, a noun that ends in `'s`, stands where a determiner would: the stack starts after it.
//!
//! Words joined by hyphens, as in *per-host*, are read as one word of the class of the last. A
//! code span, a URL, and a word whose [`Origin`] is not English are names, so they are nouns here
//! whatever their tags.

use std::ops::Range;

use crate::document::{Document, Token, TokenKind};
use crate::tag::{Features, Origin, Tag};

/// A noun phrase or a verb group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// Which of the two it is.
    pub kind: Kind,
    /// Its tokens, in the document's row.
    pub tokens: Range<usize>,
    /// Its head, in the document's row: the last noun of a noun phrase, the last verb of a verb
    /// group.
    pub head: usize,
}

/// What kind of phrase a phrase is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A noun phrase.
    Noun {
        /// The run of nouns that ends at the head, in the document's row, with the hyphens that
        /// join them.
        stack: Range<usize>,
        /// How many nouns the stack holds, the head among them. Words joined by hyphens are one.
        nouns: usize,
    },
    /// A verb group.
    Verb {
        /// Whether it can carry a clause: it does not open with `to`, a gerund or a bare
        /// participle.
        finite: bool,
    },
}

/// The phrases of a document.
#[derive(Debug, Clone, Default)]
pub struct Phrases {
    /// Every phrase, in the order of the file.
    pub phrases: Vec<Phrase>,
    /// For each sentence of the document, where its phrases sit in `phrases`.
    sentences: Vec<Range<usize>>,
}

impl Phrases {
    /// Reads the phrases of every sentence of `document`, which the tagger has read.
    pub fn of(document: &Document<'_>) -> Phrases {
        let mut phrases = Vec::new();
        let mut sentences = Vec::with_capacity(document.sentences.len());
        for sentence in &document.sentences {
            let start = phrases.len();
            let tokens = &document.tokens[sentence.tokens.clone()];
            read(tokens, sentence.tokens.start, &mut phrases);
            sentences.push(start..phrases.len());
        }
        Phrases { phrases, sentences }
    }

    /// The phrases of the sentence at `index` in [`Document::sentences`].
    pub fn of_sentence(&self, index: usize) -> &[Phrase] {
        &self.phrases[self.sentences[index].clone()]
    }
}

/// What a word can do in a phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// A determiner, or a possessive pronoun such as `its`.
    Determiner,
    Adjective,
    Adverb,
    Number,
    /// A noun or a name.
    Noun,
    Auxiliary,
    Verb(Form),
    /// `to`.
    To,
    /// `not`.
    Not,
    /// Anything that ends a phrase.
    Other,
}

/// The form of a verb, as its place in the sentence shows it. The tagger's features come from the
/// lexicon, which gives `rejected` the same features in *was rejected* and *it rejected*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Finite,
    /// A form such as `selected`, which is a past tense or a participle: a participle between a
    /// determiner and a noun, and a tense anywhere else.
    Past,
    /// The `-ing` form.
    Gerund,
    /// The past participle with nothing before it to make it a tense.
    Participle,
}

/// One word, or several joined by hyphens.
#[derive(Debug, Clone)]
struct Unit {
    class: Class,
    /// Its tokens, in the sentence.
    tokens: Range<usize>,
    /// Whether it ends in `'s`.
    possessive: bool,
    /// Whether it is a verb or an auxiliary in its `-ing` form.
    ing: bool,
}

const POSSESSIVES: [&str; 8] = ["my", "your", "his", "her", "its", "our", "their", "whose"];

/// Reads the phrases of one sentence, whose first token is at `offset` in the document's row, onto
/// `out`.
fn read(tokens: &[Token<'_>], offset: usize, out: &mut Vec<Phrase>) {
    let units = units(tokens);
    let mut at = 0;
    while at < units.len() {
        let found = noun_phrase(&units, at).or_else(|| verb_group(&units, at));
        let Some((kind, end, head)) = found else {
            // A run of adjectives and numbers that no noun ends cannot open a phrase at any of
            // its words, so the whole run is passed at once.
            let describes = |unit: &Unit| matches!(unit.class, Class::Adjective | Class::Number);
            at += 1;
            if describes(&units[at - 1]) {
                while units.get(at).is_some_and(describes) {
                    at += 1;
                }
            }
            continue;
        };
        let lift = |range: Range<usize>| offset + range.start..offset + range.end;
        out.push(Phrase {
            kind: match kind {
                Found::Noun { stack } => Kind::Noun {
                    stack: lift(units[stack].tokens.start..units[head].tokens.end),
                    nouns: head + 1 - stack,
                },
                Found::Verb { finite } => Kind::Verb { finite },
            },
            tokens: lift(units[at].tokens.start..units[end - 1].tokens.end),
            head: offset + head_token(tokens, &units[head]),
        });
        at = end;
    }
}

/// The token of `unit` that names it, in the sentence: its last, or the span of `` `Tree`'s ``.
fn head_token(tokens: &[Token<'_>], unit: &Unit) -> usize {
    if tokens[unit.tokens.start].kind == TokenKind::Code {
        unit.tokens.start
    } else {
        unit.tokens.end - 1
    }
}

/// A phrase found among the units: its kind, with a noun phrase's stack as the unit it starts at.
enum Found {
    Noun { stack: usize },
    Verb { finite: bool },
}

/// The noun phrase that starts at unit `at`, with the unit past its end and its head unit.
fn noun_phrase(units: &[Unit], at: usize) -> Option<(Found, usize, usize)> {
    let class = |index: usize| units.get(index).map(|unit| unit.class);
    let mut next = at;
    while class(next) == Some(Class::Determiner) && next < at + 2 {
        next += 1;
    }
    next = modifiers(units, next, next > at);
    let mut stack = next;
    while class(next) == Some(Class::Noun) {
        next += 1;
        if !units[next - 1].possessive {
            continue;
        }
        // An owner stands where a determiner would: what it owns starts the phrase's modifiers
        // and its stack again, as in `the walk's config file`.
        let owned = modifiers(units, next, true);
        if class(owned) == Some(Class::Noun) {
            next = owned;
            stack = owned;
        }
    }
    if next == stack {
        return None;
    }
    let head = next - 1;
    // A number after the head belongs to it, as in `Phase 2`.
    if class(next) == Some(Class::Number) && class(next + 1) != Some(Class::Noun) {
        next += 1;
    }
    Some((Found::Noun { stack }, next, head))
}

/// The unit past the modifiers that start at unit `at`: adjectives and numbers, an adverb that
/// leads into one, and a participle or gerund that a noun follows, once a determiner, an owner or
/// a modifier has `opened` the phrase.
fn modifiers(units: &[Unit], at: usize, opened: bool) -> usize {
    let class = |index: usize| units.get(index).map(|unit| unit.class);
    let mut next = at;
    loop {
        match class(next) {
            Some(Class::Adjective | Class::Number) => next += 1,
            Some(Class::Adverb)
                if matches!(
                    class(next + 1),
                    Some(Class::Adjective | Class::Verb(Form::Participle))
                ) =>
            {
                next += 1
            }
            Some(Class::Verb(Form::Participle | Form::Gerund | Form::Past))
                if (opened || next > at)
                    && matches!(class(next + 1), Some(Class::Noun | Class::Adjective)) =>
            {
                next += 1
            }
            _ => return next,
        }
    }
}

/// The verb group that starts at unit `at`, with the unit past its end and its head unit.
fn verb_group(units: &[Unit], at: usize) -> Option<(Found, usize, usize)> {
    let class = |index: usize| units.get(index).map(|unit| unit.class);
    let verbal = |index: usize| matches!(class(index), Some(Class::Auxiliary | Class::Verb(_)));
    let mut next = at;
    let to = class(at) == Some(Class::To);
    if to {
        // `to always be read`, `to not read`: what splits the infinitive is part of the group.
        next += 1;
        while matches!(class(next), Some(Class::Adverb | Class::Not)) && next < at + 3 {
            next += 1;
        }
        if !verbal(next) {
            return None;
        }
    }
    let first = next;
    let mut head = None;
    while class(next) == Some(Class::Auxiliary) {
        head = Some(next);
        next += 1;
        let mut between = 0;
        while matches!(class(next), Some(Class::Adverb | Class::Not)) && between < 3 {
            next += 1;
            between += 1;
        }
        // Adverbs after the last auxiliary stay only when a verb follows them.
        if !verbal(next) {
            next -= between;
        }
    }
    let adverb = usize::from(class(next) == Some(Class::Adverb));
    if matches!(class(next + adverb), Some(Class::Verb(_))) && (adverb == 0 || next > first || to) {
        next += adverb;
        head = Some(next);
        next += 1;
    }
    let head = head?;
    // `having read` opens with an auxiliary in its `-ing` form, which does not carry a clause.
    let finite =
        !to && !units[first].ing && !matches!(class(first), Some(Class::Verb(Form::Participle)));
    Some((Found::Verb { finite }, next, head))
}

/// The words of a sentence, those joined by hyphens as one, each with its class.
fn units(tokens: &[Token<'_>]) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::with_capacity(tokens.len());
    let mut at = 0;
    while at < tokens.len() {
        let mut end = at + 1;
        // A hyphen with a word on each side and no space joins them.
        while end + 1 < tokens.len()
            && is_hyphen(&tokens[end])
            && is_wordish(&tokens[end - 1])
            && is_wordish(&tokens[end + 1])
            && tokens[end - 1].range.end == tokens[end].range.start
            && tokens[end].range.end == tokens[end + 1].range.start
        {
            end += 2;
        }
        let last = end - 1;
        let class = match class_of(tokens, last, &units) {
            Class::Noun => Class::Noun,
            Class::Number => Class::Number,
            // The last part of a compound says what it is. Any part there but a noun describes,
            // as in `built-in`, unless what follows is not there to be described, as in
            // `the add-on`.
            _ if end > at + 1 => {
                let described = tokens.get(end).is_some_and(|token| {
                    token.kind == TokenKind::Code
                        || token.reading.is_some_and(|reading| {
                            matches!(reading.tag, Tag::Noun | Tag::ProperNoun | Tag::Adjective)
                        })
                });
                if described {
                    Class::Adjective
                } else {
                    Class::Noun
                }
            }
            class => class,
        };
        let folded = tokens[last].folded();
        let mut possessive = folded.ends_with("'s");
        // `'s` after a code span is two tokens, which belong to the span.
        if tokens[last].kind == TokenKind::Code
            && tokens.get(end).is_some_and(|token| &*token.text == "'")
            && tokens
                .get(end + 1)
                .is_some_and(|token| token.folded() == "s")
            && tokens[last].range.end == tokens[end].range.start
        {
            end += 2;
            possessive = true;
        }
        let ing = matches!(class, Class::Auxiliary | Class::Verb(Form::Gerund))
            && folded.ends_with("ing");
        units.push(Unit {
            class,
            tokens: at..end,
            possessive,
            ing,
        });
        at = end;
    }
    units
}

fn is_hyphen(token: &Token<'_>) -> bool {
    token.kind == TokenKind::Punctuation && matches!(&*token.text, "-" | "\u{2010}" | "\u{2011}")
}

fn is_wordish(token: &Token<'_>) -> bool {
    matches!(
        token.kind,
        TokenKind::Word | TokenKind::Number | TokenKind::Code
    )
}

/// The class of the token at `at`, given the units before it.
fn class_of(tokens: &[Token<'_>], at: usize, before: &[Unit]) -> Class {
    let token = &tokens[at];
    match token.kind {
        TokenKind::Code | TokenKind::Url => return Class::Noun,
        TokenKind::Number => return Class::Number,
        TokenKind::Word => {}
        _ => return Class::Other,
    }
    if token.origin != Origin::English {
        return Class::Noun;
    }
    let Some(reading) = token.reading else {
        return Class::Other;
    };
    let folded = token.folded();
    let word = folded.strip_suffix("n't").unwrap_or(&folded);
    match reading.tag {
        _ if word == "not" => Class::Not,
        _ if word == "to" && follows_to(tokens, at) => Class::To,
        Tag::Noun | Tag::ProperNoun => Class::Noun,
        Tag::Adjective => Class::Adjective,
        Tag::Adverb => Class::Adverb,
        Tag::Numeral => Class::Number,
        Tag::Determiner => Class::Determiner,
        Tag::Pronoun if POSSESSIVES.contains(&word) => Class::Determiner,
        // `it's` and `they've` end in an auxiliary, which is what a verb group opens with.
        Tag::Pronoun if reading.features.contains(Features::CONTRACTION) && word != "let's" => {
            Class::Auxiliary
        }
        Tag::Auxiliary => Class::Auxiliary,
        Tag::Verb => Class::Verb(form(tokens, at, reading.features, &folded, before)),
        _ => Class::Other,
    }
}

/// Whether a verb follows the `to` at `at`, over at most two adverbs or `not`.
fn follows_to(tokens: &[Token<'_>], at: usize) -> bool {
    let tag = |index: usize| {
        tokens
            .get(index)
            .and_then(|token| token.reading)
            .map(|reading| reading.tag)
    };
    let verbal = |index: usize| matches!(tag(index), Some(Tag::Verb | Tag::Auxiliary));
    let splits = |index: usize| {
        tag(index) == Some(Tag::Adverb)
            || tokens
                .get(index)
                .is_some_and(|token| token.folded() == "not")
    };
    let mut next = at + 1;
    while splits(next) && next < at + 3 {
        next += 1;
    }
    verbal(next)
}

/// The form of the verb at `at`, whose folded text is `folded`, from its features and what stands
/// before it.
fn form(
    tokens: &[Token<'_>],
    at: usize,
    features: Features,
    folded: &str,
    before: &[Unit],
) -> Form {
    // An auxiliary before it, over adverbs and `not`, makes it part of a tense.
    let after_auxiliary = before
        .iter()
        .rev()
        .find(|unit| !matches!(unit.class, Class::Adverb | Class::Not))
        .is_some_and(|unit| unit.class == Class::Auxiliary);
    if after_auxiliary {
        return Form::Finite;
    }
    if folded.ends_with("ing") && features.contains(Features::PRESENT_PARTICIPLE) {
        return Form::Gerund;
    }
    if features.contains(Features::PAST_PARTICIPLE) && !features.contains(Features::FINITE) {
        return Form::Participle;
    }
    // The lexicon gives a regular verb's `-ed` form as a past tense alone.
    let past = features.contains(Features::PAST_PARTICIPLE) || features.contains(Features::PAST);
    // `the files selected by the glob`: a participle after a noun, with its agent.
    let by = tokens
        .get(at + 1)
        .is_some_and(|token| token.kind == TokenKind::Word && token.folded() == "by");
    let after_noun = before.last().is_some_and(|unit| unit.class == Class::Noun);
    if past && by && after_noun {
        return Form::Participle;
    }
    if past {
        return Form::Past;
    }
    Form::Finite
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The phrases of `text`, each as its kind, its text, its head and, for a noun phrase, its
    /// stack.
    fn phrases(text: &str) -> Vec<String> {
        let document = Document::markdown(text);
        let phrases = Phrases::of(&document);
        let source = |range: &Range<usize>| {
            let tokens = &document.tokens[range.clone()];
            &text[tokens[0].range.start..tokens[tokens.len() - 1].range.end]
        };
        phrases
            .phrases
            .iter()
            .map(|phrase| {
                let head = &document.tokens[phrase.head].text;
                match &phrase.kind {
                    Kind::Noun { stack, .. } => {
                        format!(
                            "N[{}] head={head} stack={}",
                            source(&phrase.tokens),
                            source(stack)
                        )
                    }
                    Kind::Verb { finite } => {
                        let mark = if *finite { "V" } else { "v" };
                        format!("{mark}[{}] head={head}", source(&phrase.tokens))
                    }
                }
            })
            .collect()
    }

    #[test]
    fn a_noun_phrase_runs_from_its_determiner_to_its_last_noun() {
        assert_eq!(
            phrases("The walk reads the corpus image digest."),
            [
                "N[The walk] head=walk stack=walk",
                "V[reads] head=reads",
                "N[the corpus image digest] head=digest stack=corpus image digest",
            ]
        );
    }

    #[test]
    fn a_verb_group_holds_its_auxiliaries_and_what_stands_between_them() {
        assert_eq!(
            phrases("The file has not yet been read."),
            [
                "N[The file] head=file stack=file",
                "V[has not yet been read] head=read",
            ]
        );
    }

    #[test]
    fn a_group_that_opens_with_to_or_a_gerund_is_not_finite() {
        assert_eq!(
            phrases("We want to quickly read files, skipping the rest."),
            [
                "V[want] head=want",
                "v[to quickly read] head=read",
                "N[files] head=files stack=files",
                "v[skipping] head=skipping",
                "N[the rest] head=rest stack=rest",
            ]
        );
    }

    #[test]
    fn words_joined_by_hyphens_are_one_word_of_the_last_class() {
        assert_eq!(
            phrases("It needs a per-host launch adapter."),
            [
                "V[needs] head=needs",
                "N[a per-host launch adapter] head=adapter stack=per-host launch adapter",
            ]
        );
    }

    #[test]
    fn a_code_span_is_a_noun() {
        let found = phrases("The `Tree` is read once.");
        assert_eq!(found[0], "N[The `Tree`] head=Tree stack=`Tree`");
    }

    #[test]
    fn a_participle_between_a_determiner_and_a_noun_describes_the_noun() {
        assert_eq!(
            phrases("It returns the selected files."),
            [
                "V[returns] head=returns",
                "N[the selected files] head=files stack=files",
            ]
        );
    }

    #[test]
    fn a_participle_after_a_noun_with_its_agent_is_not_finite() {
        assert_eq!(
            phrases("The files selected by the glob are read."),
            [
                "N[The files] head=files stack=files",
                "v[selected] head=selected",
                "N[the glob] head=glob stack=glob",
                "V[are read] head=read",
            ]
        );
    }

    #[test]
    fn an_owner_starts_the_stack_again() {
        assert_eq!(
            phrases("It reads the walk's config file."),
            [
                "V[reads] head=reads",
                "N[the walk's config file] head=file stack=config file",
            ]
        );
    }

    #[test]
    fn a_pronoun_with_an_auxiliary_on_it_opens_a_verb_group() {
        assert_eq!(
            phrases("They've read the file."),
            [
                "V[They've read] head=read",
                "N[the file] head=file stack=file"
            ]
        );
    }

    #[test]
    fn a_stack_counts_its_nouns_and_a_compound_is_one() {
        let phrases = Phrases::of(&Document::markdown("It needs a per-host launch adapter."));
        let nouns: Vec<usize> = phrases
            .of_sentence(0)
            .iter()
            .filter_map(|phrase| match &phrase.kind {
                Kind::Noun { nouns, .. } => Some(*nouns),
                Kind::Verb { .. } => None,
            })
            .collect();
        assert_eq!(nouns, [3]);
    }

    #[test]
    fn an_owner_takes_modifiers_after_it() {
        assert_eq!(
            phrases("The user's selected files are read."),
            [
                "N[The user's selected files] head=files stack=files",
                "V[are read] head=read",
            ]
        );
    }

    #[test]
    fn a_code_span_can_own() {
        assert_eq!(
            phrases("The `Tree`'s size is fixed.")[0],
            "N[The `Tree`'s size] head=size stack=size"
        );
    }

    #[test]
    fn a_compound_that_ends_in_a_preposition_describes_or_names() {
        assert_eq!(
            phrases("The built-in tagger reads the add-on."),
            [
                "N[The built-in tagger] head=tagger stack=tagger",
                "V[reads] head=reads",
                "N[the add-on] head=on stack=add-on",
            ]
        );
    }

    #[test]
    fn a_split_infinitive_and_an_ing_auxiliary_are_not_finite() {
        assert_eq!(
            phrases("It has to always be read. Having read it, we stop."),
            [
                "V[has] head=has",
                "v[to always be read] head=read",
                "v[Having read] head=read",
                "V[stop] head=stop",
            ]
        );
    }
}
