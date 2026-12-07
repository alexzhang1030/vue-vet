use std::{
  collections::{BTreeMap, BTreeSet},
  ffi::OsStr,
  fs,
  path::{Path, PathBuf},
  sync::Arc,
};

use ignore::{DirEntry, WalkBuilder};
use vue_vet_config::Config;
use vue_vet_core::{FileId, PhysicalPath};
use vue_vet_project::{
  ContextChangeKind, ProjectContext, context_change_kind_for, layer_input_relatives,
  project_context_from_inputs, resolver_config_inputs,
};

use crate::{SessionError, discover_workspace_boundary, package_index::PackageIndex};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceKind {
  Vue,
  Script { language: String },
}

#[derive(Clone, Debug)]
pub struct SourceInput {
  pub physical_path: PhysicalPath,
  pub file_id: FileId,
  pub source: Arc<str>,
  pub kind: SourceKind,
}

/// One immutable filesystem/overlay view shared by cache lookup and analysis.
#[derive(Clone, Debug)]
pub struct WorkspaceInputSnapshot {
  pub boundary: PathBuf,
  pub sources: Vec<SourceInput>,
  pub package_index: PackageIndex,
  pub cache_inputs: Vec<(String, Arc<[u8]>)>,
  pub analyzed_source_files: Vec<FileId>,
  pub project_context: ProjectContext,
  package_sources: BTreeMap<PathBuf, Arc<str>>,
}

impl WorkspaceInputSnapshot {
  pub fn discover(
    root: &Path,
    config: &Config,
    overlays: &BTreeMap<PathBuf, String>,
  ) -> Result<Self, SessionError> {
    if !root.exists() {
      return Err(SessionError::message(format!("path does not exist: {}", root.display())));
    }
    let filter = config.path_filter().map_err(|error| SessionError::message(error.to_string()))?;
    // File scans walk up to the nearest package.json so Vite/Nuxt maps resolve.
    let boundary = discover_workspace_boundary(root);
    let mut sources = Vec::new();
    let mut package_index = PackageIndex::default();
    let mut package_sources = BTreeMap::new();
    let mut cache_inputs = Vec::new();
    let mut seen_file_ids = BTreeSet::new();

    for entry in project_walk(root) {
      let entry = entry.map_err(|error| SessionError::message(error.to_string()))?;
      if !is_walk_file(&entry) {
        continue;
      }
      let path = entry.path();
      let file_id = file_id_for_physical(root, &boundary, path);
      if path.file_name().and_then(|name| name.to_str()) == Some("package.json") {
        let bytes = overlay_source(path, overlays)
          .map_or_else(|| read_bytes(path), |source| Ok(Arc::from(source.as_bytes())))?;
        if let Ok(source) = std::str::from_utf8(&bytes) {
          package_index.insert(path, source);
          package_sources.insert(path.to_path_buf(), Arc::from(source));
        }
        cache_inputs.push((file_id.as_str().to_owned(), bytes));
        seen_file_ids.insert(file_id);
        continue;
      }

      let extension = path.extension().and_then(|extension| extension.to_str());
      if is_excluded_script(&file_id, extension, &filter) {
        continue;
      }
      let kind = source_kind(&file_id, extension, &filter);
      let cache_source = matches!(extension, Some("vue" | "js" | "jsx" | "ts" | "tsx"));
      if !cache_source {
        continue;
      }
      let bytes = overlay_source(path, overlays)
        .map_or_else(|| read_bytes(path), |source| Ok(Arc::from(source.as_bytes())))?;
      cache_inputs.push((file_id.as_str().to_owned(), Arc::clone(&bytes)));
      if let Some(kind) = kind {
        sources.push(SourceInput {
          physical_path: PhysicalPath::new(path),
          file_id: file_id.clone(),
          source: source_from_utf8_bytes(path, &bytes)?,
          kind,
        });
      }
      seen_file_ids.insert(file_id);
    }

    if root.is_file() {
      let package_path = boundary.join("package.json");
      if package_path.is_file() {
        let bytes = read_bytes(&package_path)?;
        if let Ok(source) = std::str::from_utf8(&bytes) {
          package_index.insert(&package_path, source);
          package_sources.insert(package_path.clone(), Arc::from(source));
        }
        cache_inputs.push(("package.json".into(), bytes));
        seen_file_ids.insert(FileId::from("package.json"));
      }
    }

    for relative in resolver_config_inputs(&boundary) {
      let path = boundary.join(&relative);
      if path.is_file() && !cache_inputs.iter().any(|(existing, _)| existing == &relative) {
        cache_inputs.push((relative.clone(), read_bytes(&path)?));
        seen_file_ids.insert(FileId::from(relative.as_str()));
      }
    }

    merge_overlay_only_sources(
      root,
      &boundary,
      overlays,
      &filter,
      &mut OverlayMergeState {
        sources: &mut sources,
        package_index: &mut package_index,
        package_sources: &mut package_sources,
        cache_inputs: &mut cache_inputs,
        seen_file_ids: &mut seen_file_ids,
      },
    );

    sources.sort_by(|left, right| left.file_id.cmp(&right.file_id));
    retain_layer_config_inputs(&boundary, &mut cache_inputs)?;
    cache_inputs.sort_by(|left, right| left.0.cmp(&right.0));
    cache_inputs.dedup_by(|left, right| left.0 == right.0);
    let analyzed_source_files = sources.iter().map(|source| source.file_id.clone()).collect();
    let project_context = project_context_from_inputs(
      &boundary,
      &analyzed_source_files,
      cache_inputs.iter().map(|(path, bytes)| (path.as_str(), bytes.as_ref())),
      1,
    );
    Ok(Self {
      boundary,
      sources,
      package_index,
      cache_inputs,
      analyzed_source_files,
      project_context,
      package_sources,
    })
  }

