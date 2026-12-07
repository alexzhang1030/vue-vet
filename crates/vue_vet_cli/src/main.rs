//! `vue-vet` CLI binary — thin clap front-end over `vue_vet_session`.
//!
//! Owns flags, stdout/stderr policy, exit codes, fix apply, and `--lsp` /
//! `--mcp` handoff. Do not grow analysis logic here.

use std::{io::IsTerminal, path::PathBuf, process::ExitCode, sync::Arc};

use clap::{Args, Parser, ValueEnum};
use vue_vet_cache::{Baseline, filter_diff, read_git_diff};
use vue_vet_project::{PROJECT_RULE_IDS, VAPOR_MIGRATION_RULE_IDS};
use vue_vet_reporters::{
  ReportFormat, render_reactivity_detail, render_rule_catalog_markdown, render_rule_inventory_text,
};
use vue_vet_session::{
  AnalysisSnapshot, ProgressEvent, ProjectSession, RuleGroupId, SessionOptions,
  file_analysis_registry, rule_inventory,
};

mod diff;
mod explain;
mod fixes;
mod progress;
mod reactivity_tui;
mod report;
mod scope_diff;
#[cfg(feature = "patch-verifier")]
mod verify_reactivity;

use explain::{run_explain, run_explain_scope};
use fixes::{FixMode, FixOutcome, execute_safe_edits};
use progress::{ProgressController, detect_style};
use reactivity_tui::run_reactivity_tui;
use report::{
  component_nav_digest, operational_failure, print_summary, reactivity_module_stats, report_context,
};

pub(crate) const fn flag_enabled(value: Option<bool>) -> bool {
  match value {
    Some(enabled) => enabled,
    None => false,
  }
}

#[derive(Debug, Parser)]
#[command(name = "vue-vet", version, about = "Vet your Vue codebase")]
struct Cli {
  #[arg(default_value = ".")]
  path: PathBuf,

  #[arg(long, value_enum, default_value = "text")]
  format: OutputFormat,

