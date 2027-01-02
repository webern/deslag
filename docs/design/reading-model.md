# The reading model

Status: DRAFT

This is the design of the foundation deslag needs before it can find two faults of LLM prose: a
document written at the wrong level, and prose that costs a reader too much effort. It was produced
from the study in `docs/design/reading-study.md`, which holds the experiments and the sources. It
binds `src/phrase/`, `src/ledger/`, `src/profile/` and the `profile` and `rated` commands of
`deslag-corpus`. It does not bind a lint.

## 1. Background

deslag reads a file into blocks, sentences and tokens, and its tagger gives each word a part of
speech. Every lint it has today looks for a construction inside one sentence, or counts something
simple about one file: its bytes, a paragraph's characters, its bold spans. A finding is an
instruction to the LLM that wrote the text.

Two complaints do not fit that shape.

- Issue 114: an LLM asked for a design writes down the implementation. The document names every
  function, path and constant, goes stale with the next change, and never says what the design is.
- Issue 62 and its neighbours, 16 and 57: LLM prose is tiring. The reader re-reads sentences that
  are each grammatical and each of ordinary length.

Two earlier rules tried to reach these by counting. `list_growth` judged a change by how many items
a list gained, and was removed. A rule for stale counts found the count and could not tell a count
that goes stale from the size of a fixed set. Both counted something real. Neither had a model of
what the text was about, so neither could say when the count mattered.

### 1.1 Glossary

| Term           | Meaning                                                                                  |
| -------------- | ---------------------------------------------------------------------------------------- |
| particular     | A code span, a URL, a name from code, or a number: something the code or machine holds.  |
| term           | Something a document can mention again: a noun, or a name written as code.               |
| mention        | One place a term is written.                                                             |
| new term       | The first mention of a term in a document.                                               |
| dropped term   | A new term the document never mentions again.                                            |
| stack          | A run of nouns that ends at a phrase's head, as in "corpus image digest".                |
| run            | A stretch of words with no function word in it.                                          |
| joint          | A colon, semicolon, opening parenthesis or dash that bolts an aside onto a sentence.     |
| packed         | Said of a sentence that holds three particulars or more.                                 |
| level          | Where the things a text refers to live: in the code, in the design, or nowhere.          |
| load           | What a text makes its reader hold in mind before it resolves.                            |
| rate           | A count over a span of text, divided by the span's tokens or sentences.                  |
| silver, gold   | Ratings by language models are silver. Ratings by the owner are gold.                    |

## 2. Problem

Level and load are not properties of a word or of a sentence. The study measured this from several
sides, and four results shape the design.

1. Sentence length, readability formulas and syntax do not carry the complaint. LLM and human
   sentences in the corpus are the same length. Against blind ratings of effort, length and the
   formulas each rank paragraphs at a correlation near 0.2, and syntax near 0.1.
2. A sentence cannot be judged alone. Detail in one sentence told a design sentence from a
   mechanics sentence barely better than chance, and two annoyed readers rarely agree on which
   sentence annoyed them. The same measures are stable over a paragraph and strong over a document.
3. Detail is right in some files. A reference page should mirror the code. A changelog names
   functions. The same rate that is a fault in a design doc is the purpose of an API page.
4. A length budget makes it worse. Given a byte budget and six real code changes to fold in, an
   LLM raised its particulars per 100 tokens by half: it kept the names and cut the words around
   them. `max_size_bytes` caps length, and compression is the cheapest way under a cap.

One result points at the remedy. The same LLM, told at each edit to describe the design and leave
the particulars to the code, held its level through all six edits. A lint whose message is that
instruction, fired when a measured budget is passed, is enough. The missing piece is the measure.

## 3. Solution

Both faults are failures of reference. A sentence points at things, and a reader has to find each
thing it points at.

- Level is where those things live. A particular lives in the code, and only someone who has
  the code open can check it. A term the document defined lives in the design. A word that fits
  any project lives nowhere. A design doc at the wrong level is one whose sentences point into the
  code.
