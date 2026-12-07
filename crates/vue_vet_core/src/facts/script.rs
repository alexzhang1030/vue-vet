use serde::{Deserialize, Serialize};

use crate::diagnostics::SourceSpan;

use super::{ReactivityGraph, TemplateFacts};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptKind {
  Script,
  Setup,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptImportFact {
  pub source: String,
  pub imported: String,
  pub local: String,
  pub span: SourceSpan,
  /// `import type` / `export type` / every named specifier is `type`.
  #[serde(default, skip_serializing_if = "is_false")]
  pub type_only: bool,
  /// Full import/export declaration span (named bindings share one diagnostic).
  #[serde(default = "unset_declaration_span", skip_serializing_if = "is_unset_declaration_span")]
  pub declaration_span: SourceSpan,
}

const fn unset_declaration_span() -> SourceSpan {
  SourceSpan { offset: 0, length: 0, line: 1, column: 1 }
}

const fn is_unset_declaration_span(span: &SourceSpan) -> bool {
  span.offset == 0 && span.length == 0
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde skip_serializing_if takes &T")]
const fn is_false(value: &bool) -> bool {
  !*value
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "each flag is an independent serde-stable fact, not one state"
)]
pub struct ScriptBindingFact {
  pub name: String,
  pub reads: usize,
  pub writes: usize,
  pub span: SourceSpan,
  /// Module export (`export const`, `export function`, `export { name }`, default).
  /// Absence-of-use rules must not treat exported API as dead locals.
  #[serde(default, skip_serializing_if = "is_false")]
  pub exported: bool,
  /// Positive primitive initializer evidence (`let text = ''`, uninitialized `let`).
  /// Absence of a call/import is not proof of a nonreactive value.
  #[serde(default, skip_serializing_if = "is_false")]
  pub plain_initializer: bool,
  /// `let` / `var`, not `const`, a function, or a parameter.
  ///
  /// A plain `const` binding cannot be reassigned, so passing it as a prop is
  /// not a stale flow. `let title = 'hi'` can change without notifying the child.
  #[serde(default, skip_serializing_if = "is_false")]
  pub mutable: bool,
  /// Binding value is returned, exported, or stored in an object/array literal.
  #[serde(default, skip_serializing_if = "is_false")]
  pub escaped: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptCallFact {
  pub callee: String,
  pub assigned_to: Option<String>,
  pub resolved_import: Option<(String, String)>,
  /// Identifier argument names in source order (non-identifier args omitted).
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub argument_identifiers: Vec<String>,
  pub span: SourceSpan,
  /// Ancestor call/new callees, innermost first (`watch` wrapping `setTimeout`).
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub enclosing_callees: Vec<String>,
  /// Any argument is a function/arrow (getter-relevant for `toValue`).
  #[serde(default, skip_serializing_if = "is_false")]
  pub has_function_argument: bool,
  /// First-argument callback (Oxc symbol) schedules this same callee on itself.
  #[serde(default, skip_serializing_if = "is_false")]
  pub callback_reschedules_self: bool,
  /// Literal `flush` option (`pre` / `post` / `sync`) on the last object argument.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub flush_option: Option<String>,
  /// A `flush` key exists but is not a supported string literal.
  #[serde(default, skip_serializing_if = "is_false")]
  pub flush_option_unresolved: bool,
}

impl Default for ScriptCallFact {
  fn default() -> Self {
    Self {
      callee: String::new(),
      assigned_to: None,
      resolved_import: None,
      argument_identifiers: Vec::new(),
      span: SourceSpan { offset: 0, length: 0, line: 1, column: 1 },
      enclosing_callees: Vec::new(),
      has_function_argument: false,
      callback_reschedules_self: false,
      flush_option: None,
      flush_option_unresolved: false,
    }
  }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptMemberWriteFact {
  pub object: String,
  pub property: Option<String>,
  pub span: SourceSpan,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptDestructureFact {
  pub source_call: String,
  pub span: SourceSpan,
}

/// Identifier used as an operand where a ref object's object-identity is almost
/// certainly a mistake (arithmetic / comparison / unary), not a `.value` read.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptOperandFact {
  pub name: String,
  pub span: SourceSpan,
  /// Declaration span of the Oxc symbol this operand resolves to.
  ///
  /// Operand rules must match reactive bindings by this identity, not by name.
  /// `None` when the identifier is unresolved (global / missing).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub binding_span: Option<SourceSpan>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptBlockFacts {
  pub kind: ScriptKind,
  pub language: String,
  pub imports: Vec<ScriptImportFact>,
  pub bindings: Vec<ScriptBindingFact>,
  pub calls: Vec<ScriptCallFact>,
  pub member_writes: Vec<ScriptMemberWriteFact>,
  pub destructures: Vec<ScriptDestructureFact>,
  /// SFC-absolute end offsets of top-level `await` expressions in this block.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub top_level_await_ends: Vec<usize>,
  /// Identifiers used as binary/unary/logical operands (for ref-as-operand rules).
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub operands: Vec<ScriptOperandFact>,
  /// Watcher / effect-scope lifetime contracts extracted by the Oxc adapter.
  #[serde(default, skip_serializing_if = "super::ReactivityLifetimeFacts::is_empty")]
  pub lifetime: super::ReactivityLifetimeFacts,
  /// Neutral Vue API source-contract sites (issue #224). Absence is not proof.
  #[serde(default, skip_serializing_if = "crate::SourceContractFacts::is_empty")]
  pub source_contracts: crate::SourceContractFacts,
  /// Joined template-ref allocation/demand facts (pre-flush and memo-blocked).
  #[serde(default, skip_serializing_if = "crate::TemplateRefDemandFacts::is_empty")]
  pub template_ref_demands: crate::TemplateRefDemandFacts,
  pub reactivity_graph: std::sync::Arc<ReactivityGraph>,
  /// `vapor` attribute on this `<script>` / `<script setup>` block.
  #[serde(default, skip_serializing_if = "is_false")]
  pub vapor: bool,
  /// Opening tag span (`<script>` / `<script setup>`), SFC-absolute.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub open_span: Option<SourceSpan>,
  /// SFC-absolute spans of runtime ES module exports (`export` / `export default` /
  /// `export *`). Type-only named exports (`export type`, `export interface`) are omitted.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub runtime_export_spans: Vec<SourceSpan>,
}

impl Clone for ScriptBlockFacts {
  // The same deep-clone implementation is used directly and by Vec's
  // clone loop. Do not duplicate it in each native codegen path.
  #[inline(never)]
  fn clone(&self) -> Self {
    Self {
      kind: self.kind,
      language: self.language.clone(),
      imports: self.imports.clone(),
      bindings: self.bindings.clone(),
      calls: self.calls.clone(),
      member_writes: self.member_writes.clone(),
      destructures: self.destructures.clone(),
      top_level_await_ends: self.top_level_await_ends.clone(),
      operands: self.operands.clone(),
      lifetime: self.lifetime.clone(),
      source_contracts: self.source_contracts.clone(),
      template_ref_demands: self.template_ref_demands.clone(),
      reactivity_graph: std::sync::Arc::clone(&self.reactivity_graph),
      vapor: self.vapor,
      open_span: self.open_span,
      runtime_export_spans: self.runtime_export_spans.clone(),
    }
  }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScriptFacts {
  pub blocks: Vec<ScriptBlockFacts>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SfcFacts {
  pub template: TemplateFacts,
  pub script: ScriptFacts,
}

impl SfcFacts {
  /// Replace the preferred script block's reactivity graph with a project-linked
  /// module graph (usually after cross-file seed linking). Prefers `script setup`.
  pub fn apply_module_reactivity(&mut self, graph: std::sync::Arc<ReactivityGraph>) {
    self.apply_module_reactivity_for(ScriptKind::Setup, graph);
  }

  /// Apply a project-linked graph onto the script block of the given kind.
  /// Falls back to the first block when the preferred kind is absent.
  pub fn apply_module_reactivity_for(
    &mut self,
    kind: ScriptKind,
    graph: std::sync::Arc<ReactivityGraph>,
  ) {
    if let Some(block) = self.script.blocks.iter_mut().find(|block| block.kind == kind) {
      block.reactivity_graph = graph;
      return;
    }
    if kind == ScriptKind::Setup
      && let Some(block) = self.script.blocks.first_mut()
    {
      block.reactivity_graph = graph;
    }
  }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct VueVersion {
  pub major: u64,
  pub minor: u64,
  pub patch: u64,
}

impl VueVersion {
  #[must_use]
  pub fn parse_requirement(value: &str) -> Option<Self> {
    let version = value
      .split(|character: char| !character.is_ascii_digit() && character != '.')
      .find(|part| !part.is_empty())?;
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    Some(Self { major, minor, patch })
  }

  #[must_use]
  pub const fn is_at_least(self, major: u64, minor: u64) -> bool {
    self.major > major || (self.major == major && self.minor >= minor)
  }
}

/// Per-file analysis capabilities derived from the nearest `package.json`.
///
/// Stable Vue Vet-owned surface: rules see version/package names only, never
/// package-manager state or raw manifests.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuleEnvironment {
  pub vue_version: Option<VueVersion>,
  /// Sorted unique dependency names from nearest package.json dependency fields.
  pub packages: Vec<String>,
}

impl RuleEnvironment {
  #[must_use]
  pub fn has_package(&self, name: &str) -> bool {
    self.packages.iter().any(|package| package == name)
  }
}