  #[arg(
    long,
    value_enum,
    default_value = "auto",
    value_name = "WHEN",
    help = "When to color text reports: auto (TTY; honors NO_COLOR / FORCE_COLOR), always, or never"
  )]
  color: ColorWhen,

  #[arg(
    long,
    value_enum,
    default_value = "auto",
    value_name = "WHEN",
    help = "Scan progress on stderr: auto (live TTY stderr and not CI), always (TTY status or compact logs), or never"
  )]
  progress: ProgressWhen,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Return exit code 1 for warnings as well as errors"
  )]
  deny_warnings: Option<bool>,

  /// Skip `*.test` / `*.spec` `.js`, `.ts`, and `.tsx` files.
  ///
  /// Bare `--ignore-test` is true. `=value` uses clap's boolish parser:
  /// `y` `yes` `t` `true` `on` `1`, and `n` `no` `f` `false` `off` `0`.
  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Skip *.test and *.spec .js/.ts/.tsx files. Value: yes/no, on/off, true/false, 1/0"
  )]
  ignore_test: Option<bool>,

  #[arg(long, value_name = "FILE", help = "Use an explicit vue-vet.toml")]
  config: Option<PathBuf>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Print the effective configuration as JSON and exit"
  )]
  print_config: Option<bool>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    conflicts_with_all = [
      "print_config",
      "lsp",
      "mcp",
      "explain",
      "explain_scope",
      "print_graph",
      "print_reactivity",
      "reactivity_tui",
      "fix_dry_run",
      "fix_safe",
      "baseline",
      "write_baseline",
      "diff"
    ],
    help = "Print the composed rule inventory (independent of project configuration) and exit"
  )]
  list_rules: Option<bool>,

  #[arg(
    long,
    value_name = "SLUG",
    action = clap::ArgAction::Append,
    conflicts_with_all = ["lsp", "mcp"],
    help = "Restrict scan or --list-rules to a canonical group (repeatable; union). Slugs: tracking, source-contracts, lifetime, derivation, project, vapor-migration"
  )]
  group: Vec<String>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    conflicts_with = "mcp",
    help = "Run the language server on stdio and exit when the client shuts down"
  )]
  lsp: Option<bool>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    conflicts_with = "lsp",
    help = "Run the MCP server on stdio (scan / explain / explain-scope / safe-fix preview) and exit when the client closes"
  )]
  mcp: Option<bool>,

  #[arg(
    long,
    value_name = "RULE_OR_FINDING",
    conflicts_with = "explain_scope",
    help = "Print rule docs, or scan and explain a finding id, then exit"
  )]
  explain: Option<String>,

  #[arg(
    long,
    value_name = "QUERY",
    conflicts_with = "explain",
    help = "Scan and explain tracking scope deps (binding, file:binding, @offset start-or-covering), then exit"
  )]
  explain_scope: Option<String>,

  #[arg(
    long,
    value_name = "BASE_PATH",
    requires = "explain_scope",
    conflicts_with_all = ["lsp", "mcp", "diff", "print_config", "print_graph", "print_reactivity", "reactivity_tui"],
    help = "Compare one named tracking scope against the same scope in a base checkout"
  )]
  scope_before: Option<PathBuf>,

  #[cfg(feature = "patch-verifier")]
  #[arg(
    long,
    value_name = "BASE_PATH",
    conflicts_with_all = ["explain", "explain_scope", "scope_before", "lsp", "mcp", "diff", "baseline", "print_config", "print_graph", "print_reactivity", "reactivity_tui", "list_rules", "fix_dry_run", "fix_safe", "write_baseline"],
    help = "Verify static tracking evidence for a bounded set of scopes affected by a base/head patch (JSON)"
  )]
  verify_reactivity_before: Option<PathBuf>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Print the deterministic project graph as JSON and exit"
  )]
  print_graph: Option<bool>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Print a per-module reactivity tracer breakdown after the normal report"
  )]
  print_reactivity: Option<bool>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Browse per-module reactivity facts in an interactive TUI after the normal report"
  )]
  reactivity_tui: Option<bool>,

  #[command(flatten)]
  cache: CacheArgs,

  #[arg(long, value_name = "FILE", help = "Hide diagnostics matching a versioned baseline")]
  baseline: Option<PathBuf>,

  #[arg(long, value_name = "FILE", help = "Write a versioned baseline after scanning")]
  write_baseline: Option<PathBuf>,

  #[arg(long, value_name = "REF", help = "Report changed lines plus all project findings")]
  diff: Option<String>,

  /// Analysis worker threads (oxlint-style file parallelism). Defaults to available parallelism.
  #[arg(
    long,
    value_name = "N",
    help = "Number of analysis threads (default: available parallelism)"
  )]
  threads: Option<usize>,

  #[command(flatten)]
  fix: FixArgs,
}

#[derive(Args, Debug)]
struct CacheArgs {
  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Disable the content-addressed local cache"
  )]
  no_cache: Option<bool>,

  #[arg(long, value_name = "DIR", help = "Override the local cache directory")]
  cache_dir: Option<PathBuf>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    help = "Print cache hit, miss, or recovery status on stderr"
  )]
  cache_stats: Option<bool>,
}

#[derive(Args, Debug)]
struct FixArgs {
  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    conflicts_with = "fix_safe",
    conflicts_with_all = [
      "baseline",
      "write_baseline",
      "diff",
      "print_config",
      "lsp",
      "mcp",
      "explain",
      "explain_scope",
      "print_graph",
      "print_reactivity",
      "reactivity_tui"
    ],
    help = "Validate and preview explicitly safe edits without writing files"
  )]
  fix_dry_run: Option<bool>,

  #[arg(
    long,
    num_args = 0..=1,
    default_missing_value = "true",
    require_equals = true,
    value_parser = clap::builder::BoolishValueParser::new(),
    conflicts_with = "fix_dry_run",
    conflicts_with_all = [
      "baseline",
      "write_baseline",
      "diff",
      "print_config",
      "lsp",
      "mcp",
      "explain",
      "explain_scope",
      "print_graph",
      "print_reactivity",
      "reactivity_tui"
    ],
    help = "Atomically apply explicitly safe edits and report a fresh rescan"
  )]
  fix_safe: Option<bool>,
}