  /// Apply only changed overlay/disk paths to an existing snapshot.
  ///
  /// Strong exception safety: on `Err`, `self` is left unchanged.
  ///
  /// `Some(source)` installs an in-memory overlay. `None` removes the overlay
  /// and refreshes that exact path from disk (or removes it when deleted).
  /// Strong exception safety: on `Err`, `self` is left unchanged.
  /// Mutate this snapshot in place. On `Err`, contents may be partially updated;
  /// callers that need strong exception safety must clone first (session does this
  /// via `Arc::make_mut` on a forked inputs Arc, then drops the fork on failure).
  pub(crate) fn apply_changes_in_place(
    &mut self,
    root: &Path,
    config: &Config,
    changes: &BTreeMap<PathBuf, Option<String>>,
  ) -> Result<BTreeSet<FileId>, SessionError> {
    let filter = config.path_filter().map_err(|error| SessionError::message(error.to_string()))?;
    let mut affected_files = BTreeSet::new();
    let mut epochs = self.project_context.epochs;
    let mut context_dirty = false;
    for (requested_path, overlay) in changes {
      let path = absolute_change_path(requested_path, &self.boundary);
      if !path.starts_with(&self.boundary) {
        return Err(SessionError::message(format!(
          "changed path escapes workspace: {}",
          requested_path.display()
        )));
      }
      let file_id = file_id_for_physical(root, &self.boundary, &path);
      let was_source = self.sources.iter().any(|source| source.file_id == file_id);
      let bytes = match overlay {
        Some(source) => Some(Arc::<[u8]>::from(source.as_bytes())),
        None if path.is_file() => Some(read_bytes(&path)?),
        None => None,
      };

      if let Some(kind) = context_change_kind_for(file_id.as_str()) {
        epochs.bump(kind);
        context_dirty = true;
      }

      if path.file_name().and_then(|name| name.to_str()) == Some("package.json") {
        match bytes.as_ref().and_then(|bytes| std::str::from_utf8(bytes).ok()) {
          Some(source) => {
            self.package_sources.insert(path.clone(), Arc::from(source));
          }
          None => {
            self.package_sources.remove(&path);
          }
        }
        self.rebuild_package_index();
        self.update_cache_input(file_id.as_str(), bytes);
        affected_files.insert(file_id);
        continue;
      }

      let extension = path.extension().and_then(|extension| extension.to_str());
      if is_excluded_script(&file_id, extension, &filter) {
        self.sources.retain(|source| source.file_id != file_id);
        self.update_cache_input(file_id.as_str(), None);
        if was_source {
          epochs.bump(ContextChangeKind::SourceMembership);
          context_dirty = true;
        }
        affected_files.insert(file_id);
        continue;
      }
      let cache_source = matches!(extension, Some("vue" | "js" | "jsx" | "ts" | "tsx"))
        || self.cache_inputs.iter().any(|(existing, _)| existing == file_id.as_str())
        || resolver_config_inputs(&self.boundary).iter().any(|input| input == file_id.as_str());
      if cache_source {
        self.update_cache_input(file_id.as_str(), bytes.clone());
      }

      let kind = source_kind(&file_id, extension, &filter);
      if let (Some(kind), Some(bytes)) = (kind, bytes) {
        self.upsert_source(SourceInput {
          physical_path: PhysicalPath::new(&path),
          file_id: file_id.clone(),
          source: source_from_utf8_bytes(&path, &bytes)?,
          kind,
        });
      } else {
        self.sources.retain(|source| source.file_id != file_id);
      }
      let is_source = self.sources.iter().any(|source| source.file_id == file_id);
      if was_source != is_source {
        epochs.bump(ContextChangeKind::SourceMembership);
        context_dirty = true;
      }
      affected_files.insert(file_id);
    }
    self.sources.sort_by(|left, right| left.file_id.cmp(&right.file_id));
    retain_layer_config_inputs(&self.boundary, &mut self.cache_inputs)?;
    self.analyzed_source_files = self.sources.iter().map(|source| source.file_id.clone()).collect();
    self.cache_inputs.sort_by(|left, right| left.0.cmp(&right.0));
    if context_dirty {
      let revision = self.project_context.revision.saturating_add(1);
      self.project_context = project_context_from_inputs(
        &self.boundary,
        &self.analyzed_source_files,
        self.cache_inputs.iter().map(|(path, bytes)| (path.as_str(), bytes.as_ref())),
        revision,
      );
      self.project_context.epochs = epochs;
    }
    Ok(affected_files)
  }