- Load is how much pointing a sentence does before it helps. Each new term is something to
  hold. A term that is never used again was held for no return. Words packed with no function
  words between them leave the reader to work out how they relate.

So the foundation is a small model of what a text refers to, in layers. Each layer is a pass over
the one below it, and none of them is a parser or a language model.

```text
lints            a budget per glob, judged over a paragraph, a section or a file
  profile        per sentence: particulars, new terms, dropped terms, runs, joints, stacks
    ledger       every term and mention, in order; which mention is the first
      phrases    noun phrases with their stacks, verb groups
        tags     the tagger deslag has
```

What a lint built on this looks like, for a design doc with a budget of 3 particulars per 100
tokens:

```text
docs/design/walk.md: 11.0 particulars per 100 tokens, over the budget of 3
  This file describes a design. Say what each part is for and how the parts relate.
  Leave names of functions, paths, flags and constants to the code, which states them exactly.
  The densest sections: "4.2 The tree" (19.4), "4.5 Glob compilation" (17.1)
```

Three rules hold for everything built on the model.

1. Rates over spans, compared with a budget. No lint judges one sentence by a rate. The owner
   sets the budget per glob, as with `max_size_bytes`, and a reference page need not be given one.
2. Components, and never one score. Level and load are reported as their separate rates. A
   blended score would hide which instruction the writer needs.
3. An exam before a lint. A measure becomes a lint only after it moves with what readers said
   of rated paragraphs, and separates LLM files from human files with each repository weighing
   once. `deslag-corpus rated` and `deslag-corpus profile` print those two results.

## 4. Design

### 4.1 Phrases

`src/phrase/` reads each tagged sentence left to right and takes the longest noun phrase or verb
group that starts at each word. A noun phrase has a head, its last noun, and a stack, the run of
nouns that ends at the head. A verb group is finite when it can carry a clause.

The chunker does not attach phrases to each other. The study compared four depths of syntax
against gold trees. A chunker recovers most of what a small trained parser does once deslag's tags
are the input, and the measures that need attachment did not move with reader effort. Scored
against two treebanks, the chunker finds base noun phrases at an F1 of 0.88 to 0.90. About half of
its wrong spans come from a wrong tag, which no chunker rule can repair.

The verb form is read from position. The lexicon gives `rejected` the same features in "was
rejected" and "it rejected", so the chunker decides from what stands before and after the word.

### 4.2 Ledger

`src/ledger/` walks the noun phrases in file order and records a mention for every noun of a stack
and for an owner such as "the walk's". A term is matched by its folded text, a plural as its
singular, by a stem of its spelling. The ledger does not read meaning: two words for one thing are two terms.

A term is a particular or a word. This split is the level signal. It is also where later layers
attach: a particular can be looked up in the walked tree, and a word can be looked up in a
frequency table.

### 4.3 Profile

`src/profile/` gives each sentence its counts and sums them over any range of sentences. A
sentence is counted when it is prose of three tokens or more. Headings, table cells and labels are
read by the ledger and left out of the sums.

The rates, with what the exam says of each. The ratio is LLM files over human files in the corpus
tree. The two correlations are with the mean silver rating of 120 paragraphs.

| Rate                                   | Family | Ratio | With effort | With level |
| -------------------------------------- | ------ | ----: | ----------: | ---------: |
| words per sentence                     | length |  1.03 |        0.15 |       0.18 |
| particulars per 100 tokens             | level  |  1.31 |        0.30 |      -0.58 |
| share of sentences with a particular   | level  |  1.16 |        0.20 |      -0.40 |
| share of sentences that are packed     | level  |  2.04 |        0.36 |      -0.49 |
| dropped terms per sentence             | load   |  1.14 |        0.17 |      -0.17 |
| new terms per sentence                 | load   |  1.20 |        0.12 |      -0.06 |
| longest run per sentence               | load   |  1.27 |        0.30 |      -0.20 |
| joints per sentence                    | load   |  2.40 |        0.38 |      -0.16 |
| share of words that are function words | load   |  0.85 |       -0.21 |       0.13 |
| share of sentences that are stacked    | load   |  1.14 |        0.08 |      -0.29 |

