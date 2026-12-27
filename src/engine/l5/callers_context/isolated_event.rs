//! ENG-452: whether an event is isolated, for the pending writes question.
//!
//! The platform runs each subscriber of an isolated event in a transaction of its own and commits
//! it, or rolls it back, when the subscriber ends (Microsoft Learn, "Isolated events in AL"). So what
//! one subscriber wrote is not pending in the next one. It still is where the event runs as a normal
//! one: when a write was pending as it was raised (the walk finds that write above the publisher), and
//! while an extension is installed or upgraded. Two subscribers of one event were not measured, so
//! such a write makes no `yes` and no `no` either.

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::program::model::events::{encode_event_id, parse_isolated};
use crate::program::model::workspace::ModelRoutine;

impl super::Index<'_> {
    /// Whether the event that `publisher` declares is isolated in every build.
    pub(super) fn isolated_in_every_build(&self, publisher: &ModelRoutine) -> bool {
        self.isolated_events
            .get_or_init(|| in_every_build(&self.model.workspace.routines))
            .contains(&encode_event_id(&publisher.object_id, &publisher.name))
    }
}

/// The ids (object and event name) of the events that are isolated in every build. One that is a
/// normal event in some `#if` arm leaves its subscribers' writes pending there. That arm's
/// declaration can have other parameters and so be another routine, which no subscriber is bound to:
/// every declaration of the event counts. Of an attribute with an `#if` in its brackets the model
/// holds one arm's arguments only, so that one never counts as isolated.
fn in_every_build(routines: &[ModelRoutine]) -> HashSet<String> {
    let mut events: HashMap<String, bool> = HashMap::new();
    for r in routines {
        for a in r.attributes_parsed.iter().filter(|a| {
            matches!(
                a.name.fold_identifier().as_str(),
                "integrationevent" | "businessevent" | "internalevent"
            )
        }) {
            *events
                .entry(encode_event_id(&r.object_id, &r.name))
                .or_insert(true) &=
                !a.raw.contains('#') && parse_isolated(std::slice::from_ref(a)) == Some(true);
        }
    }
    events.retain(|_, isolated| *isolated);
    events.into_keys().collect()
}

#[cfg(test)]
mod tests {
    use crate::engine::l5::test_support::write_single_app;

    /// `Asks`, a subscriber of `OnDone`, calls the target; `Writes` is another one. `raise` is what the
    /// raiser does, `event` the declaration of `OnDone`.
    fn code(event: &str, raise: &str, writes: &str) -> String {
        let on = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Iso Raiser\", 'OnDone', '', \
                  false, false)]\n    local procedure";
        format!(
            "table 50100 \"Iso Row\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n}}\n\n\
             codeunit 50101 \"Iso Target\"\n{{\n    procedure T()\n    begin\n    end;\n}}\n\n\
             codeunit 50102 \"Iso Raiser\"\n{{\n    Access = Internal;\n\n    procedure Go()\n    \
             var\n        Row: Record \"Iso Row\";\n        I: Integer;\n    begin\n        {raise}\n    \
             end;\n\n{event}\n}}\n\n\
             codeunit 50103 \"Iso Subscribers\"\n{{\n    Access = Internal;\n\n{on} Asks()\n    \
             var\n        Target: Codeunit \"Iso Target\";\n    begin\n        Target.T();\n    \
             end;\n\n{on} Writes()\n    var\n        Row: Record \"Iso Row\";\n    begin\n        \
             {writes}\n    end;\n}}\n"
        )
    }

    /// `alsem prove <ws> "Iso Target::T" callers-have-pending-writes --no-dependents`: the answer,
    /// and what the evidence and the blockers say.
    fn ask(code: &str) -> (String, String) {
        let ws = tempfile::tempdir().unwrap();
        write_single_app(ws.path(), &[("src/Code.al", code)]);
        let needs = crate::program::inputs::WorkspaceNeeds {
            build_only: false,
            fingerprint_rows: true,
        };
        let inputs = crate::program::inputs::WorkspaceInputs::read(ws.path(), &needs);
        let job = crate::engine::l5::prove::ProveJob {
            detectors: crate::engine::l5::detectors::default_detectors(),
            inputs: &inputs,
            routine_selector: "Iso Target::T",
            question_text: "callers-have-pending-writes",
            alsem_ver: "test",
            deterministic: true,
            single_app: false,
            closed_world: false,
            assume_no_dependents: true,
            human: false,
            detail: true,
            out: None,
            slice: None,
            surface: Default::default(),
        };
        let r = crate::engine::batch::run_doc(&job)
            .one::<Result<crate::engine::l5::prove::ProveRunResult, String>>()
            .unwrap()
            .unwrap_or_else(|e| panic!("prove failed: {e}"));
        let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        let result = &v["payload"]["result"];
        let answer = result["answer"].as_str().unwrap().to_string();
        let evidence = &result["evidence"];
        (answer, format!("{evidence} {}", result["blockedBy"]))
    }

