//! Static reactivity tracing for Vue Vet.
//!
//! Default consumers use [`ModuleSource`] plus [`trace_modules`] /
//! [`prepare_standalone_module_source`], then [`explain_tracking_scope`].
//! Oxc `Semantic` / AST helpers live under [`oxc`].

mod explain;
mod prop_flow;
mod trace;

pub use explain::{
  explain_tracking_scope, explain_tracking_scopes_ordered, module_id_matches, query_module_prefix,
  scope_covering_span, select_tracking_scopes,
};
pub use prop_flow::{PropFlowSite, attach_stale_prop_flows, join_prop_flows};
pub use trace::{
  ComposableShape, DEEP_WATCH_PROPERTY, ModuleLink, ModuleReactivity, ModuleSource, ModuleSummary,
  ModuleTraceState, NamedApiBag, ScopedArgument, ScopedEvidence, ScopedHelper, ScopedParameter,
  TraceConfig, TraceModulesError, TraceModulesOptions, TraceModulesReport, TraceModulesStats,
  TracerPlugin, ValueBag, ValueBagEntry, explain_scoped_helper, flatten_named_api_bags,
  is_named_api_bag_callee, merge_declaration_implementation_summary, named_api_bag,
  prepare_standalone_module_source, scoped_conditions, scoped_evidence,
  scoped_evidence_with_bindings, trace_modules, trace_modules_incremental_from_arcs,
  trace_modules_incremental_from_refs, trace_modules_incremental_with_options,
  trace_modules_with_options,
};

/// Oxc `Semantic` / AST / `Span` / `NodeId` entry points and helpers.
///
/// Pin Oxc crates to the same versions as this package's `oxc_*` dependencies.
/// Product adapters (`vue_vet_oxc`) should import from here. Ordinary source /
/// module consumers do not need this namespace.
pub mod oxc {
  pub use crate::trace::{
    TracedScript, arrow_return_type_kind, arrow_return_type_shape, build_returns_by_function,
    function_return_type_kind, function_return_type_shape, prepare_module_summary_with_config,
    trace_reactivity_with_config, trace_script_with_config,
  };
}

#[cfg(test)]
pub(crate) use trace::{
  ComposableUsageWork, NotificationWork, SummaryScanWork, TraceSeeds,
  import_binding_collect_snapshot, last_composable_usage_work, last_notification_work,
  last_summary_scan_work, trace_reactivity_seeded, trace_script_with_config,
  with_forced_full_notification,
};

#[cfg(test)]
mod oracle;
#[cfg(test)]
mod tests;
