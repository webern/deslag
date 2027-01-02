# A study of level and reading effort in LLM prose

Status: DRAFT

This is the record of a study into two faults of LLM prose: writing at the wrong level, and prose
that costs its reader too much effort. It was produced in December 2026 from ten experiments and
a reading of the research on both. It does not bind any code. `docs/design/reading-model.md` is the design drawn
from it, and cites its sections.

Every number here is from one run. The experiments used the corpus under `tests/corpus/` and its
big tier, this repository's history, and three public sets of human reading times. The scripts were
scratch work and are not in the repository. The measures that survived are in `src/profile/`, and
`deslag-corpus profile` and `deslag-corpus rated` print the results of sections 3 and 6 again.

## 1. Terms

A **particular** is a code span, a URL, a name from code or a number. A **joint** is a colon, a
semicolon, an opening parenthesis or a dash inside a sentence. A **run** is a stretch of words with no
function word in it. `d` is a difference in standard deviations, LLM less human. A correlation is
Spearman's, of ranks.

## 2. What the papers say

### 2.1 Level

1. The complaint is documented for LLM output. Sathvika, Dhar and Vaidhyanathan (arXiv:2603.21178)
   found generated architecture views "operating at the code level rather than architectural
   abstractions". One coding agent matched the expected level of detail in 0 of 22 cases.
2. Nobody has a validated measure of a document's level from its text alone. The measures with
   human validation are narrower: a comment that restates a signature can be found at an F1 of 0.95,
   while counting identifiers reached 0.42 (Khan and others, 2021).
3. A name is not a stale name. Treude and Baltes (arXiv:2606.09090) checked 18,048 references in
   agent context files and found 1.27% had vanished from the source.
4. "Abstraction" is several things that barely correlate: concreteness, how narrow a category is,
   and how much detail a sentence holds. Word lists for concreteness do not measure the complaint.
5. Cheap measures of specificity work inside one genre and fail outside it (Ko, Durrett and Li,
   2019). More detail is the right answer for some texts (Louis and Nenkova, 2011).
6. Outside software, most studies find LLM prose too generic, which is the opposite fault. Zhang
   and others (arXiv:2510.04618) name it brevity bias: a rewritten context collapses toward a short
   generic one.

### 2.2 Effort

1. Clark, Martin and Mahowald (arXiv:2610.29162) asked why LLM text is hard to understand. Against
   human text, frontier models use more rare word pairs and more stacked nouns, and drop *that*
   more often. They read it as compression. They did not measure a human reader.
2. Zamaraeva and others (arXiv:2610.10092) counted contrast frames in papers. *Rather than* rose
   about seven times from 2019 to 2026. One use in ten annoyed a reader, and two readers agreed on
   which at a kappa near 0.2.
3. Negation costs a reader when nothing earlier raised the idea being denied (Luedtke and Kaup,
   2006). A new argument costs more than a repeated one (Kintsch and van Dijk, 1978). A sentence
   that opens on something not yet given is slower (Haviland and Clark, 1974).
4. Readers often prefer LLM text, and some studies rate it easier. No study found measured human
   reading time on current LLM technical prose against human technical prose.

The citations in issue 114 all exist. Two need care: Gloaguen and others (arXiv:2602.11988) changed
their claim between versions, and Hu and others (2022) found implementation detail least wanted,
which is weaker than rejected.

## 3. The corpus, unpaired

The LLM and human files of the corpus tree, kinds matched, each repository weighing once.

| Measure                       |     d |
| ----------------------------- | ----: |
| words per sentence            | -0.05 |
| particulars per 100 tokens    | +1.04 |
| new nouns per sentence        | +0.68 |
| hedges                        | -0.89 |
| pronouns                      | -0.76 |
| negation                      | +0.89 |
| dashes                        | +1.29 |

Sentence length does not differ. The LLM files hold 8.4 particulars per 100 tokens against 4.8, and
3.45 new nouns a sentence against 2.77. They hold fewer pronouns and fewer hedges.

## 4. The same file before and after

The corpus holds files with a human version and a later version that agents edited. Agent commits
were found from the files' sidecars, and a sentence was called the agent's when an agent commit
first brought it in. This gave 105 pairs in 84 repositories. Each agent sentence was compared with
human sentences of the same file, then of the same length, then of the same section.

| Measure                        | Same file | Same length | Same section |
| ------------------------------ | --------: | ----------: | -----------: |
| longest run                    |     +1.31 |       +1.05 |        +0.58 |
| joints                         |     +1.16 |       +1.06 |        +0.61 |
| code spans                     |     +1.02 |       +1.17 |        +0.53 |
| new nouns per sentence         |     +0.92 |       +0.56 |        +0.33 |

What survives every control is packing: runs, joints, code spans. What does not survive is
part-of-speech density: the share of function words differs by -0.60 in the same file and by
nothing in the same section, so half of it is topic. Counts of things differ by +0.07. Idea density, clauses of *that* and
*because*, and given-before-new openings showed no difference. Noun stacks and the words before the
verb were not significant at equal length.