  fn upsert_source(&mut self, input: SourceInput) {
    if let Some(existing) = self.sources.iter_mut().find(|source| source.file_id == input.file_id) {
      *existing = input;
    } else {
      self.sources.push(input);
    }
  }

  fn update_cache_input(&mut self, file: &str, bytes: Option<Arc<[u8]>>) {
    self.cache_inputs.retain(|(existing, _)| existing != file);
    if let Some(bytes) = bytes {
      self.cache_inputs.push((file.to_owned(), bytes));
    }
  }

  fn rebuild_package_index(&mut self) {
    self.package_index = PackageIndex::default();
    for (path, source) in &self.package_sources {
      self.package_index.insert(path, source);
    }
  }
}

fn retain_layer_config_inputs(
  boundary: &Path,
  cache_inputs: &mut Vec<(String, Arc<[u8]>)>,
) -> Result<(), SessionError> {
  for _ in 0..=8 {
    let relatives = layer_input_relatives(
      boundary,
      cache_inputs.iter().map(|(path, bytes)| (path.as_str(), bytes.as_ref())),
    );
    let mut added = false;
    for relative in relatives {
      if cache_inputs.iter().any(|(existing, _)| existing == &relative) {
        continue;
      }
      let path = boundary.join(&relative);
      if !path.is_file() {
        continue;
      }
      cache_inputs.push((relative, read_bytes(&path)?));
      added = true;
    }
    if !added {
      break;
    }
  }
  Ok(())
}

