An `allow` entry exempts a sentence or paragraph from one lint. Only a human writes or changes one.
When text must stay as written, leave it and give the human the text and a reason. Never reword it
to pass a check.

```toml
[[md.allow]]
path = "docs/log.md"
lint = "banned_chars"
quote = "The sentence, as the file holds it."
reason = "Why it stays."
```

`lint` is `banned_chars`, `banned_phrases`, `verbs_no_nouns`, `not_at_all`, `verbs_nothing`,
`possessive_own`, `denial_tail`, `repo_paths` or `density`, whose quote is a whole paragraph or list
item. The file must hold the quote once, with a finding of the lint; only whitespace folds. A
`banned_chars` finding outside every sentence is named by `line`, its whole line. An entry that
stops holding fails the run; an agent may delete it.