impl FixArgs {
  const fn mode(&self) -> Option<FixMode> {
    if flag_enabled(self.fix_dry_run) {
      Some(FixMode::DryRun)
    } else if flag_enabled(self.fix_safe) {
      Some(FixMode::Apply)
    } else {
      None
    }
  }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputFormat {
  Text,
  Json,
  Sarif,
  Github,
  Markdown,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ColorWhen {
  Auto,
  Always,
  Never,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ProgressWhen {
  Auto,
  Always,
  Never,
}

fn color_enabled(when: ColorWhen) -> bool {
  match when {
    ColorWhen::Always => true,
    ColorWhen::Never => false,
    ColorWhen::Auto => {
      if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return false;
      }
      if std::env::var_os("FORCE_COLOR").is_some_and(|value| !value.is_empty())
        || std::env::var_os("CLICOLOR_FORCE").is_some_and(|value| !value.is_empty())
      {
        return true;
      }
      std::io::stdout().is_terminal()
    }
  }
}

fn progress_enabled(when: ProgressWhen) -> bool {
  match when {
    ProgressWhen::Always => true,
    ProgressWhen::Never => false,
    ProgressWhen::Auto => {
      if std::env::var_os("CI").is_some_and(|value| !value.is_empty()) {
        return false;
      }
      std::io::stderr().is_terminal()
    }
  }
}

impl From<OutputFormat> for ReportFormat {
  fn from(format: OutputFormat) -> Self {
    match format {
      OutputFormat::Text | OutputFormat::Markdown => Self::Text,
      OutputFormat::Json => Self::Json,
      OutputFormat::Sarif => Self::Sarif,
      OutputFormat::Github => Self::Github,
    }
  }
}

#[expect(
  clippy::print_stderr,
  clippy::print_stdout,
  reason = "a CLI must emit requested output and report operational errors"
)]
fn main() -> ExitCode {
  let cli = Cli::parse();
  let selected_groups = match parse_selected_groups(&cli.group) {
    Ok(groups) => groups,
    Err(error) => return operational_failure(&cli, &error),
  };
  if flag_enabled(cli.list_rules) {
    return run_list_rules(&cli, &selected_groups);
  }
  if matches!(cli.format, OutputFormat::Markdown) {
    return operational_failure(&cli, "--format markdown is only supported with --list-rules");
  }
  if flag_enabled(cli.lsp) {
    return match vue_vet_lsp::run_stdio() {
      Ok(()) => ExitCode::SUCCESS,
      Err(error) => {
        eprintln!("vue-vet: failed to start language server: {error}");
        ExitCode::from(2)
      }
    };
  }
  if flag_enabled(cli.mcp) {
    return match vue_vet_mcp::run_stdio(cli.path) {
      Ok(()) => ExitCode::SUCCESS,
      Err(error) => {
        eprintln!("vue-vet: failed to start MCP server: {error}");
        ExitCode::from(2)
      }
    };
  }
  if let Some(target) = cli.explain.as_deref() {
    return run_explain(&cli, target);
  }
  if let Some(query) = cli.explain_scope.as_deref() {
    return run_explain_scope(&cli, query);
  }
  #[cfg(feature = "patch-verifier")]
  if let Some(base) = &cli.verify_reactivity_before {
    return verify_reactivity::run(&cli, base, &selected_groups);
  }
  let (session, mut progress) = match open_session(&cli, &selected_groups) {
    Ok(opened) => opened,
    Err(error) => return operational_failure(&cli, &error),
  };
  if flag_enabled(cli.print_config) {
    progress.stop();
    return match serde_json::to_string_pretty(session.config()) {
      Ok(output) => {
        println!("{output}");
        ExitCode::SUCCESS
      }
      Err(error) => {
        operational_failure(&cli, &format!("failed to serialize effective config: {error}"))
      }
    };
  }
  match session.analyze() {
    Ok(mut snapshot) => {
      let fix_outcome = match run_requested_fixes(&cli, &session, &mut snapshot) {
        Ok(outcome) => outcome,
        Err(error) => return fail_with_progress(&cli, &mut progress, &error),
      };
      if let Some(path) = &cli.baseline {
        let baseline = match Baseline::read(path) {
          Ok(baseline) => baseline,
          Err(error) => {
            return fail_with_progress(&cli, &mut progress, &error.to_string());
          }
        };
        snapshot.summary = Arc::new(baseline.filter(Arc::unwrap_or_clone(snapshot.summary)));
      }
      let mut diff_comparison = None;
      if let Some(reference) = &cli.diff {
        let directory = session.workspace_root();
        let changed = match read_git_diff(directory, reference) {
          Ok(changed) => changed,
          Err(error) => {
            return fail_with_progress(&cli, &mut progress, &error.to_string());
          }
        };
        let upstream = cli
          .baseline
          .as_ref()
          .and_then(|_| diff::compare_upstream(&session, &snapshot, &changed, reference));
        let mut summary = filter_diff(Arc::unwrap_or_clone(snapshot.summary), &changed);
        if let Some(upstream) = upstream {
          let finding_ids = upstream
            .diagnostics
            .iter()
            .map(|finding| {
              vue_vet_reporters::report_diagnostic_id(finding, &snapshot.analyzed_files)
            })
            .collect();
          diff_comparison = Some(vue_vet_reporters::DiffComparison {
            base_commit: upstream.base_commit,
            finding_ids,
            single_restored_source: upstream.single_restored_source,
          });
          summary.diagnostics.extend(upstream.diagnostics);
          summary = summary.finish();
        }
        snapshot.summary = Arc::new(summary);
      }
      if let Some(path) = &cli.write_baseline
        && let Err(error) = Baseline::from_summary(&snapshot.summary).write(path)
      {
        return fail_with_progress(&cli, &mut progress, &error.to_string());
      }
      progress.emit(&ProgressEvent::WritingReport);
      progress.stop();
      if flag_enabled(cli.cache.cache_stats) {
        eprintln!("vue-vet cache: {}", snapshot.cache_status);
      }
      if let Some((mode, outcome)) = fix_outcome {
        print_fix_outcome(mode, outcome);
      }
      if flag_enabled(cli.print_graph) {
        return match serde_json::to_string_pretty(&snapshot.graph) {
          Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
          }
          Err(error) => {
            operational_failure(&cli, &format!("failed to serialize project graph: {error}"))
          }
        };
      }
      if flag_enabled(cli.reactivity_tui) && !matches!(cli.format, OutputFormat::Text) {
        return operational_failure(&cli, "--reactivity-tui requires --format text");
      }
      let report_context =
        vue_vet_reporters::ReportContext { diff_comparison, ..report_context(&cli, &snapshot) };
      if let Err(error) = print_summary(&snapshot.summary, cli.format, &report_context) {
        return operational_failure(&cli, &format!("failed to serialize report: {error}"));
      }
      if flag_enabled(cli.print_reactivity)
        && !flag_enabled(cli.reactivity_tui)
        && matches!(cli.format, OutputFormat::Text)
        && let Some(digest) = &report_context.reactivity
      {
        print!("{}", render_reactivity_detail(digest));
      }
      if flag_enabled(cli.reactivity_tui) {
        let module_stats = reactivity_module_stats(&snapshot.graph.module_reactivity);
        let component_nav = component_nav_digest(&snapshot.graph);
        if let Err(error) =
          run_reactivity_tui(&module_stats, snapshot.graph.reactivity_error.clone(), &component_nav)
        {
          return operational_failure(&cli, &error);
        }
      }
      if snapshot.summary.fails(flag_enabled(cli.deny_warnings)) {
        ExitCode::from(1)
      } else {
        ExitCode::SUCCESS
      }
    }
    Err(error) => fail_with_progress(&cli, &mut progress, &error.to_string()),
  }
}

