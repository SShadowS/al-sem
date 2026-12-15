//! Per-app compilation context: each app's own preprocessor symbols + version
//! basis, so dependency `#if` branches are evaluated with THAT app's context,
//! never the workspace's (phantom-edge prevention, charter C3).

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub struct CompilationContext {
    /// The preprocessor symbols the app defines (case-sensitive). Read only
    /// when [`Self::preproc_symbols_known`]: empty then means "none defined".
    pub preproc_symbols: BTreeSet<String>,
    /// Whether `preproc_symbols` is the app's real set: `true` from an
    /// `app.json` (`preprocessorSymbols`) and from a package manifest that has
    /// `<PreprocessorSymbols>`; `false` from a manifest without it (never
    /// "none defined").
    pub preproc_symbols_known: bool,
    /// The symbols are the ones the app WAS compiled with (a package manifest,
    /// ENG-618), not a build that is still ours to choose (`app.json`: the
    /// workspace may be built with other symbols, `alc /define`). Only then may
    /// an `#if` be decided as a fact about the app's code.
    pub preproc_symbols_compiled: bool,
    pub runtime: Option<String>,
    pub platform: Option<String>,
    pub application: Option<String>,
    /// The app declares the `NoImplicitWith` feature (`app.json` `features`, a
    /// manifest's `<Features>`): a bare name in its code or columns never binds to
    /// `Rec` (alc 18.0.41, ENG-163 probe P1e). Read only by ENG-163's
    /// declared-reference resolver.
    pub no_implicit_with: bool,
}

/// Whether a `#if` context holds under a known symbol set. A condition the
/// lowerer kept whole (`"(A or B)"`) is not decided here.
pub(crate) fn preproc_holds(
    context: &[(String, bool)],
    symbols: &BTreeSet<String>,
) -> Option<bool> {
    let mut undecided = false;
    for (sym, defined) in context {
        if !sym.chars().all(|c| c.is_alphanumeric() || c == '_') {
            undecided = true;
        } else if symbols.contains(sym) != *defined {
            return Some(false);
        }
    }
    (!undecided).then_some(true)
}

/// Whether a `features` list names `NoImplicitWith` (any case).
fn names_no_implicit_with<'a>(mut features: impl Iterator<Item = &'a str>) -> bool {
    features.any(|f| f.trim().eq_ignore_ascii_case("noimplicitwith"))
}

pub fn context_from_app_json(app_json: &serde_json::Value) -> CompilationContext {
    let get = |k: &str| app_json.get(k).and_then(|v| v.as_str()).map(str::to_string);
    CompilationContext {
        preproc_symbols: app_json
            .get("preprocessorSymbols")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        preproc_symbols_known: true,
        preproc_symbols_compiled: false,
        runtime: get("runtime"),
        platform: get("platform"),
        application: get("application"),
        no_implicit_with: app_json
            .get("features")
            .and_then(|v| v.as_array())
            .is_some_and(|a| names_no_implicit_with(a.iter().filter_map(|v| v.as_str()))),
    }
}

/// Build a dependency app's compilation context from its `.app` NavxManifest
/// metadata (`Runtime`/`Platform`/`Application`), and the preprocessor symbols it
/// was compiled with when the manifest records them (`<PreprocessorSymbols>`,
/// ENG-618: alc writes `app.json`'s and `/define`'s symbols there).
pub fn context_from_metadata(meta: &crate::app_package::AppMetadata) -> CompilationContext {
    let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_string());
    CompilationContext {
        preproc_symbols: meta
            .preprocessor_symbols
            .iter()
            .flatten()
            .cloned()
            .collect(),
        preproc_symbols_known: meta.preprocessor_symbols.is_some(),
        preproc_symbols_compiled: meta.preprocessor_symbols.is_some(),
        runtime: non_empty(&meta.runtime),
        platform: non_empty(&meta.platform),
        application: non_empty(&meta.application),
        no_implicit_with: names_no_implicit_with(meta.features.iter().map(String::as_str)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_runtime_and_platform() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"runtime":"15.0","platform":"28.0.0.0","application":"28.0.0.0"}"#,
        )
        .unwrap();
        let c = context_from_app_json(&v);
        assert_eq!(c.runtime.as_deref(), Some("15.0"));
        assert_eq!(c.platform.as_deref(), Some("28.0.0.0"));
        assert!(c.preproc_symbols.is_empty());
        assert!(
            c.preproc_symbols_known,
            "an app.json with no list defines none"
        );
    }

    #[test]
    fn reads_preprocessor_symbols() {
        let v: serde_json::Value =
            serde_json::from_str(r#"{"preprocessorSymbols":["CLEAN24","Foo"]}"#).unwrap();
        let c = context_from_app_json(&v);
        assert!(c.preproc_symbols_known);
        // ENG-618: a workspace's build is still ours to choose (`alc /define`).
        assert!(!c.preproc_symbols_compiled);
        let got: Vec<&str> = c.preproc_symbols.iter().map(String::as_str).collect();
        assert_eq!(got, ["CLEAN24", "Foo"]);
    }
}
