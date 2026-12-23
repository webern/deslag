//! Reading `.gitmodules`, git's list of the submodules of a repo, as the plain file it is.
//!
//! A submodule that is not checked out is an empty directory, so this file is all that tells a
//! walk one is there. The file is in the format of a git config. What cannot be read of it is
//! passed over.

/// The `path` of each submodule in `text`, as it is written.
pub(super) fn paths(text: &str) -> Vec<String> {
    let mut in_submodule = false;
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            let name = header.split([' ', '\t', '"', '.', ']']).next();
            in_submodule = name.is_some_and(|name| name.eq_ignore_ascii_case("submodule"));
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if in_submodule && key.trim_end().eq_ignore_ascii_case("path") {
            paths.extend(unquoted(value.trim_start()));
        }
    }
    paths
}

/// `value` without its quotes, escapes and comment, or `None` when a quote or an escape in it is
/// broken.
fn unquoted(value: &str) -> Option<String> {
    let mut text = String::new();
    // Where the text ends without the spaces after it, which count only inside quotes.
    let mut end = 0;
    let mut quoted = false;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                continue;
            }
            '#' | ';' if !quoted => break,
            '\\' => text.push(match chars.next()? {
                c @ ('"' | '\\') => c,
                'n' => '\n',
                't' => '\t',
                _ => return None,
            }),
            c => text.push(c),
        }
        if quoted || !c.is_whitespace() {
            end = text.len();
        }
    }
    text.truncate(end);
    (!quoted).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::paths;

    #[test]
    fn the_paths_are_those_of_the_submodule_sections() {
        let text = "\
[submodule \"a\"]
\tpath = vendor/a
\turl = https://example.com/path = x
[Submodule \"b\"]
  Path=\"vendor/b # b\" ; a comment
[submodule \"c\"]
\tpath = vendor/c c   # a comment
[core]
\tpath = elsewhere
";
        assert_eq!(paths(text), ["vendor/a", "vendor/b # b", "vendor/c c"]);
    }

    #[test]
    fn what_is_malformed_is_passed_over() {
        let text = "\
path = before/any/section
[submodule \"a\"
\tpath
\tpath = \"unclosed
\tpath = bad\\escape
[submodule \"b\"]
\tpath = kept
";
        assert_eq!(paths(text), ["kept"]);
        assert!(paths("\u{0}\u{1}[[[===").is_empty());
    }
}