pub(crate) fn open_session(
  cli: &Cli,
  selected_groups: &[RuleGroupId],
) -> Result<(ProjectSession, ProgressController), String> {
  open_session_at(cli, &cli.path, selected_groups)
}

fn open_session_at(
  cli: &Cli,
  path: &std::path::Path,
  selected_groups: &[RuleGroupId],
) -> Result<(ProjectSession, ProgressController), String> {
  let mut session = ProjectSession::open(SessionOptions {
    root: path.to_path_buf(),
    config_path: cli.config.clone(),
    cache_dir: cli.cache.cache_dir.clone(),
    no_cache: flag_enabled(cli.cache.no_cache) || cli.fix.mode().is_some(),
    threads: cli.threads,
    selected_groups: selected_groups.to_vec(),
  })
  .map_err(|error| error.to_string())?;
  if let Some(enabled) = cli.ignore_test {
    session.set_ignore_test(enabled);
  }
  let progress = ProgressController::start(detect_style(progress_enabled(cli.progress)));
  let session = match progress.reporter() {
    Some(reporter) => session.with_progress(reporter),
    None => session,
  };
  Ok((session, progress))
}

pub(crate) fn parse_selected_groups(slugs: &[String]) -> Result<Vec<RuleGroupId>, String> {
  let mut groups = Vec::with_capacity(slugs.len());
  for slug in slugs {
    let Some(group) = RuleGroupId::parse_slug(slug) else {
      let expected =
        RuleGroupId::ALL.iter().map(|group| group.slug()).collect::<Vec<_>>().join(", ");
      return Err(format!("unknown rule group `{slug}`; expected one of {expected}"));
    };
    groups.push(group);
  }
  Ok(vue_vet_session::normalize_groups(&groups))
}

