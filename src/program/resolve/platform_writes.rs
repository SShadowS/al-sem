//! Which argument a platform method may write (ENG-135).
//!
//! An AL platform method writes an argument through a `var` parameter (`Evaluate(var X, ..)`,
//! `Dictionary.Get(K, var V)`, `InStream.Read(var X)`, `JsonToken.SelectToken(.., var T)`, ...).
//! The var-ness of every platform method's parameters comes from the AL compiler's own symbols
//! (`tools/gen-al-var-params`, generated into `platform_var_params.rs`): ONE table that every
//! reader asking "may this platform call write argument k" uses (the literal pruning's binding
//! and flow, and the guard frames), in place of the hand lists each kept before.
//!
//! The table keys by method NAME: a call site may not know its receiver's type or which overload
//! it calls, so an argument counts as written when ANY overload of that name, on ANY built-in
//! class, takes it as `var` (sound, and exact wherever a name has one shape). A name the compiler
//! does not list may write anything.
//!
//! ENG-139: `var` is not the only way in. A non-`var` parameter of a kind AL does not copy (a
//! record, a RecordRef, an array, a stream, a Variant, any object handle) hands the platform the
//! caller's object, which it may fill: `RecordRef.SetTable(Rec)` sets Rec's row, though alc's
//! symbol for it has no `var` (measured on BC 28.4, a Record and a Variant both filled:
//! `tests/bc-probes/eng139-settable/MEASURED.md`). So there are two questions:
//! - [`may_write_arg`]: may the call write an argument of a VALUE kind (Boolean, a number, text,
//!   a date, an Option or Enum...)? That one is copied into any non-`var` parameter, so only the
//!   `var` positions count. The guard frames ask it for by-value Boolean parameters
//!   (`param_guard`), the literal pruning for its Boolean, Integer, Option, Enum, Text and Code
//!   variables (`literal_reach::platform_may_write`).
//! - [`may_write_ref_arg`]: may it write an argument of a REFERENCE kind (the literal pruning's
//!   tracked `Variant` and Interface variables)? The `var` positions and
//!   every non-`var` position of a kind the generator does not know to be copied (fail-safe:
//!   `Joker` too, so `Format(Rec)` may write Rec), until a measurement says otherwise. The
//!   generator lists those positions in `platform_byref_params.tsv`, the measurement plan.

#[path = "platform_var_params.rs"]
mod table;

fn masks(method: &str) -> Option<(u64, u64)> {
    let name = al_syntax::fold_identifier(method);
    table::PLATFORM_VAR_PARAMS
        .binary_search_by(|(n, _, _)| (*n).cmp(name.as_str()))
        .ok()
        .map(|i| {
            (
                table::PLATFORM_VAR_PARAMS[i].1,
                table::PLATFORM_VAR_PARAMS[i].2,
            )
        })
}

/// Whether a call of the platform method `method` (any case) may write its argument `arg`
/// (0-based, the receiver not counted) when that argument is of a VALUE kind (copied into a
/// non-`var` parameter). For a record, RecordRef, array, stream or Variant argument ask
/// [`may_write_ref_arg`].
#[must_use]
pub fn may_write_arg(method: &str, arg: u32) -> bool {
    match masks(method) {
        Some((var, _)) => arg >= 64 || var & (1u64 << arg) != 0,
        None => true,
    }
}