A reader of the pairs named faults that no measure caught: a thing named as if the reader knew it,
a mechanism given where a consequence was wanted, facts with no order of importance.

## 5. This repository's design docs

Until they were removed, this repository kept as-built design docs that LLMs wrote and updated in
each pull request: 16 docs, 125 versions, 109 edits. Five claims of issue 114 were tested on them.

| Claim                                   | Result                                                        |
| --------------------------------------- | ------------------------------------------------------------- |
| The docs sit at a low level             | Yes, from the first draft: 11.5 particulars per 100 tokens.   |
| Detail accretes with each edit          | Weakly: 11.5 rose to 12.9.                                    |
| At the budget, reasons go first         | Partly: a sentence with no particular was cut at 1.8 the odds |
| Detail goes stale                       | No: one name of about 650. The cost was upkeep.               |
| Levels mix inside a paragraph           | In a quarter of paragraphs, from the start.                   |

The owner's `deslag.desired.md` sits at 1.5 to 3.0. Of 125 versions, 73 were within 5% of their byte
budget. Density rose there by cutting the lighter sentences and rewriting the rest denser: words
per particular fell from 5.81 to 5.45.

Detail in one sentence told a sentence about intent from a sentence about mechanics at an AUC of
0.58, with one reader who was not blind. The rate is a thermometer for a section or a document.

## 6. Blind ratings of paragraphs

Three language models, two of one model and one of another, each rated 120 paragraphs: 60 from
human files and 60 from LLM files, each shown alone with no label. They rated effort and level from
1 to 5 and named causes. These ratings are silver.

The raters agreed at 0.85 to 0.89 on effort and 0.78 to 0.88 on level. LLM paragraphs had a mean
effort of 2.89 against 1.79. Of the 60 LLM paragraphs, 17 were rated 4 or more, against 1 human
one. Mean level was close, 2.71 against 2.95, but 23% of LLM paragraphs mixed levels against 2%.

How well each group of measures ranked the paragraphs, cross-validated:

| Measures                       | Effort | Level |
| ------------------------------ | -----: | ----: |
| sentence length alone          |   0.23 |     - |
| classic readability formulas   |   0.22 |     - |
| syntax                         |   0.06 |     - |
| particulars                    |   0.32 |  0.55 |
| compression: runs and joints   |   0.40 |     - |
| reference: new and lone terms  |   0.36 |     - |
| all                            |   0.55 |  0.59 |

The causes the raters named most were an unresolved reference, many new terms at once, and
particulars. The raters did not see the surrounding text, which inflates the first.

## 7. Human reading time

Three public sets of human reading times were fitted: Natural Stories, Provo and OneStop. None is
technical prose.

1. Word length and word frequency from a table of 10,000 to 30,000 words carried 91% to 96% of
   what the fullest model explained.
2. Measures from a parser did not add anything once those were in, and neither did tables of
   word pairs at the scale of a sentence.
3. The surprisal of a neural language model added 1.5 to 3.2 points of explained variance.
4. A long sentence is not read more slowly per word.
5. From 20% to 41% of the reliable variance stayed unexplained. For OneStop's simplified texts the
   cheap measures predicted 2.3 of the 11.5 ms a word that readers saved.

The frequency list used for this was `wordfreq`, whose terms do not allow it to be shipped here. A
table built from the human files of the corpus would stand in for it.

## 8. How much syntax

Four depths of syntax were scored against gold trees of two treebanks, the English Web Treebank and
GUM, on 19 measures of a sentence, with length held constant and deslag's tags as input.

| Reader                           | EWT  | GUM  | GUM, technical |
| -------------------------------- | ---: | ---: | -------------: |
| counts of tags                   | 0.59 | 0.59 |           0.57 |
| a chunker                        | 0.62 | 0.62 |           0.61 |
| a chunker and one-pass attacher  | 0.67 | 0.68 |           0.68 |
| a small trained parser           | 0.70 | 0.67 |           0.66 |

A trained parser of 4.85 MB was not better than rules outside the treebank it was trained on.
`src/phrase/` scores an F1 of 0.88 on base noun phrases of the English Web Treebank and 0.89 on
GUM. A 4-noun stack is found at a precision near 0.5, and "8 words before the main verb" at 0.27 to
0.60, so neither can carry a lint from a chunker alone.

## 9. Six edits, four instructions

An LLM wrote a design doc for `src/glob/` as it stood at an old commit, then folded in six real
changes to that code, one at a time, seeing only the doc and the diff. Four arms, two chains each,
56 agents in all.

| Arm                                  | Particulars per 100 tokens | Bytes at the end |
| ------------------------------------ | -------------------------: | ---------------: |
| no instruction                       |                8.6 to 10.0 |           14,000 |
| told to stay at the level of design  |                 0.3 to 0.3 |           11,900 |
| a budget of 2,500 bytes              |                8.5 to 12.7 |            2,500 |
| both                                 |                 0.6 to 1.0 |            2,500 |