#[expect(clippy::print_stdout, reason = "list-rules is an early-exit CLI surface")]
fn run_list_rules(cli: &Cli, groups: &[RuleGroupId]) -> ExitCode {
  let inventory = rule_inventory(groups);
  match cli.format {
    OutputFormat::Json => match serde_json::to_string_pretty(&inventory) {
      Ok(output) => {
        println!("{output}");
        ExitCode::SUCCESS
      }
      Err(error) => {
        operational_failure(cli, &format!("failed to serialize rule inventory: {error}"))
      }
    },
    OutputFormat::Text => {
      print!("{}", render_rule_inventory_text(&inventory));
      ExitCode::SUCCESS
    }
    OutputFormat::Markdown => {
      print!(
        "{}",
        render_rule_catalog_markdown(
          &file_analysis_registry().metadata(),
          &PROJECT_RULE_IDS,
          &VAPOR_MIGRATION_RULE_IDS,
        )
      );
      ExitCode::SUCCESS
    }
    OutputFormat::Sarif | OutputFormat::Github => {
      operational_failure(cli, "--list-rules supports --format text, json, or markdown only")
    }
  }
}

fn fail_with_progress(cli: &Cli, progress: &mut ProgressController, message: &str) -> ExitCode {
  progress.stop();
  operational_failure(cli, message)
}

fn run_requested_fixes(
  cli: &Cli,
  session: &ProjectSession,
  snapshot: &mut AnalysisSnapshot,
) -> Result<Option<(FixMode, FixOutcome)>, String> {
  let Some(mode) = cli.fix.mode() else {
    return Ok(None);
  };
  let edits = snapshot
    .summary
    .diagnostics
    .iter()
    .flat_map(|diagnostic| diagnostic.edits.iter().cloned())
    .collect::<Vec<_>>();
  let outcome = execute_safe_edits(&cli.path, edits, mode).map_err(|error| error.to_string())?;
  if mode == FixMode::Apply && outcome.changed() {
    *snapshot = session.analyze_fresh().map_err(|error| error.to_string())?;
  }
  Ok(Some((mode, outcome)))
}

#[expect(clippy::print_stderr, reason = "fix summaries belong on CLI stderr")]
fn print_fix_outcome(mode: FixMode, outcome: FixOutcome) {
  let action = if mode == FixMode::DryRun { "would apply" } else { "applied" };
  let edit_label = if outcome.edit_count() == 1 { "edit" } else { "edits" };
  let file_label = if outcome.file_count() == 1 { "file" } else { "files" };
  eprintln!(
    "vue-vet fixes: {action} {} safe {edit_label} to {} {file_label}",
    outcome.edit_count(),
    outcome.file_count()
  );
}
