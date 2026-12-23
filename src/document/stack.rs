//! How a file is read into a [`Document`]: which reader, and what it needs to read again.

use super::region::Markup;
use super::{
    Document, Surface, cpp_regions, fence, go_regions, make_regions, plain, python_regions,
    rust_regions, shell_regions, toml_regions, yaml_regions,
};

/// Names a language whose comments are read. The region readers, the skip list and [`Fences`] use
/// it: each language has its own lists of directives and line rules that are not prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// Rust.
    Rust,
    /// C and C++.
    Cpp,
    /// TOML.
    Toml,
    /// GNU make.
    Make,
    /// YAML.
    Yaml,
    /// Python.
    Python,
    /// Go.
    Go,
    /// The shell: sh, bash and zsh.
    Shell,
}

impl Language {
    /// Its name as `deslag explain` prints it, such as `cpp`.
    fn name(self) -> &'static str {
        match self {
            Language::Rust => "rust",
            Language::Cpp => "cpp",
            Language::Toml => "toml",
            Language::Make => "make",
            Language::Yaml => "yaml",
            Language::Python => "python",
            Language::Go => "go",
            Language::Shell => "shell",
        }
    }

    /// Whether a fence of this language has comments of `surface`. Every language has plain
    /// comments, and some have doc comments too, such as the docstrings of Python.
    fn reads(self, surface: Surface) -> bool {
        match self {
            Language::Rust | Language::Cpp | Language::Python | Language::Go => true,
            Language::Toml | Language::Make | Language::Yaml | Language::Shell => {
                surface == Surface::Comment
            }
        }
    }
}

/// The fenced code in Markdown that is read for its comments, as the [`Reader`] of its language
/// reads a file. The default does not read a fence. The Markdown of a doc comment does not read
/// fences, so the comments in a fence hold no fence of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fences {
    /// The languages read. A fence is of the language its info string names.
    pub languages: Vec<Language>,
    /// The kinds of comment to read in them.
    pub surfaces: Vec<Surface>,
}

impl Fences {
    /// Every language whose fenced code `[md]` reads by default, and both kinds of comment in each:
    /// what it reads when its config names no `fences`. TOML has the comment surface only, and the
    /// doc comment surface does not read a fence of it. A fence of any other language is read only
    /// when a `Fences` names it.
    pub fn all() -> Fences {
        Fences {
            languages: vec![Language::Rust, Language::Cpp, Language::Toml],
            surfaces: vec![Surface::DocComment, Surface::Comment],
        }
    }
}

