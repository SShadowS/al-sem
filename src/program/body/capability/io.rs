//! Port of al-sem `src/index/capability/http.ts`, `file-blob.ts`.
//!
//! Both are IO-family extractors that scan `callSites` and key on a DECLARED
//! receiver type (ENG-266 deleted the telemetry, isolated-storage and hyperlink
//! families, which read a platform name before resolution):
//!   - HTTP: `HttpClient` member methods (Send/Get/Post/Put/Delete/Patch) →
//!     `send`; url = 1st arg (or none for `.Send`), body captured in `HttpExtra`.
//!   - File: `File.{Create,WriteAllText,Copy}` on a `File` receiver →
//!     `write-blob`, resourceKind=file ([`is_file_write_call`]; an in-memory
//!     `Temp Blob` stream is not file I/O).

use super::super::features::PCallee;
use super::super::features::PRoutine;
use super::value_source::classify_value_source;
use super::{
    CapabilityExtra, CapabilityFact, CoverageReason, ExtractionContext, HttpExtra, ValueSource,
    confidence_from_source,
};
use al_syntax::IdentifierFoldExt;

// ─── HTTP ────────────────────────────────────────────────────────────────────

/// The HTTP verb `method` names, in its one spelling (what a fact carries), or `None`. AL ignores
/// letter case (ENG-325). Shared with the capability cone.
pub(crate) fn http_method(method: &str) -> Option<&'static str> {
    ["Send", "Get", "Post", "Put", "Delete", "Patch"]
        .into_iter()
        .find(|verb| verb.eq_fold_identifier(method))
}

pub fn extract_http(
    ctx: &ExtractionContext,
    _routine: &PRoutine,
) -> (Vec<CapabilityFact>, Vec<CoverageReason>) {
    let mut facts = Vec::new();

    for cs in &ctx.features.call_sites {
        let PCallee::Member { receiver, method } = &cs.callee else {
            continue;
        };
        if !ctx
            .receiver_type_of(receiver)
            .eq_fold_identifier("HttpClient")
        {
            continue;
        }
        let Some(method) = http_method(method) else {
            continue;
        };

        // .Send(Request, Response): no URL; arg0 is the body.
        // .Post/.Put/.Patch(Url, Request, Response): arg0 URL, arg1 body.
        let is_send = method == "Send";
        let url_source = if is_send {
            ValueSource::Unknown
        } else {
            classify_value_source(cs.argument_infos.first(), ctx)
        };
        let body_info_idx = if is_send { 0 } else { 1 };
        let body_arg_source = cs
            .argument_infos
            .get(body_info_idx)
            .map(|info| classify_value_source(Some(info), ctx));

        let confidence = confidence_from_source(&url_source).to_string();

        facts.push(CapabilityFact {
            op: "send".to_string(),
            resource_kind: "http".to_string(),
            confidence,
            provenance: "direct".to_string(),
            via: "self".to_string(),
            resource_arg_source: Some(url_source),
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            extra: Some(CapabilityExtra::Http(HttpExtra {
                kind: "http",
                method: method.to_string(),
                body_arg_source,
            })),
        });
    }

    (facts, vec![])
}

// ─── File / TempBlob ─────────────────────────────────────────────────────────

/// The one rule for a FILE write fact (`write-blob`, resourceKind `file`): a
/// method of the AL `File` data type that writes the server's file system
/// (`Create`, `Copy`, `WriteAllText`). Shared by this extractor and the capability
/// cone's (`engine::l4::capability_cone`), so the two cannot drift.
///
/// Not file I/O, so no FILE fact:
/// - a `Temp Blob` codeunit (or the old `TempBlob` table), a BLOB field, or an
///   `InStream` / `OutStream`: in-memory streams. `TempBlob.CreateOutStream` was
///   a FILE write here (ported from al-sem's `file-blob.ts`), so `explain`, `digest`
///   and the ordering engine reported in-memory streams as file access (r2 fact
///   check n10, c25);
/// - `UploadIntoStream` / `DownloadFromStream` / `File.UploadIntoStream`: client
///   file dialogs, `UI_FILE_DIALOG` (G26);
/// - a `File Management` call: a call into Base Application, whose body (when
///   loaded) reaches the `File` methods above, and the cone follows it.
pub(crate) fn is_file_write_call(receiver_type: &str, method_lc: &str) -> bool {
    receiver_type.eq_fold_identifier("File")
        && matches!(method_lc, "create" | "writealltext" | "copy")
}

pub fn extract_file_blob(
    ctx: &ExtractionContext,
    _routine: &PRoutine,
) -> (Vec<CapabilityFact>, Vec<CoverageReason>) {
    let mut facts = Vec::new();

    for cs in &ctx.features.call_sites {
        let PCallee::Member { receiver, method } = &cs.callee else {
            continue;
        };
        if !is_file_write_call(&ctx.receiver_type_of(receiver), &method.fold_identifier()) {
            continue;
        }

        let arg_source = classify_value_source(cs.argument_infos.first(), ctx);
        let confidence = confidence_from_source(&arg_source).to_string();

        facts.push(CapabilityFact {
            op: "write-blob".to_string(),
            resource_kind: "file".to_string(),
            confidence,
            provenance: "direct".to_string(),
            via: "self".to_string(),
            resource_arg_source: Some(arg_source),
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            extra: None,
        });
    }

    (facts, vec![])
}
