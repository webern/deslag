# Tagger

The crate starts at `src/Lib.rs`.

The tagger's entry point is `src/tag/source.rs`, and `src/tag/rules.rs:43` holds its rules.

## The reader in `src/reader.rs`

- It takes a file and a context.
- [`src/span.rs`](src/span.rs) says where each token is.
- The grammars are under `src/grammar/`.

| File | What it holds |
| ---- | ------------- |
| `./src/words.rs` | the words |
