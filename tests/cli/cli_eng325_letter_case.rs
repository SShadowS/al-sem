//! ENG-325: AL ignores letter case, so `C: httpclient`, `C.get(…)` and `F: FILE` call the same
//! platform methods as the usual spelling and give the same HTTP and file effects. The effect names
//! the verb in its one spelling: `Post` for `C.POST(…)`.

use serde_json::Value;
use std::process::Command;

const SOURCE: &str = r#"codeunit 50100 "LC Net"
{
    procedure UsualGet(U: Text) var Usual: HttpClient; R: HttpResponseMessage; begin Usual.Get(U, R); end;
    procedure UsualSend(Q: HttpRequestMessage) var Usual: HttpClient; R: HttpResponseMessage; begin Usual.Send(Q, R); end;
    procedure TypeLower(U: Text) var LowerType: httpclient; R: HttpResponseMessage; begin LowerType.Get(U, R); end;
    procedure TypeUpper(U: Text) var UpperType: HTTPCLIENT; R: HttpResponseMessage; begin UpperType.Get(U, R); end;
    procedure VerbLower(U: Text) var LowerVerb: HttpClient; R: HttpResponseMessage; begin LowerVerb.get(U, R); end;
    procedure VerbUpper(U: Text) var UpperVerb: HttpClient; R: HttpResponseMessage; begin UpperVerb.POST(U, R.Content, R); end;
    procedure SendLower(Q: HttpRequestMessage) var LowerSend: httpclient; R: HttpResponseMessage; begin LowerSend.send(Q, R); end;
    procedure UsualFile(N: Text) var UsualFile: File; begin UsualFile.Create(N); end;
    procedure FileLower(N: Text) var LowerFile: file; begin LowerFile.Create(N); end;
    procedure FileUpper(N: Text) var UpperFile: FILE; begin UpperFile.CREATE(N); end;

    // None of these sends a request or writes a file.
    procedure NoVerb() var NoVerb: httpclient; begin NoVerb.timeout(1000); end;
    procedure NoWrite() var NoWrite: file; begin NoWrite.close(); end;
    procedure OwnGet() var OwnGet: Codeunit httpclient; begin OwnGet.get(); end;
}
codeunit 50101 httpclient
{
    procedure get() begin end;
}
"#;

/// The HTTP and file effects of `SOURCE`, sorted: the call as written, the effect's type, its verb
/// or file operation.
fn effects() -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"32500000-0000-0000-0000-000000000325","name":"LC","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("a.al"), SOURCE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("digest")
        .arg(dir.path())
        .args(["--file", "a.al"])
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let mut rows: Vec<String> = doc["payload"]["effects"]
        .as_object()
        .unwrap()
        .values()
        .filter(|e| e["type"] == "HTTP" || e["type"] == "FILE")
        .map(|e| {
            let text = |v: &Value| v.as_str().unwrap_or("-").to_string();
            let detail = match &e["detail"]["method"] {
                Value::Null => text(&e["detail"]["fileOp"]),
                method => text(method),
            };
            let (call, ty) = (text(&e["evidence"]["excerpt"]), text(&e["type"]));
            format!("{call}: {ty} {detail}")
        })
        .collect();
    rows.sort();
    rows
}

/// Breaks: `http_method` comparing as written: the three rows of another verb case are gone. The
/// types compared as written: the rows of another type case are gone.
#[test]
fn http_and_file_effects_do_not_depend_on_letter_case() {
    assert_eq!(
        effects(),
        [
            "LowerFile.Create: FILE write-blob",
            "LowerSend.send: HTTP Send",
            "LowerType.Get: HTTP Get",
            "LowerVerb.get: HTTP Get",
            "UpperFile.CREATE: FILE write-blob",
            "UpperType.Get: HTTP Get",
            "UpperVerb.POST: HTTP Post",
            "Usual.Get: HTTP Get",
            "Usual.Send: HTTP Send",
            "UsualFile.Create: FILE write-blob",
        ]
    );
}
