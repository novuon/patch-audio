//! The windows Slint generates from `crates/patch-surfaces/ui`, and nothing
//! else: 78 MB of Rust that takes minutes and gigabytes to compile. In its own
//! crate it is compiled only when a `.slint` file changes, and once for the
//! application, the unit tests and the examples together. Use it through
//! `patch_surfaces::ui`.

slint::include_modules!();