The instruction held for six edits. Issue 114 says instructions do not fix this, and for a fresh
agent given the rule at every edit, they did. The budget alone raised density by half, and words
per particular fell from 10.8 to 6.9.

Two blind judges of different models scored the first and last doc of each chain, 16 docs. They
agreed at 0.74 to 0.94. Overall quality from 1 to 5: both instructions 4.75 then 4.0, level alone
4.5 then 4.0, budget alone 3.0 then 2.75, neither 2.25 then 2.0. Effort rose with the edits in
every arm. Over the 16 docs, particulars per 100 tokens ranked against judged level at -0.79 and
against judged upkeep at +0.69.

`deslag-corpus profile --file` gives the same reading of those docs from `src/profile/`: 9.1 then
11.4 with no instruction, 0.1 with the level instruction, 14.6 under the budget alone.

## 10. Terms a document never introduces

Two language models of different kinds each read 24 whole files, 12 human and 12 LLM, from top to
bottom, and listed each term the file used as if its reader knew it: a name of the project's own
that the file had not explained by its first use. One listed 48 terms and the other 35, and 30 of
the first reader's were on the second's list. LLM files held 3.4 such terms a file by one reader
and 2.5 by the other. Human files held 0.6 and 0.4.

Three signals that the ledger can read were tried against those lists, over 2,429 first mentions.

| Signal at a term's first mention                         | Marked by both readers |
| -------------------------------------------------------- | ---------------------: |
| any first mention                                        |                   2.8% |
| opens with *the*, *this* or another definite word        |                   1.6% |
| followed by *is*, *are*, a colon or a dash               |              0% to 1% |
| a word under three other repositories use, with no cue   |                   6.5% |
| a phrase at most one other repository writes, no cue     |                   3.3% |

A definite first mention does not mark an unintroduced term. A defining cue does clear a term. Rare
words are marked about twice as often as the rest.

No rule built from these is a lint. The rare phrases found 15 of the first reader's 48 terms among
335 phrases, and either reader had marked 19 of the 335. The terms they missed are common words
used as a local name, such as *contract*, *evidence* and *policy*.

The count of rare phrases does differ by author, 229 in the LLM files against 106 in the human
ones, so it may serve as a rate over a file where it fails as a finding about one term.

## 11. Three edits by the session that made the change

Section 9 gave each edit to a fresh agent. Here one agent implemented three changes to the same
code in its own session, and updated the design doc after each. The doc it started from was at the
level of design and defined its vocabulary.

Five arms, three runs each: a fresh agent an edit as
in section 9, the same session with nothing more, the same session told to stay at the level of
design, and the same session under a byte budget with each of two messages. The second message
adds, to the first, that room is made by taking content out and never by compressing sentences.

| Arm                          | Particulars per 100 tokens | Level | Effort | Upkeep | Quality |
| ---------------------------- | -------------------------: | ----: | -----: | -----: | ------: |
| the doc they started from    |                        0.3 |   3.0 |    1.0 |    2.0 |     3.5 |
| fresh agent an edit          |                        1.0 |   2.2 |    3.0 |    4.0 |     2.8 |
| same session                 |                        0.6 |   2.2 |    2.5 |    3.5 |     3.2 |
| same session, told the level |                        0.2 |   3.2 |    2.0 |    2.3 |     4.3 |
| same session, first message  |                        0.4 |   3.3 |    2.0 |    1.7 |     3.3 |
| same session, second message |                        0.5 |   3.7 |    1.2 |    1.5 |     4.2 |

The last four columns are the means of two blind judges of different models, from 1 to 5, over
the final docs. They agreed at 0.64 on level, 0.78 on effort, 0.85 on upkeep and 0.21 on quality.

The session that made the change did not write a lower doc than the fresh agent. Every arm stayed
near the level of the doc it was given, which suggests a doc that is already at the level of design
holds its writer there.

With no budget the doc grew from 3,900 bytes to about 6,900 in three
edits, and the judges placed it lower and costlier to keep. Both messages held the doc to its
4,200 bytes. Under the first, both judges found compressed sentences without being asked. Under
the second, effort was 1.2 against 2.0.

## 12. Limits

1. Every rating is by a language model. The owner has not rated a paragraph. The lists of
   section 10 are by language models too.
2. The edit experiments are two or three runs an arm, one subsystem, one model. Section 11 began
   from a good doc and did not test a poor one, and its judges agreed little on quality.
3. The as-built history is one repository and one family of writers.
4. The corpus's human files predate 2022 and its LLM files do not, so time and authorship are
   confounded in section 3. Section 4 removes that for 105 pairs.
5. No experiment measured a human reading LLM technical prose.
6. Two gold definitions and one parser constraint in section 8 were corrected after test output
   was seen. The chunker's rules were not.
