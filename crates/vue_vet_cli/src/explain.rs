//! `--explain` / `--explain-scope` early-exit commands.
use std::process::ExitCode;

use vue_vet_reporters::{
  render_finding_explain_json, render_finding_explain_text, render_rule_explain_json,
  render_rule_explain_text, render_scope_explains_json, render_scope_explains_text,
};
use vue_vet_session::Explained;

use crate::report::operational_failure;
use crate::{Cli, OutputFormat, open_session};

#[expect(clippy::print_stderr, reason = "cache stats for finding explain belong on stderr")]
pub fn run_explain(cli: &Cli, target: &str) -> ExitCode {
  let selected_groups = match crate::parse_selected_groups(&cli.group) {
    Ok(groups) => groups,
    Err(error) => return operational_failure(cli, &error),
  };
  let (session, mut progress) = match open_session(cli, &selected_groups) {
    Ok(opened) => opened,
    Err(error) => return operational_failure(cli, &error),
  };
  let explained = match session.explain(target) {
    Ok(explained) => explained,
    Err(error) => {
      progress.stop();
      return operational_failure(cli, &error.to_string());
    }
  };
  progress.stop();
  if crate::flag_enabled(cli.cache.cache_stats)
    && let Explained::Finding { cache_status, .. } = &explained
  {
    eprintln!("vue-vet cache: {cache_status}");
  }
  let output = match (&cli.format, explained) {
    (OutputFormat::Text, Explained::Rule(explain)) => Ok(render_rule_explain_text(&explain)),
    (OutputFormat::Json, Explained::Rule(explain)) => render_rule_explain_json(&explain),
    (OutputFormat::Text, Explained::Finding { explain, .. }) => {
      Ok(render_finding_explain_text(&explain))
    }
    (OutputFormat::Json, Explained::Finding { explain, .. }) => {
      render_finding_explain_json(&explain)
    }
    (OutputFormat::Sarif | OutputFormat::Github | OutputFormat::Markdown, _) => {
      return operational_failure(cli, "--explain supports --format text or json only");
    }
  };
  print_explain(cli, output)
}

#[expect(clippy::print_stderr, reason = "cache stats for scope explain belong on stderr")]
pub fn run_explain_scope(cli: &Cli, query: &str) -> ExitCode {
  let selected_groups = match crate::parse_selected_groups(&cli.group) {
    Ok(groups) => groups,
    Err(error) => return operational_failure(cli, &error),
  };
  let (session, mut progress) = match open_session(cli, &selected_groups) {
    Ok(opened) => opened,
    Err(error) => return operational_failure(cli, &error),
  };
  let (explains, cache_status) = match session.explain_scope(query) {
    Ok(result) => result,
    Err(error) => {
      progress.stop();
      return operational_failure(cli, &error.to_string());
    }
  };
  progress.stop();
  if crate::flag_enabled(cli.cache.cache_stats) {
    eprintln!("vue-vet cache: {cache_status}");
  }
  if let Some(before_path) = &cli.scope_before {
    if !matches!(cli.format, OutputFormat::Text | OutputFormat::Json) {
      return operational_failure(cli, "--scope-before supports --format text or json only");
    }
    let (before_session, mut before_progress) =
      match crate::open_session_at(cli, before_path, &selected_groups) {
        Ok(opened) => opened,
        Err(error) => return operational_failure(cli, &format!("base scope: {error}")),
      };
    let result = before_session.explain_scope(query);
    before_progress.stop();
    let (before, before_cache_status) = match result {
      Ok(result) => result,
      Err(error) => return operational_failure(cli, &format!("base scope: {error}")),
    };
    if crate::flag_enabled(cli.cache.cache_stats) {
      eprintln!("vue-vet base cache: {before_cache_status}");
    }
    let (before_conditions, before_helper) = before_session.scoped_evidence(&before);
    let (after_conditions, after_helper) = session.scoped_evidence(&explains);
    return match crate::scope_diff::compare(
      &before,
      &explains,
      [&before_conditions, &after_conditions],
    ) {
      Ok(mut diff) => {
        if let Some((before_helper, after_helper)) =
          before_helper.as_ref().zip(after_helper.as_ref())
        {
          diff.attach_helper(before_helper, after_helper);
        }
        if matches!(cli.format, OutputFormat::Json) {
          print_explain(cli, diff.render_json())
        } else {
          print_explain(cli, Ok(diff.render_text()))
        }
      }
      Err(error) => operational_failure(cli, error),
    };
  }
  let output = match cli.format {
    OutputFormat::Text => Ok(render_scope_explains_text(&explains)),
    OutputFormat::Json => render_scope_explains_json(&explains),
    OutputFormat::Sarif | OutputFormat::Github | OutputFormat::Markdown => {
      return operational_failure(cli, "--explain-scope supports --format text or json only");
    }
  };
  print_explain(cli, output)
}

#[expect(clippy::print_stdout, reason = "explain is an early-exit CLI surface")]
fn print_explain(cli: &Cli, output: Result<String, serde_json::Error>) -> ExitCode {
  match output {
    Ok(rendered) => {
      print!("{rendered}");
      ExitCode::SUCCESS
    }
    Err(error) => operational_failure(cli, &format!("failed to serialize explain output: {error}")),
  }
}
