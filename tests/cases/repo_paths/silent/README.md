# Tagger

## What the repo holds

`src/tag/origin.rs`, `src/tag/origin.rs:43-50`, `src/tag/` and `src/tag`.

## What is not a path of the repo

- Another project's file: `src/go/parser.go`.
- A file of a kind its directory does not hold: `docs/health.json`, `src/tag.Reader`.
- A file every repo may have: `.github/dependabot.yml`.
- A name alone: `source.rs`, `gone/`.
- A path from elsewhere: `/etc/hosts`, `~/.config/x.toml`, `https://example.com/src/a.rs`.
- A pattern, a template and a command: `src/*.rs`, `src/<name>.rs`, `cat src/gone.rs`.
- A placeholder: `docs/NAME.md`, `docs/ADR-NNN.md`, `docs/YYYY-MM-DD-title.md`, `docs/v1.x.md`,
  `docs/my-notes.md`, `src/MyLint.rs`.
- A git branch and a directory to come: `src/fix-typos`, `src/plans/`.
- A path that leaves the repo: `../other/README.md`.

To add a rule, create `src/new_rule.rs`.

## What is not prose

```
cp src/gone.rs src/lost.rs
```

```rust
// Read `src/gone.rs`.
```
