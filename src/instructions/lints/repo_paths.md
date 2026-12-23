`repo_paths` fails a code span in prose that names a file the repository lacks, in a directory that
holds files of its kind: `src/parser/lexer.rs`, where `src/parser/` holds `.rs` files. A path in the
wrong letter case fails too. A name alone, a placeholder such as `docs/NAME.md` and a path git
ignores pass.

It suits files that describe the repository as it is, such as AGENTS.md, skills and guides. A plan, a
changelog or a dated report names files that are not there yet or any more, so turn it
off for those with `off = ["repo_paths"]` in an override. Run the whole check in CI: `--diff` misses
a file deleted while a doc still names it.

```toml
[md.lints.repo_paths]
```
