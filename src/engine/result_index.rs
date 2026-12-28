//! The complete compact result index (output validation spec 2026-11-06
//! §5.2, F42): everything a caller asked for by name — each requested
//! root's identity and verdicts, each selected test — goes, always, into a
//! JSON file beside a file answer (`<answer>.index.json`, schema
//! [`SCHEMA`]), so nothing requested is only in the full document. The
//! envelope's `summary` (at most 8 KiB) carries as many rows as fit, then
//! `index: {path, rows, sha256}` and, when it cut rows,
//! `summaryTruncated: {rowsListed, rowsTotal, dropped}`. `summaryTruncated`
//! is about the transport; a selection's own completeness
//! (`selectionComplete`) is reported apart. `countsOnly` is gone.
//!
//! The renderer that builds the summary builds the rows ([`with_index`]);
//! the front end that places the answer file writes them (`mcp::pool`), so
//! it costs one more file write, not another pass.

use serde_json::{Value, json};

use crate::engine::batch::output::SUMMARY_CAP_BYTES;

/// The index file's schema.
pub const SCHEMA: &str = "al-sem.result-index/1";

/// The key a summary carries its index rows under until the front end moves
/// them to the file (never sent to the client).
pub const ROWS_KEY: &str = "indexRows";

/// The key a summary carries fields for the index file's top level under
/// (r3 §5.2: what every row would repeat, said once per index, such as the
/// tests hand-off), moved to the file with the rows (never sent).
pub const SHARED_KEY: &str = "indexShared";

/// What the summary keeps free for the `index` object the front end adds.
pub const INDEX_RESERVE_BYTES: usize = 512;

/// The length of `v` as JSON. A test counts what [`with_index`] writes to measure.
fn written(v: &Value) -> usize {
    let n = v.to_string().len();
    #[cfg(test)]
    tests::WRITTEN.with(|w| w.set(w.get() + n));
    n
}

/// `summary` bounded for the envelope with its complete `rows`: the rows go
/// under [`ROWS_KEY`] whole; `summary[list_key]` (the rows as the summary
/// shows them) is cut from the end until the summary, `index` reserved,
/// fits [`SUMMARY_CAP_BYTES`]. A cut adds `summaryTruncated` with the
/// dropped rows' `id_key` values (or their row range in the index, when the
/// ids do not fit either).
#[must_use]
pub fn with_index(mut summary: Value, list_key: &str, id_key: &str, rows: Vec<Value>) -> Value {
    let size = |v: &Value| written(v) + INDEX_RESERVE_BYTES;
    let total = summary[list_key].as_array().map_or(0, Vec::len);
    let id = |row: Value| row.get(id_key).cloned().unwrap_or(Value::Null);
    let mut dropped: Vec<Value> = Vec::new();
    // ENG-1258: the rows that can't fit by their own length go at once. Each step below writes the
    // whole summary, so with all rows in it the time grew with the square of their number.
    // `get_mut`: `summary[list_key]` would add a missing list as `null`.
    if let Some(list) = summary.get_mut(list_key).and_then(Value::as_array_mut) {
        let mut bytes = INDEX_RESERVE_BYTES;
        let may_fit = list.iter().take_while(|row| {
            bytes += written(row);
            bytes <= SUMMARY_CAP_BYTES
        });
        let may_fit = may_fit.count();
        dropped.extend(list.drain(may_fit..).rev().map(id));
    }
    loop {
        if !dropped.is_empty() {
            // Room for the truncation record itself.
            let listed = total - dropped.len();
            summary["summaryTruncated"] = json!({
                "rowsListed": listed,
                "rowsTotal": total,
                "dropped": [format!("index rows {}-{}", listed + 1, total)],
            });
        }
        if size(&summary) <= SUMMARY_CAP_BYTES {
            break;
        }
        let Some(row) = summary[list_key].as_array_mut().and_then(Vec::pop) else {
            break;
        };
        dropped.push(id(row));
    }
    if !dropped.is_empty() {
        dropped.reverse();
        let mut t = summary.clone();
        t["summaryTruncated"]["dropped"] = Value::Array(dropped);
        if size(&t) <= SUMMARY_CAP_BYTES {
            summary = t;
        }
    }
    summary[ROWS_KEY] = Value::Array(rows);
    summary
}