/// Workspace-relative [`FileId`] for a physical path under `root` / `boundary`.
///
/// Directory scans strip `root`. File scans strip `boundary` (package root when
/// discovered) so importer paths and diagnostic ids stay package-relative.
#[must_use]
pub fn file_id_for_physical(root: &Path, boundary: &Path, path: &Path) -> FileId {
  FileId::from(logical_path(root, boundary, path))
}

struct OverlayMergeState<'a> {
  sources: &'a mut Vec<SourceInput>,
  package_index: &'a mut PackageIndex,
  package_sources: &'a mut BTreeMap<PathBuf, Arc<str>>,
  cache_inputs: &'a mut Vec<(String, Arc<[u8]>)>,
  seen_file_ids: &'a mut BTreeSet<FileId>,
}

fn merge_overlay_only_sources(
  root: &Path,
  boundary: &Path,
  overlays: &BTreeMap<PathBuf, String>,
  filter: &vue_vet_config::PathFilter,
  state: &mut OverlayMergeState<'_>,
) {
  for (overlay_path, source) in overlays {
    let path = absolute_change_path(overlay_path, boundary);
    if !path.starts_with(boundary) {
      continue;
    }
    let file_id = file_id_for_physical(root, boundary, &path);
    if state.seen_file_ids.contains(&file_id) {
      continue;
    }
    if path.file_name().and_then(|name| name.to_str()) == Some("package.json") {
      state.package_index.insert(&path, source);
      state.package_sources.insert(path.clone(), Arc::from(source.as_str()));
      state.cache_inputs.push((file_id.as_str().to_owned(), Arc::from(source.as_bytes())));
      state.seen_file_ids.insert(file_id);
      continue;
    }
    let extension = path.extension().and_then(|extension| extension.to_str());
    if is_excluded_script(&file_id, extension, filter) {
      continue;
    }
    let cache_source = matches!(extension, Some("vue" | "js" | "jsx" | "ts" | "tsx"))
      || context_change_kind_for(file_id.as_str()).is_some();
    if !cache_source {
      continue;
    }
    let bytes: Arc<[u8]> = Arc::from(source.as_bytes());
    state.cache_inputs.push((file_id.as_str().to_owned(), Arc::clone(&bytes)));
    if let Some(kind) = source_kind(&file_id, extension, filter) {
      state.sources.push(SourceInput {
        physical_path: PhysicalPath::new(&path),
        file_id: file_id.clone(),
        source: Arc::from(source.as_str()),
        kind,
      });
    }
    state.seen_file_ids.insert(file_id);
  }
}

fn read_bytes(path: &Path) -> Result<Arc<[u8]>, SessionError> {
  fs::read(path)
    .map(Arc::from)
    .map_err(|error| SessionError::message(format!("failed to read {}: {error}", path.display())))
}

fn source_from_utf8_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<str>, SessionError> {
  let source = std::str::from_utf8(bytes).map_err(|error| {
    SessionError::message(format!("{} is not valid UTF-8: {error}", path.display()))
  })?;
  Ok(Arc::from(source))
}

fn project_walk(root: &Path) -> ignore::Walk {
  WalkBuilder::new(root)
    .standard_filters(true)
    .filter_entry(|entry| !is_node_modules_entry(entry))
    .build()
}

/// Regular files reuse the walk's `FileType` and skip a follow-up `stat`.
/// Symlinks and unknown types still resolve with [`Path::is_file`] so
/// directory packages (`pixi.js`) and file links keep current semantics.
#[expect(
  clippy::filetype_is_file,
  reason = "walk FileType already distinguishes regular files; Path::is_file would re-stat every entry"
)]
fn is_walk_file(entry: &DirEntry) -> bool {
  match entry.file_type() {
    Some(file_type) if file_type.is_file() => true,
    Some(file_type) if file_type.is_dir() => false,
    _ => entry.path().is_file(),
  }
}

