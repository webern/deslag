# Tagger

## What the repo holds

`src/tag/origin.rs`, `src/tag/origin.rs:43-50`, `src/tag/` and `src/tag`.

## What the repo held and lacks, and the text does not send a reader to

- `src/gone.rs` was removed in 2.0. The rules moved from `src/rules/` to the tagger.
- A file every repo may have: `.github/dependabot.yml`.
- A name alone: `gone.rs`, `rules/`.
- A pattern, a template and a command: `src/*.rs`, `src/<name>.rs`, `cat src/gone.rs`.

## What the repo never held

- Another project's file: `src/go/parser.go`.
- A file that a program writes: `docs/health.json`.
- A placeholder: `docs/adr/NNN-title.md`.
- A git branch and a directory to come: `src/fix-typos`, `src/plans/`.
- A path from elsewhere: `/etc/hosts`, `~/.config/x.toml`, `https://example.com/src/a.rs`.
- A path that leaves the repo: `../other/README.md`.

To add a rule, create `src/new_rule.rs`.

## What is not prose

```
cp src/gone.rs src/lost.rs
```

```rust
// Read `src/gone.rs`.
```
