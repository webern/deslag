`table_width` fails a Markdown table, in a file or a comment, written on a line wider than
`max_chars` characters, 100 by default. The whole line counts: its indent and any `>` or `///`.
Text that cannot fit in a narrow table goes in the prose around it.

```toml
[md.lints.table_width]
```
