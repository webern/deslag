# Agents

## Repository layout

Each path but the first is ignored and is not on disk, as in a checkout that has not been built.

```text
repo/
  src/lib.rs      <- the library
  src/generated/  <- what the build script writes
  dist/           <- what the build makes
  dist/deslag     <- the binary
  build.log       <- what the last build printed
```