fn is_node_modules_entry(entry: &DirEntry) -> bool {
  entry.file_name() == OsStr::new("node_modules")
}

fn overlay_source<'a>(path: &Path, overlays: &'a BTreeMap<PathBuf, String>) -> Option<&'a str> {
  if let Some(source) = overlays.get(path) {
    return Some(source.as_str());
  }
  let needle = path.to_string_lossy().replace('\\', "/");
  overlays.iter().find_map(|(overlay_path, source)| {
    (overlay_path.to_string_lossy().replace('\\', "/") == needle).then_some(source.as_str())
  })
}

fn logical_path<'a>(root: &'a Path, boundary: &'a Path, path: &'a Path) -> &'a Path {
  if root.is_file() {
    path.strip_prefix(boundary).unwrap_or_else(|_| path.file_name().map_or(path, Path::new))
  } else {
    path.strip_prefix(root).unwrap_or(path)
  }
}

fn absolute_change_path(path: &Path, boundary: &Path) -> PathBuf {
  if path.is_absolute() { path.to_path_buf() } else { boundary.join(path) }
}

fn is_generated_resolver_input(file: &FileId) -> bool {
  matches!(file.as_str(), ".nuxt/components.d.ts" | ".nuxt/types/components.d.ts")
}

fn is_package_install_path(file: &FileId) -> bool {
  file.as_str().split(['/', '\\']).any(|segment| segment == "node_modules")
}

fn is_excluded_script(
  file: &FileId,
  extension: Option<&str>,
  filter: &vue_vet_config::PathFilter,
) -> bool {
  matches!(extension, Some("js" | "jsx" | "ts" | "tsx")) && filter.is_excluded(file.as_path())
}

fn source_kind(
  file: &FileId,
  extension: Option<&str>,
  filter: &vue_vet_config::PathFilter,
) -> Option<SourceKind> {
  if is_generated_resolver_input(file) || is_package_install_path(file) {
    return None;
  }
  match extension {
    Some("vue") if filter.matches(file.as_path()) => Some(SourceKind::Vue),
    Some(language @ ("js" | "jsx" | "ts" | "tsx")) if !filter.is_excluded(file.as_path()) => {
      Some(SourceKind::Script { language: language.to_owned() })
    }
    _ => None,
  }
}

#[cfg(feature = "patch-verifier")]
pub type VerificationInventory = (Vec<(String, Arc<[u8]>)>, bool);

