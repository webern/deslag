`repo_paths` fails a code span in prose that names a path the repository had and lacks: a file or
directory that was moved or removed after the doc was added. It names the commit. A path in the
wrong letter case fails too, and a path git never held passes.

It suits files that describe the repository as it is, such as AGENTS.md and guides. Turn it off for
plans, changelogs and reports with `off = ["repo_paths"]` in an override. `init` leaves it off.

It reads git history, so in GitHub Actions give `actions/checkout` `fetch-depth: 0`. Without it the
run warns that "repo_paths cannot read the git history" and reports wrong case alone. Run the whole
check in CI: `--diff` misses a file deleted while a doc still names it.

```toml
[md.lints.repo_paths]
```
