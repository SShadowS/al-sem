//! `alsem events contract <ws> [--event E …]` (ENG-254): the event contract of the workspace's
//! publishers, one row per (publisher, raise site): where each event is raised, the conditions
//! around the raise, and the parameters passed. The facts are
//! [`crate::engine::l5::event_contract`]'s; this module is the batch job and the envelope.
//!
//! Cross-app by default (the dependency code the workspace demands is loaded, so a workspace
//! publisher raised from it is seen); `--single-app` the workspace alone.

use serde_json::json;

use crate::engine::batch::job::{
    Doc, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
    ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::JobOutput;
use crate::engine::l5::event_contract::{contract, to_human, to_json};
use crate::engine::session::Plan;

/// The command's inputs.
pub struct EventsContractRequest<'a> {
    pub inputs: &'a dyn WorkspaceRead,
    /// Event names or ids (repeatable); empty: every workspace publisher.
    pub events: Vec<String>,
    pub format: &'a str,
    pub single_app: bool,
}

/// `alsem events contract` as a batch job.
pub struct EventsContractJob<'a> {
    req: EventsContractRequest<'a>,
    out: Option<&'a str>,
}

impl<'a> EventsContractJob<'a> {
    #[must_use]
    pub fn new(req: EventsContractRequest<'a>, out: Option<&'a str>) -> EventsContractJob<'a> {
        EventsContractJob { req, out }
    }
}

const CMD: &str = "al-sem events contract";

impl Job for EventsContractJob<'_> {
    fn name(&self) -> &'static str {
        "events contract"
    }

    fn demands(&self) -> Vec<ViewDemand> {
        ViewDemand::one(
            self.req.inputs,
            self.req.single_app,
            false,
            ViewNeeds::EVENTS_CONTRACT,
        )
    }

    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        // No tree, no run: the report reads the model.
        Ok(PlanPart {
            plan: Plan::merge(std::iter::empty()),
            reads: vec![],
            carry: None,
        })
    }

    fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        let view = cx.view();
        let model = view.model();
        let deps = view.target().dependencies();
        // The resolved cone over the model's calls and events: the raise sites' one rule
        // (`raise_sites`) reads its typed edges, as d43 does.
        let rel = crate::engine::l4::exec_relation::ExecRelation::new(
            &model.workspace,
            &model.calls.edges,
            &[],
            &model.events.graph,
        );
        let c = contract(model, rel.cone_shared(), &self.req.events);
        let unknown: Vec<&String> = self
            .req
            .events
            .iter()
            .filter(|f| {
                !c.publishers
                    .iter()
                    .any(|p| &&p.event_id == f || p.event_name.eq_ignore_ascii_case(f))
            })
            .collect();
        let exit = u8::from(!self.req.events.is_empty() && c.publishers.is_empty()) * 2;
        let text = if self.req.format == "json" {
            let mut doc = json!({
                "schema": "al-sem.events-contract/1",
                "dependencies": deps.to_json(),
            });
            let body = to_json(&c);
            for k in ["summary", "assumptions", "rows"] {
                doc[k] = body[k].clone();
            }
            doc["diagnostics"] = json!(
                unknown
                    .iter()
                    .map(|f| format!("no workspace event '{f}'"))
                    .collect::<Vec<_>>()
            );
            serde_json::to_string_pretty(&doc).expect("json") + "\n"
        } else {
            let mut text = to_human(&c);
            for f in &unknown {
                text.push_str(&format!("{CMD}: no workspace event '{f}'\n"));
            }
            if c.publishers.is_empty() && unknown.is_empty() {
                text.push_str("no event publisher in the workspace\n");
            }
            deps.prefix_human(text)
        };
        Ok(SideDoc::new(Ok::<(String, u8), String>((text, exit))))
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(Err::<(String, u8), _>(
            failure.target.message(CMD),
        )))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        match doc.one::<Result<(String, u8), String>>() {
            Err(f) => f,
            Ok(r) => JobOutput::text(self.out, r),
        }
    }
}