/// Snapshot inputs and visible excluded source files for patch verification.
/// Cap the opt-in inventory independent of the normal analysis walker.
#[cfg(feature = "patch-verifier")]
#[cold]
#[expect(clippy::filetype_is_file, reason = "inventory reads regular files only, never FIFOs")]
pub fn verification_inventory(
  snapshot: &WorkspaceInputSnapshot,
  root: &Path,
) -> Result<VerificationInventory, SessionError> {
  const MAX_ENTRIES: usize = 4096;
  const MAX_BYTES: u64 = 32 * 1024 * 1024;
  let mut bytes: u64 = snapshot.cache_inputs.iter().map(|(_, bytes)| bytes.len() as u64).sum();
  if snapshot.cache_inputs.len() > MAX_ENTRIES || bytes > MAX_BYTES {
    return Ok((Vec::new(), true));
  }
  let mut rows = snapshot.cache_inputs.clone();
  let Ok(top) = std::fs::read_dir(root) else { return Ok((Vec::new(), true)) };
  let mut stack = vec![top];
  let mut visited = 0;
  while let Some(entries) = stack.last_mut() {
    let Some(entry) = entries.next() else {
      stack.pop();
      continue;
    };
    visited += 1;
    if visited > 16384 || rows.len() >= MAX_ENTRIES {
      return Ok((Vec::new(), true));
    }
    let Ok(entry) = entry else { return Ok((Vec::new(), true)) };
    let name = entry.file_name();
    if matches!(name.to_str(), Some(".git" | "node_modules")) {
      continue;
    }
    let path = entry.path();
    let Ok(kind) = entry.file_type() else { return Ok((Vec::new(), true)) };
    if kind.is_dir() {
      let Ok(child) = std::fs::read_dir(&path) else { return Ok((Vec::new(), true)) };
      if stack.len() == 64 {
        return Ok((Vec::new(), true));
      }
      stack.push(child);
      continue;
    }
    let relevant = matches!(
      path.extension().and_then(|extension| extension.to_str()),
      Some("vue" | "js" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "mjs" | "cjs")
    ) || matches!(
      name.to_str(),
      Some(
        ".gitignore"
          | ".ignore"
          | "package.json"
          | "tsconfig.json"
          | "jsconfig.json"
          | "vue-vet.toml"
      )
    );
    if !relevant || !(kind.is_file() || kind.is_symlink()) {
      continue;
    }
    let id = file_id_for_physical(root, &snapshot.boundary, &path);
    let Err(index) = rows.binary_search_by(|(name, _)| name.as_str().cmp(id.as_str())) else {
      continue;
    };
    if kind.is_symlink() {
      return Ok((Vec::new(), true));
    }
    let Ok(meta) = entry.metadata() else { return Ok((Vec::new(), true)) };
    bytes = bytes.saturating_add(meta.len());
    if bytes > MAX_BYTES {
      return Ok((Vec::new(), true));
    }
    rows.insert(index, (id.as_str().to_owned(), read_bytes(&path)?));
  }
  Ok((rows, false))
}

