//! Hand-owned grammar-kind policy. `class_of` is the loudness gate (exhaustive
//! match, no wildcard); a new `RawKind` makes it non-exhaustive → `cargo check`
//! fails → the kind must be triaged.

pub mod kind_policy;

pub use kind_policy::{Class, PreprocRole, class_of, preproc_role};

#[cfg(test)]
mod tests {
    use super::{Class, class_of, preproc_role};
    use crate::raw::RawKind;

    /// ENG-1177: a new `preproc_*` kind says what it means for the builds of what it holds before
    /// anything reads it.
    #[test]
    fn every_preproc_kind_is_decided() {
        let wrong: Vec<_> = (RawKind::ALL.iter())
            .filter(|k| k.as_str().starts_with("preproc_") != preproc_role(**k).is_some())
            .map(|k| k.as_str())
            .collect();
        assert!(wrong.is_empty(), "decide them in `preproc_role`: {wrong:?}");
    }

    #[test]
    fn class_of_samples() {
        assert_eq!(class_of(RawKind::Procedure), Class::Structural);
        assert_eq!(class_of(RawKind::StatementBlock), Class::Structural);
        assert_eq!(class_of(RawKind::BeginKeyword), Class::Trivia);
        assert_eq!(class_of(RawKind::Comment), Class::Trivia);
        assert_eq!(class_of(RawKind::Error), Class::Recovery);
    }
}
