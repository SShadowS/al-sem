//! `al-syntax` — the ONLY crate that knows tree-sitter.
//!
//! Owns: the AL grammar FFI (`language`), and (added across the owned-syntax-IR
//! migration, Phase 0+) the generated raw vocabulary + typed CST, the lowerer,
//! and the owned AL syntax IR that the rest of the workspace consumes. Raw
//! grammar details never leave this crate; consumers see only the IR.

pub mod casing;
pub mod ir;
pub mod language;
pub mod lower;
pub mod parse;
pub mod raw;
pub mod schema;
pub mod symbol_props;

pub use casing::{
    IdentifierFoldExt, eq_fold_identifier, fold_identifier, fold_identifier_chars, upper_identifier,
};
pub use parse::{declared_refs, parse};
pub use symbol_props::{
    SymbolDeclKind, SymbolProperties, SymbolProperty, lookup_symbol_properties,
};