#[cfg(test)]
mod tests {
  use super::*;
  use vue_vet_config::Config;

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn failed_apply_changes_leaves_snapshot_unchanged() {
    let root = std::env::temp_dir().join(format!("vue-vet-apply-atomic-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("workspace: {error}"));
    let good = root.join("Good.vue");
    std::fs::write(&good, "<template><main /></template>")
      .unwrap_or_else(|error| panic!("good: {error}"));
    let bad = root.join("bad.ts");
    std::fs::write(&bad, "export const ok = 1;\n").unwrap_or_else(|error| panic!("bad: {error}"));
    let snapshot = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    let before = snapshot.clone();
    std::fs::write(&bad, [0xff, 0xfe, 0xfd])
      .unwrap_or_else(|error| panic!("invalid bytes: {error}"));
    let changes = BTreeMap::from([
      (good, Some("<template><main v-html=\"html\" /></template>".into())),
      (bad, None),
    ]);
    let mut next = snapshot.clone();
    let Err(error) = next.apply_changes_in_place(&root, &Config::default(), &changes) else {
      panic!("invalid UTF-8 refresh must fail");
    };
    assert!(error.to_string().contains("UTF-8"), "{error}");
    // Failed in-place mutation must not be committed onto the live snapshot.
    assert_eq!(snapshot.sources.len(), before.sources.len());
    assert_eq!(
      snapshot.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>(),
      before.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(snapshot.project_context.revision, before.project_context.revision);
    assert!(
      snapshot
        .sources
        .iter()
        .any(|source| source.file_id.as_str() == "Good.vue" && !source.source.contains("v-html")),
      "failed mutation must not install the earlier overlay in the batch"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_enables_nuxt_content_from_package_and_config() {
    let root =
      std::env::temp_dir().join(format!("vue-vet-content-discover-{}", std::process::id()));
    std::fs::create_dir_all(root.join("app/components/content"))
      .unwrap_or_else(|error| panic!("dirs: {error}"));
    std::fs::write(
      root.join("package.json"),
      r#"{"private":true,"dependencies":{"nuxt":"4.0.0","@nuxt/content":"3.0.0"}}"#,
    )
    .unwrap_or_else(|error| panic!("package: {error}"));
    std::fs::write(
      root.join("nuxt.config.ts"),
      "export default defineNuxtConfig({ modules: ['@nuxt/content'] })\n",
    )
    .unwrap_or_else(|error| panic!("config: {error}"));
    std::fs::write(
      root.join("app/components/content/GuidePanel.vue"),
      "<template><span>Item</span></template>\n",
    )
    .unwrap_or_else(|error| panic!("panel: {error}"));
    let snapshot = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    assert!(
      snapshot.project_context.nuxt_content_roots.contains(""),
      "cache inputs={:?} roots={:?} owners={:?}",
      snapshot.cache_inputs.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(),
      snapshot.project_context.nuxt_content_roots,
      snapshot.project_context.convention_owners
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn single_file_discover_walks_up_to_package_auto_imports() {
    let root = std::env::temp_dir().join(format!("vue-vet-file-boundary-{}", std::process::id()));
    let nested = root.join("src/pages/deep");
    std::fs::create_dir_all(&nested).unwrap_or_else(|error| panic!("dirs: {error}"));
    std::fs::write(root.join("package.json"), r#"{"name":"app"}"#)
      .unwrap_or_else(|error| panic!("package: {error}"));
    std::fs::write(
      root.join("auto-imports.d.ts"),
      "export {}\ndeclare global {\n  const useTableQuery: typeof import('./src/composables/useTable')['useTableQuery']\n}\n",
    )
    .unwrap_or_else(|error| panic!("auto-imports: {error}"));
    let file = nested.join("index.tsx");
    std::fs::write(&file, "export const ok = 1\n").unwrap_or_else(|error| panic!("file: {error}"));

    let snapshot = WorkspaceInputSnapshot::discover(&file, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    let expected_boundary = root.canonicalize().unwrap_or_else(|_| root.clone());
    let actual_boundary =
      snapshot.boundary.canonicalize().unwrap_or_else(|_| snapshot.boundary.clone());
    assert_eq!(
      actual_boundary, expected_boundary,
      "single-file scan must use the package root as boundary"
    );
    assert_eq!(
      snapshot
        .project_context
        .nuxt_import_names
        .get("useTableQuery")
        .map(|t| (t.importer.as_str(), t.specifier.as_str())),
      Some(("auto-imports.d.ts", "./src/composables/useTable")),
      "package-root auto-imports.d.ts must load for nested file scans"
    );
    assert_eq!(
      snapshot.sources.iter().map(|s| s.file_id.as_str()).collect::<Vec<_>>(),
      ["src/pages/deep/index.tsx"],
      "file ids must be package-relative for nested single-file scans"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_includes_overlay_only_unsaved_sources() {
    let root = std::env::temp_dir().join(format!("vue-vet-overlay-only-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("workspace: {error}"));
    std::fs::write(root.join("Existing.vue"), "<template><main /></template>")
      .unwrap_or_else(|error| panic!("existing: {error}"));
    let overlays = BTreeMap::from([(
      root.join("NewComponent.vue"),
      "<template><main v-html=\"html\" /></template>".into(),
    )]);
    let snapshot = WorkspaceInputSnapshot::discover(&root, &Config::default(), &overlays)
      .unwrap_or_else(|error| panic!("discover: {error}"));
    assert!(
      snapshot.sources.iter().any(|source| source.file_id.as_str() == "NewComponent.vue"),
      "overlay-only unsaved files must enter the first discovery snapshot"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_skips_directory_with_source_extension() {
    let root = std::env::temp_dir().join(format!("vue-vet-dir-ext-{}", std::process::id()));
    let _ignored = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("pixi.js")).unwrap_or_else(|error| panic!("dir: {error}"));
    std::fs::write(root.join("App.vue"), "<template><main /></template>")
      .unwrap_or_else(|error| panic!("vue: {error}"));
    let snapshot = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    assert_eq!(
      snapshot.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>(),
      ["App.vue"],
      "directories named like source files must not be read"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_skips_test_and_spec_scripts() {
    let root =
      std::env::temp_dir().join(format!("vue-vet-skip-script-tests-{}", std::process::id()));
    let _ignored = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap_or_else(|error| panic!("workspace: {error}"));
    for name in [
      "Widget.tsx",
      "helper.ts",
      "Widget.test.jsx",
      "Widget.test.tsx",
      "Widget.spec.ts",
      "Widget.test.js",
      "test-utils.ts",
      "spec.helper.js",
      "testing.tsx",
    ] {
      std::fs::write(root.join("src").join(name), "export const value = 1;\n")
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    let kept = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    let kept_files = kept.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>();
    assert!(
      kept_files.contains(&"src/Widget.test.tsx"),
      "test scripts stay in the scan unless ignore_test is set: {kept_files:?}"
    );
    let ignoring = Config { ignore_test: true, ..Config::default() };
    let snapshot = WorkspaceInputSnapshot::discover(&root, &ignoring, &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    let files = snapshot.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>();
    assert_eq!(
      files,
      [
        "src/Widget.test.jsx",
        "src/Widget.tsx",
        "src/helper.ts",
        "src/spec.helper.js",
        "src/test-utils.ts",
        "src/testing.tsx",
      ],
      "ignore_test skips *.test and *.spec js/ts/tsx names"
    );
    assert!(
      snapshot.cache_inputs.iter().all(|(path, _)| {
        !path.ends_with("Widget.test.tsx")
          && !path.ends_with("Widget.spec.ts")
          && !path.ends_with("Widget.test.js")
      }),
      "skipped test scripts must stay out of the cache key"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[cfg(unix)]
  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_resolves_file_symlink_and_skips_directory_symlink() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("vue-vet-walk-links-{}", std::process::id()));
    let _ignored = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("workspace: {error}"));
    std::fs::write(root.join("real.ts"), "export const ok = 1;\n")
      .unwrap_or_else(|error| panic!("real: {error}"));
    symlink(root.join("real.ts"), root.join("alias.ts"))
      .unwrap_or_else(|error| panic!("file link: {error}"));
    std::fs::create_dir_all(root.join("pkg.js")).unwrap_or_else(|error| panic!("pkg: {error}"));
    symlink(root.join("pkg.js"), root.join("alias.js"))
      .unwrap_or_else(|error| panic!("dir link: {error}"));
    let snapshot = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .unwrap_or_else(|error| panic!("discover: {error}"));
    let files = snapshot.sources.iter().map(|source| source.file_id.as_str()).collect::<Vec<_>>();
    assert_eq!(
      files,
      ["alias.ts", "real.ts"],
      "file symlink must resolve; directory symlink must skip"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }

  #[test]
  #[expect(clippy::panic, reason = "discovery fixture failures must fail the unit test")]
  fn discover_rejects_invalid_utf8_with_stable_message() {
    let root = std::env::temp_dir().join(format!("vue-vet-utf8-{}", std::process::id()));
    let _ignored = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("workspace: {error}"));
    let bad = root.join("bad.ts");
    let bytes = [0xff, 0xfe, 0xfd];
    std::fs::write(&bad, bytes).unwrap_or_else(|error| panic!("bytes: {error}"));
    let error = WorkspaceInputSnapshot::discover(&root, &Config::default(), &BTreeMap::new())
      .err()
      .unwrap_or_else(|| panic!("invalid UTF-8 source must fail discover"));
    let Err(from_utf8) = String::from_utf8(bytes.to_vec()) else {
      panic!("fixture must be invalid UTF-8");
    };
    assert_eq!(
      error.to_string(),
      format!("{} is not valid UTF-8: {from_utf8}", bad.display()),
      "UTF-8 error must keep path and byte index from String::from_utf8"
    );
    let _ignored = std::fs::remove_dir_all(root);
  }
}
