//! A table in a doc comment is measured on its line of the file, `//!` included.
//!
//! | Name | Use                                                  |
//! | ---- | ---------------------------------------------------- |
//! | a    | b                                                    |

/// The comment's indent counts too.
pub mod inner {
    /// | Name | Use                                        |
    /// | ---- | ------------------------------------------ |
    pub fn f() {}

    /// | Short | Fits |
    /// | ----- | ---- |
    pub fn g() {}
}