/// The index file's bytes for `rows` of `tool`'s answer at `answer_path`,
/// with `shared` ([`SHARED_KEY`]'s object) at the top level.
#[must_use]
pub fn file_bytes(
    tool: &str,
    answer_path: &str,
    rows: &[Value],
    shared: Option<&Value>,
) -> Vec<u8> {
    let mut doc = json!({
        "schema": SCHEMA,
        "tool": tool,
        "answer": answer_path,
        "rows": rows,
    });
    if let (Some(Value::Object(s)), Value::Object(d)) = (shared, &mut doc) {
        for (k, v) in s {
            d.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    let mut b = serde_json::to_vec_pretty(&doc).expect("the index serializes");
    b.push(b'\n');
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub static WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// What `with_index` did before ENG-1258: one row less, and everything written again.
    fn one_by_one(mut summary: Value, list_key: &str, id_key: &str, rows: Vec<Value>) -> Value {
        let size = |v: &Value| v.to_string().len() + INDEX_RESERVE_BYTES;
        let total = summary[list_key].as_array().map_or(0, Vec::len);
        let mut dropped: Vec<Value> = Vec::new();
        while size(&summary) > SUMMARY_CAP_BYTES {
            let Some(row) = summary[list_key].as_array_mut().and_then(Vec::pop) else {
                break;
            };
            dropped.push(row.get(id_key).cloned().unwrap_or(Value::Null));
            let listed = total - dropped.len();
            summary["summaryTruncated"] = json!({
                "rowsListed": listed,
                "rowsTotal": total,
                "dropped": [format!("index rows {}-{}", listed + 1, total)],
            });
        }
        if !dropped.is_empty() {
            dropped.reverse();
            let mut t = summary.clone();
            t["summaryTruncated"]["dropped"] = Value::Array(dropped);
            if size(&t) <= SUMMARY_CAP_BYTES {
                summary = t;
            }
        }
        summary[ROWS_KEY] = Value::Array(rows);
        summary
    }

    #[test]
    fn the_cut_is_the_one_that_dropping_row_by_row_gives() {
        let row = |i: usize, pad: usize| json!({"id": format!("r{i}"), "pad": "x".repeat(pad)});
        let list = |n: usize, pad: &dyn Fn(usize) -> usize| -> Vec<Value> {
            (0..n).map(|i| row(i, pad(i))).collect()
        };
        let mut cases: Vec<(String, Value)> = Vec::new();
        for n in [0, 1, 2, 9, 10, 11, 60, 99, 100, 101, 300] {
            for (what, rows) in [
                ("short", list(n, &|_| 0)),
                ("mixed", list(n, &|i| i * 37 % 211)),
                (
                    "a long one in the middle",
                    list(n, &|i| if i == n / 2 { 9000 } else { 20 }),
                ),
                (
                    "a long one first",
                    list(n, &|i| if i == 0 { 9000 } else { 20 }),
                ),
            ] {
                cases.push((
                    format!("{n} rows, {what}"),
                    json!({"kind": "t", "list": rows}),
                ));
            }
        }
        // Each length around the cap, with rows that fit and with a head that alone doesn't.
        for head in 7500..7760 {
            let head = "h".repeat(head);
            cases.push((
                format!("head {}", head.len()),
                json!({"head": head, "list": list(3, &|_| 5)}),
            ));
        }
        // The same with next to no head: the rows alone reach the cap.
        for last in 450..560 {
            let rows = list(8, &|i| if i == 7 { last } else { 1000 });
            cases.push((format!("last row {last}"), json!({"list": rows})));
        }
        cases.push((
            "a head over the cap".into(),
            json!({"head": "h".repeat(9000), "list": list(50, &|_| 5)}),
        ));
        cases.push(("no list".into(), json!({"head": "h".repeat(9000)})));
        cases.push(("no list, short".into(), json!({"kind": "t"})));
        cases.push((
            "rows without an id".into(),
            json!({"list": vec![json!("x".repeat(100)); 200]}),
        ));
        let (mut whole, mut cut) = (0, 0);
        for (what, summary) in cases {
            let rows = vec![json!({"row": 1})];
            let want = one_by_one(summary.clone(), "list", "id", rows.clone());
            let got = with_index(summary, "list", "id", rows);
            assert_eq!(got.to_string(), want.to_string(), "{what}");
            match want.get("summaryTruncated") {
                None => whole += 1,
                Some(_) => cut += 1,
            }
        }
        assert!(
            whole > 20 && cut > 20,
            "both kinds: {whole} whole, {cut} cut"
        );
    }

    /// ENG-1258: 40,000 selected tests gave no answer within a minute.
    #[test]
    fn what_is_written_to_measure_grows_at_most_with_the_number_of_rows() {
        let measure = |n: usize| {
            let rows: Vec<Value> = (0..n).map(|i| json!({"id": 100_000 + i})).collect();
            WRITTEN.with(|w| w.set(0));
            let s = with_index(json!({"list": rows}), "list", "id", Vec::new());
            assert_eq!(s["summaryTruncated"]["rowsTotal"], n);
            WRITTEN.with(std::cell::Cell::get)
        };
        let (few, many) = (measure(1_000), measure(4_000));
        assert!(
            many <= few * 4,
            "{few} bytes for 1,000 rows, {many} for 4,000"
        );
    }

    #[test]
    fn rows_stay_whole_and_the_listed_ones_are_cut() {
        let rows: Vec<Value> = (0..200)
            .map(|i| json!({"stableId": format!("id{i}"), "pad": "x".repeat(60)}))
            .collect();
        let s = with_index(
            json!({"kind": "t", "routines": rows.clone()}),
            "routines",
            "stableId",
            rows.clone(),
        );
        let mut without = s.clone();
        without.as_object_mut().unwrap().remove(ROWS_KEY);
        assert!(without.to_string().len() + INDEX_RESERVE_BYTES <= SUMMARY_CAP_BYTES);
        assert_eq!(s[ROWS_KEY].as_array().unwrap().len(), 200);
        let t = &s["summaryTruncated"];
        assert_eq!(t["rowsTotal"], 200);
        assert_eq!(
            t["rowsListed"].as_u64().unwrap() as usize,
            s["routines"].as_array().unwrap().len()
        );
    }
}