/// Whether a call of the platform method `method` (any case) may write its argument `arg`
/// (0-based, the receiver not counted) when that argument is of a REFERENCE kind: a `var`
/// position, or a non-`var` one of a kind not copied by value (ENG-139).
#[must_use]
pub fn may_write_ref_arg(method: &str, arg: u32) -> bool {
    match masks(method) {
        Some((var, by_ref)) => arg >= 64 || (var | by_ref) & (1u64 << arg) != 0,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The binary search needs the names sorted and unique, as the generator writes them.
    #[test]
    fn the_table_is_sorted_and_unique() {
        assert!(
            table::PLATFORM_VAR_PARAMS
                .windows(2)
                .all(|w| w[0].0 < w[1].0),
            "sorted and unique by name"
        );
        // Every platform method name alc 18.0.41 lists (the generator's header): a table that
        // lost names would only cost precision (an unlisted name writes), so pin the count to
        // make a shrink visible. A new alc: re-run the generator and update it.
        assert_eq!(
            table::PLATFORM_VAR_PARAMS.len(),
            796,
            "every platform method"
        );
    }

    /// The compiler's answers on the methods the old hand lists named, and on read-only ones.
    #[test]
    fn known_writers_and_readers() {
        // Writers, at their var position only.
        for (m, k) in [
            ("Evaluate", 0),
            ("Clear", 0),
            ("Get", 1), // Dictionary.Get(K, var V)
            ("Read", 0),
            ("ReadText", 0),
            ("SelectToken", 1),
            ("StartSession", 0),
        ] {
            assert!(may_write_arg(m, k), "{m} writes argument {k}");
        }
        assert!(!may_write_arg("Evaluate", 1), "Evaluate reads its text");
        // A variadic `var` parameter writes every position from it on (Fable: alc gives AL0130
        // for a literal at `Dialog.Open('#1## #2##', 1, 2)`'s positions 1 and 2).
        assert!(
            (1..5).all(|k| may_write_arg("Open", k)),
            "Dialog.Open's variables"
        );
        assert!(!may_write_arg("Open", 0), "Dialog.Open's text");
        assert!(
            !may_write_arg("SelectToken", 0),
            "SelectToken reads its path"
        );
        // Read-only.
        for m in [
            "StrLen",
            "CopyStr",
            "Format",
            "StrSubstNo",
            "Message",
            "Error",
            "Abs",
        ] {
            assert!((0..4).all(|k| !may_write_arg(m, k)), "{m} writes nothing");
        }
        // A name the compiler does not list may write.
        assert!(may_write_arg("NoSuchPlatformMethod", 0));
    }

    /// ENG-139: the non-`var` by-reference parameters alc's IsVar misses (the backlog review's
    /// class: `RecordRef.SetTable(Rec)`, `CopyArray(NewArray, Array, ..)`, `CompressArray(Array)`,
    /// `Blob.CreateInStream(InStream)`, `CreateOutStream(OutStream)`) may write a reference
    /// argument, never a value one; a `var` position writes both; a value-kind parameter neither.
    /// DISCRIMINATION (2026-11-28, each break restored and green): `may_write_ref_arg` reading the
    /// `var` mask only fails "SetTable argument 0: a reference argument"; the generator's
    /// fail-safe left out for records (`ValueKinds` holding `Table`, regenerated) fails the same
    /// row. The override row (`GetTable`) and the generic element row (`Contains`) pin the
    /// overrides file and the generator's JsonObject specialisation; regenerating without either
    /// fails its row.
    #[test]
    fn a_by_reference_parameter_may_write_a_reference_argument() {
        for (m, k) in [
            ("SetTable", 0),
            ("CopyArray", 0),
            ("CompressArray", 0),
            ("CreateInStream", 0),
            ("CreateOutStream", 0),
        ] {
            assert!(
                may_write_ref_arg(m, k),
                "{m} argument {k}: a reference argument"
            );
            assert!(!may_write_arg(m, k), "{m} argument {k}: a value argument");
        }
        // A measured no-write (`byref-overrides.tsv`): GetTable reads its record or Variant.
        assert!(
            !may_write_ref_arg("GetTable", 0),
            "GetTable: measured no write"
        );
        // A generic's element parameter is by-reference (sol r1): `List.Contains(JsonObject)`.
        assert!(may_write_ref_arg("Contains", 0), "List.Contains's element");
        // A `var` position writes both kinds.
        assert!(may_write_ref_arg("Evaluate", 0) && may_write_arg("Evaluate", 0));
        // A value-kind parameter writes neither: Evaluate's text, StrLen's text.
        assert!(!may_write_ref_arg("Evaluate", 1), "Evaluate's text");
        assert!(!may_write_ref_arg("StrLen", 0), "StrLen's text");
        assert!(may_write_ref_arg("NoSuchPlatformMethod", 0));
    }
}