    /// ENG-452: the write of another subscriber is firm for a normal event only. For an isolated one
    /// the raiser alone decides a `yes`, and there is no `no`.
    ///
    /// DISCRIMINATION: without `&& !self.ix.isolated_in_every_build(r)` in `eval_pending` every row that
    /// wants `unknown` says `yes`. In [`super::in_every_build`], `|=` for `&=` (from `false`) makes `one
    /// build` and `split` say `unknown`, and without the `#` check `argument` and `cut` do. Reading the
    /// declaration the subscribers are bound to only, `other parameters` does.
    #[test]
    fn a_siblings_write_ends_with_an_isolated_event() {
        const ISOLATED: &str = "[IntegrationEvent(false, false, true)]";
        const NORMAL: &str = "[IntegrationEvent(false, false)]";
        const RAISE: &str = "OnDone();";
        const RAISE_ARMS: &str = "\n#if X\n        OnDone();\n#else\n        OnDone(1);\n#endif";
        const WRITE: &str = "Row.Insert();";
        const OWN: (&str, &str) = ("unknown", "unless it runs in a transaction of its own");
        const SIBLING: (&str, &str) = ("yes", "sibling subscriber");
        const RAISER: (&str, &str) = ("yes", "Insert on");
        let declared = |attribute: &str| {
            format!("{attribute}\n    local procedure OnDone()\n    begin\n    end;")
        };
        let with_parameter = |attribute: &str| {
            format!("{attribute}\n    local procedure OnDone(N: Integer)\n    begin\n    end;")
        };
        let arms = |x: &str, other: &str| format!("#if X\n{x}\n#else\n{other}\n#endif");
        let isolated = declared(ISOLATED);
        let mut wrong = Vec::new();
        for (what, event, raise, writes, (want, says)) in [
            ("isolated", isolated.clone(), RAISE, WRITE, OWN),
            (
                "business",
                declared("[BusinessEvent(false, true)]"),
                RAISE,
                WRITE,
                OWN,
            ),
            (
                "internal",
                declared("[InternalEvent(false, true)]"),
                RAISE,
                WRITE,
                OWN,
            ),
            (
                "both builds",
                declared(&arms(ISOLATED, "[IntegrationEvent(true, false, true)]")),
                RAISE,
                WRITE,
                OWN,
            ),
            // A normal event, at least in one build.
            ("normal", declared(NORMAL), RAISE, WRITE, SIBLING),
            (
                "one build",
                declared(&arms(ISOLATED, NORMAL)),
                RAISE,
                WRITE,
                SIBLING,
            ),
            (
                "split",
                arms(&isolated, &declared(NORMAL)),
                RAISE,
                WRITE,
                SIBLING,
            ),
            (
                "argument",
                declared(&format!(
                    "[IntegrationEvent(false, false,\n{}\n)]",
                    arms("true", "false")
                )),
                RAISE,
                WRITE,
                SIBLING,
            ),
            (
                "cut",
                declared(&format!(
                    "[IntegrationEvent(\n{}",
                    arms("false, false, true)]", "false, false)]")
                )),
                RAISE,
                WRITE,
                SIBLING,
            ),
            // The subscribers are bound to the arm that has their parameters, but each arm's
            // declaration is the event in its own build.
            (
                "other parameters",
                arms(&isolated, &with_parameter(NORMAL)),
                RAISE_ARMS,
                WRITE,
                SIBLING,
            ),
            (
                "other parameters, both builds",
                arms(&isolated, &with_parameter(ISOLATED)),
                RAISE_ARMS,
                WRITE,
                OWN,
            ),
            // What the raiser wrote before is pending, and the event then runs as a normal one.
            (
                "raiser",
                isolated.clone(),
                "Row.Insert(); OnDone();",
                WRITE,
                RAISER,
            ),
            (
                "loop",
                isolated.clone(),
                "for I := 1 to 2 do begin OnDone(); Row.Insert(); end;",
                WRITE,
                RAISER,
            ),
            (
                "after",
                isolated.clone(),
                "OnDone(); Row.Insert();",
                WRITE,
                OWN,
            ),
            (
                "committed",
                isolated.clone(),
                "Row.Insert(); Commit(); OnDone();",
                WRITE,
                OWN,
            ),
            (
                "nothing writes",
                isolated.clone(),
                RAISE,
                "if Row.FindFirst() then;",
                ("no", ""),
            ),
        ] {
            let (answer, why) = ask(&code(&event, raise, writes));
            if answer != want || !why.contains(says) {
                wrong.push(format!("{what}: {answer}: {why}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
