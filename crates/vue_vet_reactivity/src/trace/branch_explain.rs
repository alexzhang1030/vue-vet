//! Opt-in branch projection over the span-backed reads from the ordinary graph.
use std::fmt::Write;

use oxc_ast::{
  AstKind,
  ast::{BinaryOperator, Expression, LogicalOperator, UnaryOperator},
};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;
use vue_vet_core::{ReactiveGuardRole, ScopeExplain, ScopeExplainDep, SourceSpan};

use super::{ModuleSource, reads::guard_snapshot_read, summary::visit_module_semantic};

/// Read offsets and conditions for one already explained scope. Failure to
/// match source or guards is unknown, never evidence of missing tracking.
#[cold]
pub fn scoped_conditions(module: &ModuleSource, scope: &ScopeExplain) -> Vec<(usize, String)> {
  let mut result = Vec::new();
  if scope.tracks.iter().any(has_branch)
    && visit_module_semantic(module, &mut |semantic| {
      conditions_in(semantic, module.source_offset, scope, &mut result);
    })
    .is_err()
  {
    result.clear();
  }
  result
}

pub(super) fn conditions_in(
  semantic: &Semantic<'_>,
  base: usize,
  scope: &ScopeExplain,
  result: &mut Vec<(usize, String)>,
) {
  for read in scope.tracks.iter().filter(|read| has_branch(read)) {
    if let Some(condition) = condition_for(semantic, base, scope.span, read) {
      result.push((read.span.offset, condition));
    }
  }
}

pub(super) fn has_branch(read: &ScopeExplainDep) -> bool {
  read.guard_evidence.iter().any(|guard| guard.role == ReactiveGuardRole::BranchTest)
}

fn condition_for(
  semantic: &Semantic<'_>,
  base: usize,
  scope: SourceSpan,
  read: &ScopeExplainDep,
) -> Option<String> {
  let mut selected = None;
  let mut required = 0u64;
  for (i, guard) in read.guard_evidence.iter().enumerate() {
    if guard.role == ReactiveGuardRole::BranchTest {
      required |= 1u64.checked_shl(u32::try_from(i).ok()?)?;
    }
  }
  for node in semantic.nodes() {
    let (predicate, expected) = match node.kind() {
      AstKind::IfStatement(stmt) if contains_at(scope, base, stmt.span) => {
        if contains_read(stmt.consequent.span(), base, read.span) {
          (&stmt.test, true)
        } else if stmt
          .alternate
          .as_ref()
          .is_some_and(|alt| contains_read(alt.span(), base, read.span))
        {
          (&stmt.test, false)
        } else {
          continue;
        }
      }
      AstKind::ConditionalExpression(expr) if contains_at(scope, base, expr.span) => {
        if contains_read(expr.consequent.span(), base, read.span) {
          (&expr.test, true)
        } else if contains_read(expr.alternate.span(), base, read.span) {
          (&expr.test, false)
        } else {
          continue;
        }
      }
      _ => continue,
    };
    // Several enclosing tests can reuse the same snapshot read and collapse
    // to one existing guard row. Do not assign that row to just one test.
    if selected.replace((predicate, expected)).is_some() {
      return None;
    }
  }
  let (predicate, expected) = selected?;
  let mut writer = PredicateWriter { semantic, read, base, seen: 0, text: String::new() };
  writer.predicate(predicate, 8)?;
  if writer.seen != required {
    return None;
  }
  writer.text.push_str(if expected { " is true" } else { " is false" });
  Some(writer.text)
}

const fn contains_at(outer: SourceSpan, base: usize, inner: Span) -> bool {
  let start = base.saturating_add(inner.start as usize);
  let end = base.saturating_add(inner.end as usize);
  outer.offset <= start && end <= outer.offset.saturating_add(outer.length)
}

const fn contains_read(outer: Span, base: usize, inner: SourceSpan) -> bool {
  let start = base.saturating_add(outer.start as usize);
  let end = base.saturating_add(outer.end as usize);
  start <= inner.offset && inner.offset.saturating_add(inner.length) <= end
}

struct PredicateWriter<'a, 's> {
  semantic: &'a Semantic<'s>,
  read: &'a ScopeExplainDep,
  base: usize,
  seen: u64,
  text: String,
}

impl PredicateWriter<'_, '_> {
  // Source shape, not JavaScript equivalence. Conjunction order matters.
  fn predicate(&mut self, expr: &Expression<'_>, depth: u8) -> Option<()> {
    let next = depth.checked_sub(1)?;
    match operand(expr) {
      Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
        self.predicate(&logical.left, next)?;
        self.text.push_str(" && ");
        self.predicate(&logical.right, next)?;
      }
      Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
        self.text.push_str("!(");
        self.predicate(&unary.argument, next)?;
        self.text.push(')');
      }
      Expression::BinaryExpression(binary) => {
        let operator = match binary.operator {
          BinaryOperator::StrictEquality => " === ",
          BinaryOperator::StrictInequality => " !== ",
          BinaryOperator::LessThan => " < ",
          BinaryOperator::LessEqualThan => " <= ",
          BinaryOperator::GreaterThan => " > ",
          BinaryOperator::GreaterEqualThan => " >= ",
          _ => return None,
        };
        self.input(&binary.left)?;
        self.text.push_str(operator);
        let strict = matches!(
          binary.operator,
          BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        match operand(&binary.right) {
          Expression::NumericLiteral(value) if value.value.is_finite() => {
            // Reuse Oxc's JavaScript number printer instead of linking the
            // Rust float Display/precision machinery into the cold compare path.
            self.text.push_str(&value.value.to_js_string());
          }
          Expression::StringLiteral(value) if strict && value.value.len() <= 64 => {
            write!(self.text, "{:?}", value.value.as_str()).ok()?;
          }
          Expression::BooleanLiteral(value) if strict => {
            self.text.push_str(if value.value { "true" } else { "false" });
          }
          _ => return None,
        }
      }
      _ => self.input(expr)?,
    }
    (self.text.len() <= 256).then_some(())
  }

  fn input(&mut self, expr: &Expression<'_>) -> Option<()> {
    let span = match operand(expr) {
      Expression::Identifier(reference) => {
        guard_snapshot_read(self.semantic, reference).unwrap_or(reference.span)
      }
      Expression::StaticMemberExpression(member)
        if !member.optional && member.object.get_identifier_reference().is_some() =>
      {
        member.span
      }
      _ => return None,
    };
    let offset = self.base.saturating_add(span.start as usize);
    let length = (span.end - span.start) as usize;
    let mut matches = self.read.guard_evidence.iter().enumerate().filter(|(_, guard)| {
      guard.role == ReactiveGuardRole::BranchTest
        && guard.span.offset == offset
        && guard.span.length == length
    });
    let (i, guard) = matches.next()?;
    if matches.next().is_some() || guard.binding.contains('@') {
      return None;
    }
    self.seen |= 1u64.checked_shl(u32::try_from(i).ok()?)?;
    self.text.push_str(&guard.binding);
    if let Some(property) = &guard.property {
      self.text.push('.');
      self.text.push_str(property);
    }
    Some(())
  }
}

pub(super) fn operand<'a, 'b>(mut expr: &'a Expression<'b>) -> &'a Expression<'b> {
  while let Expression::ParenthesizedExpression(paren) = expr {
    expr = &paren.expression;
  }
  expr
}