The level family passes the exam. Particulars per 100 tokens ranks paragraphs by level at -0.58,
and whole documents at -0.79 against blind judges. The load family is weaker: its best rates reach
0.30 to 0.38, and inside the human paragraphs they fall to 0.08 or less. Load needs the layers of 4.5 before
it can carry a lint.

Reading a file's phrases, ledger and profile adds about a fifth to the time of reading and tagging
it, which leaves the whole well inside the bound of 5 MB a second.

### 4.4 The exam

`tools/corpus/rated.tsv` lists paragraphs of the corpus tree by path and byte range, each with
three readers' ratings of effort and of level, from 1 to 5. The file does not hold a fixture's text.
`deslag-corpus rated` measures each paragraph inside its file, so a term the file introduced
earlier is not new, and prints the rank correlation of every rate with the ratings.

The ratings in the file are silver. Three language models read each paragraph alone and blind.
They agree with each other at 0.78 to 0.89, which says the rubric can be followed. It does not say
the owner agrees. Gold ratings of the same paragraphs replace them without a change to the command.

`deslag-corpus profile` prints each rate for the two sides of a comparison, by repository, with an
interval from drawing repositories again. With `--file` it prints the rates of any Markdown file,
which is how to read a document of this repository against a budget before a lint exists.

### 4.5 Layers the model leaves room for

Each of these attaches to the ledger or the profile and changes neither.

- Resolution. A particular that names a path can be checked against the tree `repo_layout`
  walks. A particular that is found in neither the tree nor the file is one the reader cannot resolve.
- Roles. A particular in a definition, or at a boundary such as a command to run, is one a
  reader needs. A particular that is the subject of a step is mechanics. The study found this
  difference by eye and no measure captured it.
- Frequency. A table of word frequency, built from the human files of the corpus, tells a
  common word from an insider's word. Word length and frequency carried over nine tenths of what
  the best model of human reading time explained, and the table is under 200 KB.
- Introductions. A term a file uses and never explains costs its reader more than a particular
  does, and LLM files hold about six times as many as human ones. No signal of a first mention
  finds them well. A rate of rare phrases over a file is what the study leaves standing.
- Sections. A file may be written for its reader first and carry a section of implementation
  detail after. A budget that can be set for a section lets that section be dense.
- History. With the base revision deslag already reads, a lint can say that a change raised a
  file's rate, which is the edit that turns a design into a transcript of the code.

### 4.6 What the model does not do

It does not parse, and it does not predict words. Parser measures added nothing to reading time
once length and frequency were in, and the surprisal of a language model added little for its
cost. It does not score a sentence. It does not know what a file is for: the owner's globs say
that.

It can be gamed toward the opposite fault. A writer told only to cut particulars can write
generic prose, which most research on LLM text finds is the usual failure outside software. The
message of a level lint therefore asks for purpose, relations and reasons, and a later rate should
count reasons kept, so that cutting them is not the cheap way under the budget.

## 5. Plan

Each step is one pull request, and each leaves `make ci-fast` passing.

1. This document and the study.
2. `src/phrase/`.
3. `src/ledger/`.
4. `src/profile/`, and `deslag-corpus profile`.
5. `tools/corpus/rated.tsv`, and `deslag-corpus rated`.
6. Gold ratings by the owner of the rated paragraphs, in place of the silver ones.
7. A level lint, off by default: a budget of particulars per 100 tokens per glob, judged over a
   file and reported with its densest sections. Its message is the instruction of section 3.
8. The frequency table and resolution of 4.5, then the exam again for the load family.
9. A load lint, if a load rate then passes the exam inside the human paragraphs as well as across
   the labels.
