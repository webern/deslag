`repo_layout` fails a file without a short, true index of the repository, one `path  <- what it
holds` line per entry. It suits AGENTS.md alone, so turn it on in an override. The empty table asks
for a `Repository layout` section of 5 to 15 entries, each line at most 100 characters. A path must
be in the letter case the repository has. One that is ignored passes, built or not. An empty
directory, or one whose files are all ignored, counts as missing.

```toml
[[md.overrides]]
globs = ["/AGENTS.md"]
lints.repo_layout = { min_entries = 5, max_entries = 15 }
```
