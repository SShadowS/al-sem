//! Plan 1B.2: fresh call/behaviour-edge resolver over `ProgramGraph`.
//! Phase 0 = edge model + dual-run differential harness (this module set).
//! Phase 1 Task 3 adds `decl_surface` + `index` for decl lookup and topology-scoped indexes.

pub mod abi_check;
pub mod anon;
pub mod applicability;
pub mod arg_dispatch;
pub mod background;
pub mod builtins;
pub mod closed_enum;
pub mod compiler_golden;
pub mod compiler_oracle;
pub mod dataset;
pub mod decl_surface;
pub mod demand;
pub mod differential;
pub mod edge;
pub mod event;
pub mod extract;
pub mod extract_min;
pub mod framework_returns;
pub mod full;
pub mod global_builtins;
pub mod index;
#[cfg(test)]
mod interface_extends_tests;
pub mod interface_holder;
#[cfg(test)]
mod interface_identity_tests;
pub mod interfaces;
pub mod member_catalog;
pub mod method_id;
pub mod page_save;
pub(crate) mod platform_record_fit;
pub mod platform_writes;
pub mod raise_class;
pub mod reads;
pub mod receiver;
pub mod recordref_returns;
pub mod resolver;
pub mod semantic_golden;
pub mod stub;

pub use edge::{
    DispatchShape, Edge, EdgeKind, Evidence, ObligationOutcome, Route, RouteTarget,
    SetCompleteness, Witness, classify_obligation, real_unknown_rate,
};
pub use resolver::emit_event_flow_edges;
pub use stub::resolve_program;