/// A kind of text a document can be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reader {
    /// Markdown, with its frontmatter, and the comments of the code in the `fences` it reads.
    Markdown {
        /// Which fenced code to read.
        fences: Fences,
    },
    /// Plain text, such as the text of a comment.
    Plain,
    /// A Rust file: the comments of the `surfaces` it is read for, each as a region of prose.
    Rust {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A C or C++ file: the comments of the `surfaces` it is read for, each as a region of prose.
    Cpp {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A TOML file: the `#` comments, as a region of prose for each run of them.
    Toml {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A Makefile: the `#` comments that make strips, as a region of prose for each run of them.
    Make {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A YAML file: the `#` comments, as a region of prose for each run of them.
    Yaml {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
        /// Whether to read the shell comments in `run: |` blocks as well.
        run_blocks: bool,
    },
    /// A Python file: the `#` comments, a region of prose for each run of them, and the docstrings,
    /// a region for each.
    Python {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A Go file: the comments of the `surfaces` it is read for, each as a region of prose.
    Go {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
    /// A shell script: the `#` comments, as a region of prose for each run of them.
    Shell {
        /// The kinds of comment to read. The rest of the file is not read.
        surfaces: Vec<Surface>,
    },
}

impl Reader {
    /// What reads the text of a region of `surface`, which is fixed by the reader and the surface
    /// and by nothing else. A Rust doc comment is Markdown. Every other comment is plain, a doc
    /// comment of another language too: its syntax is not Markdown, which would read a diagram in a
    /// C comment as prose.
    pub(crate) fn markup(&self, surface: Surface) -> Markup {
        match (self, surface) {
            (Reader::Markdown { .. }, _) | (Reader::Rust { .. }, Surface::DocComment) => {
                Markup::Markdown
            }
            (Reader::Plain, _)
            | (Reader::Rust { .. }, Surface::Comment)
            | (
                Reader::Cpp { .. }
                | Reader::Toml { .. }
                | Reader::Make { .. }
                | Reader::Yaml { .. }
                | Reader::Python { .. }
                | Reader::Go { .. }
                | Reader::Shell { .. },
                _,
            ) => Markup::Plain,
        }
    }
}

/// The least of a document that a lint runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// The file as a whole.
    File,
    /// Sentences, with their tokens and tags.
    Sentences,
    /// Any prose.
    Text,
}

/// What a [`Document`] is read with: owned data, cloned into each document so that it can read an
/// edited source the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    outer: Reader,
}

impl Stack {
    /// A stack whose outermost reader is `outer`.
    pub fn new(outer: Reader) -> Stack {
        Stack { outer }
    }

    /// Reads `source` into the first layer only: blocks, pieces, spans and points. The tokens,
    /// sentences and tags are left to [`Stack::document`], which a re-read to compare shapes does
    /// not need.
    pub(crate) fn read<'a>(&self, source: &'a str) -> Document<'a> {
        match &self.outer {
            Reader::Markdown { fences } => fence::read(self, fences, source),
            Reader::Plain => plain::read(self, source),
            Reader::Rust { surfaces } => rust_regions::read(self, surfaces, source),
            Reader::Cpp { surfaces } => cpp_regions::read(self, surfaces, source),
            Reader::Toml { surfaces } => toml_regions::read(self, surfaces, source),
            Reader::Make { surfaces } => make_regions::read(self, surfaces, source),
            Reader::Yaml {
                surfaces,
                run_blocks,
            } => yaml_regions::read(self, surfaces, *run_blocks, source),
            Reader::Python { surfaces } => python_regions::read(self, surfaces, source),
            Reader::Go { surfaces } => go_regions::read(self, surfaces, source),
            Reader::Shell { surfaces } => shell_regions::read(self, surfaces, source),
        }
    }

    /// What reads the text of a region of `surface`.
    pub(crate) fn markup(&self, surface: Surface) -> Markup {
        self.outer.markup(surface)
    }

    /// Whether a document read with this stack has what `need` asks for. Markdown has all of it.
    /// Plain text is prose, so it has sentences and text, but it is no file of its own. A code file
    /// has what the markup of any of its surfaces gives, and is never the file.
    pub(crate) fn provides(&self, need: Need) -> bool {
        match (&self.outer, need) {
            (Reader::Markdown { .. }, _) => true,
            (Reader::Plain, Need::Sentences | Need::Text) => true,
            (Reader::Plain, Need::File) => false,
            (
                Reader::Rust { surfaces }
                | Reader::Cpp { surfaces }
                | Reader::Toml { surfaces }
                | Reader::Make { surfaces }
                | Reader::Yaml { surfaces, .. }
                | Reader::Python { surfaces }
                | Reader::Go { surfaces }
                | Reader::Shell { surfaces },
                _,
            ) => surfaces
                .iter()
                .any(|surface| self.markup(*surface).provides(need)),
        }
    }

    /// What `need` asks for and what gives it, for a message about a section.
    pub(crate) fn asks(&self, need: Need) -> String {
        match need {
            Need::File => "the whole file, which only [md] reads".to_string(),
            Need::Sentences | Need::Text => match self.outer {
                Reader::Toml { .. }
                | Reader::Make { .. }
                | Reader::Yaml { .. }
                | Reader::Shell { .. } => "prose, which the comment surface gives".to_string(),
                _ => "prose, which the doc_comment and comment surfaces give".to_string(),
            },
        }
    }

    /// What this stack reads, for a message: the surfaces of a code file, or the format.
    pub(crate) fn reads(&self) -> String {
        match &self.outer {
            Reader::Markdown { .. } => "Markdown".to_string(),
            Reader::Plain => "plain text".to_string(),
            Reader::Rust { surfaces }
            | Reader::Cpp { surfaces }
            | Reader::Toml { surfaces }
            | Reader::Make { surfaces }
            | Reader::Yaml { surfaces, .. }
            | Reader::Python { surfaces }
            | Reader::Go { surfaces }
            | Reader::Shell { surfaces } => match surfaces.as_slice() {
                [] => "no surface".to_string(),
                [only] => format!("the {} surface", only.name()),
                several => {
                    let names: Vec<&str> = several.iter().map(|surface| surface.name()).collect();
                    format!("the surfaces {}", names.join(" and "))
                }
            },
        }
    }

    /// What this stack reads and with what, for `deslag explain`: each surface of a code file with
    /// the markup that reads it, and the code inside the file whose comments are read too.
    pub(crate) fn reads_as(&self) -> String {
        match &self.outer {
            Reader::Markdown { fences } => {
                // Surfaces that the same languages read are named together. A language that
                // does not read a surface, such as the doc comment of TOML, is left out.
                let mut groups: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
                for surface in &fences.surfaces {
                    let languages: Vec<&str> = fences
                        .languages
                        .iter()
                        .filter(|language| language.reads(*surface))
                        .map(|language| language.name())
                        .collect();
                    if languages.is_empty() {
                        continue;
                    }
                    match groups.iter_mut().find(|(_, seen)| *seen == languages) {
                        Some((names, _)) => names.push(surface.name()),
                        None => groups.push((vec![surface.name()], languages)),
                    }
                }
                let reads: Vec<String> = groups
                    .iter()
                    .map(|(surfaces, languages)| {
                        format!(
                            "the {} of {} fences",
                            surfaces.join(" and "),
                            languages.join(", ")
                        )
                    })
                    .collect();
                if reads.is_empty() {
                    Markup::Markdown.name().to_string()
                } else {
                    format!("{}, and {}", Markup::Markdown.name(), reads.join(" and "))
                }
            }
            Reader::Plain => Markup::Plain.name().to_string(),
            Reader::Rust { surfaces }
            | Reader::Cpp { surfaces }
            | Reader::Toml { surfaces }
            | Reader::Make { surfaces }
            | Reader::Yaml { surfaces, .. }
            | Reader::Python { surfaces }
            | Reader::Go { surfaces }
            | Reader::Shell { surfaces }
                if surfaces.is_empty() =>
            {
                "nothing".to_string()
            }
            Reader::Rust { surfaces }
            | Reader::Cpp { surfaces }
            | Reader::Toml { surfaces }
            | Reader::Make { surfaces }
            | Reader::Yaml { surfaces, .. }
            | Reader::Python { surfaces }
            | Reader::Go { surfaces }
            | Reader::Shell { surfaces } => {
                let each: Vec<String> = surfaces
                    .iter()
                    .map(|surface| {
                        format!("{} as {}", surface.name(), self.markup(*surface).name())
                    })
                    .collect();
                let scripts = match self.outer {
                    Reader::Yaml {
                        run_blocks: true, ..
                    } => ", with the shell comments of run blocks",
                    _ => "",
                };
                format!("{}{scripts}", each.join(", "))
            }
        }
    }

    /// Reads `source` into every layer.
    pub fn document<'a>(&self, source: &'a str) -> Document<'a> {
        self.read(source).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_holds_every_language_and_both_surfaces() {
        let all = Fences::all();
        // A match with no wildcard, so a new variant is not compiled until it is listed here, and
        // the test then fails until `Fences::all` lists it, or says here that it does not.
        for language in [
            Language::Rust,
            Language::Cpp,
            Language::Toml,
            Language::Make,
            Language::Yaml,
            Language::Python,
            Language::Go,
            Language::Shell,
        ] {
            match language {
                Language::Rust | Language::Cpp | Language::Toml => {
                    assert!(all.languages.contains(&language));
                }
                // `[md]` cannot name a make fence, so a default that read one would be a change of
                // meaning for every config.
                Language::Make => assert!(!all.languages.contains(&language)),
                // A fence of YAML is read only when a config names it, as the default `fences`
                // of `[md]` is what every config without one reads.
                Language::Yaml => assert!(!all.languages.contains(&language)),
                // Nor of Python, which `[md]` cannot name.
                Language::Python => assert!(!all.languages.contains(&language)),
                // Nor of Go, which `[md]` cannot name.
                Language::Go => assert!(!all.languages.contains(&language)),
                // Nor of the shell, which `[md]` cannot name.
                Language::Shell => assert!(!all.languages.contains(&language)),
            }
        }
        for surface in [Surface::DocComment, Surface::Comment] {
            match surface {
                Surface::DocComment | Surface::Comment => assert!(all.surfaces.contains(&surface)),
            }
        }
        assert_eq!(all.languages.len(), 3);
        assert_eq!(all.surfaces.len(), 2);
    }

    #[test]
    fn read_gives_the_first_layer_and_document_every_layer() {
        let source = "One sentence here. Another follows.\n";
        let markdown = Reader::Markdown {
            fences: Fences::default(),
        };
        for outer in [markdown, Reader::Plain] {
            let stack = Stack::new(outer.clone());
            let first = stack.read(source);
            let whole = stack.document(source);
            assert_eq!(first.pieces, whole.pieces, "{outer:?}");
            assert!(
                first.tokens.is_empty() && first.sentences.is_empty(),
                "{outer:?}"
            );
            assert!(
                !whole.tokens.is_empty() && whole.sentences.len() == 2,
                "{outer:?}"
            );
        }
    }

    #[test]
    fn a_document_keeps_the_stack_that_read_it() {
        let stack = Stack::new(Reader::Plain);
        let document = stack.document("- an item\n");
        assert_eq!(document.stack, stack);
        assert_eq!(
            Document::markdown("x\n").stack,
            Stack::new(Reader::Markdown {
                fences: Fences::default()
            })
        );
    }

    #[test]
    fn a_code_file_provides_what_any_of_its_surfaces_gives_and_never_the_file() {
        let rust = |surfaces: &[Surface]| {
            Stack::new(Reader::Rust {
                surfaces: surfaces.to_vec(),
            })
        };
        let docs = rust(&[Surface::DocComment]);
        let comments = rust(&[Surface::Comment]);
        let both = rust(&[Surface::DocComment, Surface::Comment]);

        for need in [Need::Sentences, Need::Text] {
            assert!(docs.provides(need) && both.provides(need), "{need:?}");
        }
        assert!(comments.provides(Need::Sentences) && comments.provides(Need::Text));
        assert!(!both.provides(Need::File));
        assert!(!rust(&[]).provides(Need::Text));
    }

    #[test]
    fn what_a_code_file_provides_follows_the_markup_of_its_surfaces_and_not_the_surfaces() {
        let cpp = |surfaces: &[Surface]| {
            Stack::new(Reader::Cpp {
                surfaces: surfaces.to_vec(),
            })
        };
        for surfaces in [
            &[Surface::DocComment][..],
            &[Surface::Comment],
            &[Surface::DocComment, Surface::Comment],
        ] {
            let stack = cpp(surfaces);
            assert!(stack.provides(Need::Sentences) && stack.provides(Need::Text));
            assert!(!stack.provides(Need::File));
        }
        assert!(!cpp(&[]).provides(Need::Text));
        for (reader, surface, markup) in [
            (
                Reader::Markdown {
                    fences: Fences::default(),
                },
                Surface::Comment,
                Markup::Markdown,
            ),
            (Reader::Plain, Surface::DocComment, Markup::Plain),
            (
                Reader::Rust { surfaces: vec![] },
                Surface::DocComment,
                Markup::Markdown,
            ),
            (
                Reader::Rust { surfaces: vec![] },
                Surface::Comment,
                Markup::Plain,
            ),
            (
                Reader::Cpp { surfaces: vec![] },
                Surface::DocComment,
                Markup::Plain,
            ),
            (
                Reader::Cpp { surfaces: vec![] },
                Surface::Comment,
                Markup::Plain,
            ),
        ] {
            assert_eq!(reader.markup(surface), markup, "{reader:?} {surface:?}");
        }
    }

    #[test]
    fn a_toml_file_has_plain_comments_and_a_message_that_names_its_one_surface() {
        let toml = Stack::new(Reader::Toml { surfaces: vec![] });
        let comments = Stack::new(Reader::Toml {
            surfaces: vec![Surface::Comment],
        });
        assert_eq!(toml.markup(Surface::Comment), Markup::Plain);
        assert!(comments.provides(Need::Sentences) && comments.provides(Need::Text));
        assert!(!comments.provides(Need::File));
        assert!(!toml.provides(Need::Text));
        assert_eq!(
            toml.asks(Need::Text),
            "prose, which the comment surface gives"
        );
        assert_eq!(toml.reads(), "no surface");
        assert_eq!(comments.reads(), "the comment surface");
    }

    #[test]
    fn a_message_says_what_gives_the_whole_file_and_prose() {
        let rust = Stack::new(Reader::Rust { surfaces: vec![] });
        let cpp = Stack::new(Reader::Cpp { surfaces: vec![] });
        for stack in [&rust, &cpp] {
            assert_eq!(
                stack.asks(Need::File),
                "the whole file, which only [md] reads"
            );
            assert_eq!(
                stack.asks(Need::Text),
                "prose, which the doc_comment and comment surfaces give"
            );
        }
    }

    #[test]
    fn a_stack_of_the_cpp_reader_reads_the_comments_and_keeps_its_surfaces() {
        let stack = Stack::new(Reader::Cpp {
            surfaces: vec![Surface::DocComment],
        });
        let document = stack.document("/// a\n// b\nint x; ///< c\n");

        assert_eq!(document.regions.len(), 2);
        assert_eq!(document.stack, stack);
        assert_eq!(stack.reads(), "the doc_comment surface");
    }

    #[test]
    fn a_stack_of_the_rust_reader_reads_the_comments_and_keeps_its_surfaces() {
        let stack = Stack::new(Reader::Rust {
            surfaces: vec![Surface::Comment],
        });
        let document = stack.document("/// a\n// b\n");

        assert_eq!(document.regions.len(), 1);
        assert_eq!(document.stack, stack);
    }
}
