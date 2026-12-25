// ---
// relationships:
//   implements: architecture
// ---
//! Applying a rendered `Plan` to a target directory, including writes, edits, git setup, and hooks.

use crate::{
    git_target::{GitReport, GitTargetError},
    hook::{HookError, HookOutcome, HookResults, HookRunner, decode},
    inject::{
        EditResolution, JsonEditError, PlannedEdit, RegionError, RegionKey, resolve_json_edit,
        resolve_region_edit,
    },
    plan::{Content, Plan, PlanError, Planned, PlannedHook, TargetPath, has_symlink_component},
    staging::CanonicalTarget,
    template::Id,
};
#[cfg(test)]
use std::path::Path;
use std::{fmt, fs, io::Write, path::PathBuf};
/// Flags controlling conflict handling and hook trust during `Plan::apply`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ApplyOptions {
    /// Overwrite conflicting files and drifted managed regions.
    pub force: bool,
    /// Permit hooks in the plan to execute.
    pub trusted: bool,
}
/// One hook that ran to completion during a successful apply: its id when the
/// hook declares one, its exit code, and whether it succeeded (an
/// `allow-failure` hook can succeed the apply with a nonzero code). Captured
/// streams never appear here, so no hook output bytes leave the apply.
#[derive(Debug, Clone)]
pub struct HookReport {
    /// Declared result identifier of the hook, if any.
    pub id: Option<Id>,
    /// Process exit code, or `None` if terminated by a signal.
    pub exit_code: Option<i32>,
    /// Whether the hook exited with success.
    pub success: bool,
}
/// Outcome of calling `Plan::apply` or `Plan::apply_reporting`.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Applied {
    /// Files, edits, git setup, and hooks were applied to the target.
    Written {
        /// Target-relative paths of files and directories written during this apply.
        files: Vec<TargetPath>,
        /// Outcome of writing the applied template record.
        record: crate::applied::RecordOutcome,
        /// Total number of hooks executed.
        hooks_run: usize,
        /// Per-hook execution reports in run order.
        hooks: Vec<HookReport>,
        /// Rendered after-apply message, if any.
        after_apply: Option<String>,
        /// What the apply did for the template's `git` question, when reached.
        git: Option<GitReport>,
    },
    /// The plan contains hooks and was not marked `trusted`; returns the unapplied `Plan`.
    NeedsTrust(Plan),
}
/// One indented target path per line, each after a line break.
fn conflict_lines(paths: &[TargetPath]) -> String {
    paths.iter().map(|path| format!("\n  {path}")).collect()
}
/// One indented `path (region)` per line for the region-drift error.
fn drift_lines(regions: &[(TargetPath, RegionKey)]) -> String {
    regions
        .iter()
        .map(|(path, region)| format!("\n  {path} ({region})"))
        .collect()
}

/// One injected target resolved in memory before the commit loop: its final
/// image when it changed, and the index of its whole-file rule when one supplies
/// the starting image and its executable mode.
struct EditedTarget {
    path: TargetPath,
    /// The bytes to write, or `None` when every edit left the target unchanged.
    image: Option<Vec<u8>>,
    whole_file: Option<usize>,
}
/// Errors that can abort `Plan::apply` or `Plan::apply_reporting`.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// One or more target files conflict (already exist without `force`, or differ outside owned regions/values on takeover).
    #[error("conflicting files:{}", conflict_lines(.0))]
    Conflicts(Vec<TargetPath>),
    /// An I/O error creating directories, reading, or writing target files.
    #[error("{path}: {source}")]
    Io {
        /// Filesystem path associated with the error.
        path: PathBuf,
        /// Underlying operating system error.
        source: std::io::Error,
    },
    /// A target path or hook working directory traverses a symbolic link.
    #[error("target path contains symlink: {0}")]
    Symlink(TargetPath),
    /// A hook terminated by signal or exited nonzero without `allow_failure`.
    #[error("hook {index} failed: {hook:?}, outcome: {outcome:?}")]
    Hook {
        /// Zero-based index of the hook in the plan.
        index: usize,
        /// Planned hook that failed.
        hook: PlannedHook,
        /// Process outcome without captured byte streams in `Debug`.
        outcome: HookOutcome,
    },
    /// Spawning or waiting on a hook process failed.
    #[error("hook {index} failed: {hook:?}: {source}")]
    HookIo {
        /// Zero-based index of the hook in the plan.
        index: usize,
        /// Planned hook that failed to launch.
        hook: PlannedHook,
        /// Underlying hook runner error.
        source: HookError,
    },
    /// A deferred hook or after-apply message failed to render, or its deferred
    /// `cwd` was invalid, in the apply loop.
    #[error("{0}")]
    Deferred(PlanError),
    /// An operator edited an owned region; `--force` would replace it. Writes
    /// nothing. Each entry is a `path (region)` pair.
    #[error("region drift; rerun with --force to overwrite:{}", drift_lines(.0))]
    Drift(Vec<(TargetPath, RegionKey)>),
    /// A region edit could not be resolved against the target.
    #[error("{0}")]
    Region(#[from] RegionError),
    /// A user-section marker or ownership overlap could not be resolved.
    #[error("user sections in {path}: {message}")]
    UserSections {
        /// Target file containing invalid or overlapping user sections.
        path: TargetPath,
        /// Diagnostic describing the user-section failure.
        message: String,
    },
    /// A JSON-family edit could not be resolved against the target.
    #[error("{0}")]
    Json(#[from] JsonEditError),
    /// A captured stream could not be decoded or parsed. Carries no bytes: only
    /// the hook index, its id, and the fault's position.
    #[error("hook {index} `{id}` output: {fault}")]
    HookOutput {
        /// Zero-based index of the hook in the plan.
        index: usize,
        /// Declared result identifier of the hook.
        id: Id,
        /// Byte-free description of the decoding or JSON parse fault.
        fault: OutputFault,
    },
    /// The applied record could not be captured or written.
    #[error("{0}")]
    Record(String),
    /// The `git` question's repository could not be set up.
    #[error("{0}")]
    Git(GitTargetError),
    /// The operation's [stop signal](crate::stop) fired. Files written before
    /// it stay; no later file, hook or applied record is written.
    #[error("the apply was stopped")]
    Stopped,
}
impl From<GitTargetError> for ApplyError {
    fn from(error: GitTargetError) -> Self {
        match error {
            GitTargetError::Stopped => Self::Stopped,
            error => Self::Git(error),
        }
    }
}
impl From<crate::stop::Stopped> for ApplyError {
    fn from(_: crate::stop::Stopped) -> Self {
        Self::Stopped
    }
}
/// A fault in a hook's captured output. Every variant is byte-free: a message
/// carries only a position, never the stream's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputFault {
    /// The captured stream was not valid UTF-8, first invalid at `valid_up_to`.
    NotUtf8 {
        /// Byte index of the first invalid UTF-8 sequence.
        valid_up_to: usize,
    },
    /// `parse: json` on an exit-0 hook whose stdout was empty.
    Empty,
    /// `parse: json` on an exit-0 hook whose stdout was not valid JSON.
    NotJson {
        /// One-based line number of the JSON syntax error.
        line: usize,
        /// One-based column number of the JSON syntax error.
        column: usize,
    },
}
impl fmt::Display for OutputFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8 { valid_up_to } => {
                write!(
                    f,
                    "captured stream is not valid UTF-8 (valid up to byte {valid_up_to})"
                )
            }
            Self::Empty => write!(f, "parse: json but the captured stdout was empty"),
            Self::NotJson { line, column } => {
                write!(
                    f,
                    "parse: json but the captured stdout was not JSON at line {line} column {column}"
                )
            }
        }
    }
}
impl Plan {
    /// Applies this plan to `target` using `options` and `runner`, returning the outcome.
    // `ApplyError::Hook` intentionally carries the planned hook and its outcome
    // for diagnostics; the crate accepts the resulting large `Err`, as elsewhere.
    #[allow(clippy::result_large_err)]
    pub fn apply(
        self,
        target: &CanonicalTarget,
        options: ApplyOptions,
        runner: &dyn HookRunner,
    ) -> Result<Applied, ApplyError> {
        self.apply_reporting(target, options, runner, &mut |_| {})
    }
    /// `apply`, calling `on_written` with each file path as soon as the file
    /// is written, so that a caller can report the files before any hook runs.
    #[allow(clippy::result_large_err)]
    pub fn apply_reporting(
        self,
        target: &CanonicalTarget,
        options: ApplyOptions,
        runner: &dyn HookRunner,
        on_written: &mut dyn FnMut(&TargetPath),
    ) -> Result<Applied, ApplyError> {
        crate::stop::check()?;
        crate::plan::check_directories(&self.directories, target)
            .map_err(|message| ApplyError::Deferred(PlanError::Path(message)))?;
        let mut conflicts = self.conflicts.clone();
        for file in &self.files {
            if target.as_path().join(file.path.as_path()).exists()
                && !conflicts.contains(&file.path)
            {
                conflicts.push(file.path.clone());
            }
        }
        if !options.force && !conflicts.is_empty() {
            return Err(ApplyError::Conflicts(conflicts));
        }
        if !options.trusted && !self.hooks.is_empty() {
            return Ok(Applied::NeedsTrust(self));
        }
        for file in &self.files {
            if has_symlink_component(target.as_path(), &file.path).map_err(|source| {
                ApplyError::Io {
                    path: target.as_path().join(file.path.as_path()),
                    source,
                }
            })? {
                return Err(ApplyError::Symlink(file.path.clone()));
            }
        }
        self.check_edit_paths(target)?;
        // A ready hook's cwd is known now, so it is symlink-checked before any
        // file is written, exactly as before. A deferred hook's cwd is not known
        // until its result-reading fields render, so it is checked in the loop.
        for planned in &self.hooks {
            if let Planned::Ready(hook) = planned
                && let Some(cwd) = &hook.cwd
                && has_symlink_component(target.as_path(), cwd).map_err(|source| {
                    ApplyError::Io {
                        path: target.as_path().join(cwd.as_path()),
                        source,
                    }
                })?
            {
                return Err(ApplyError::Symlink(cwd.clone()));
            }
        }
        if self.record.is_some()
            && let Some(project) = crate::applied::Project::open(target)
                .map_err(|e| ApplyError::Record(e.to_string()))?
        {
            project
                .read_record()
                .map_err(|e| ApplyError::Record(e.to_string()))?;
        }
        let record_paths = crate::applied::capture::group_plan(&self);
        let before = if self.record.is_some() {
            Some(
                crate::applied::capture::observe(target.as_path())
                    .map_err(|e| ApplyError::Record(e.to_string()))?,
            )
        } else {
            None
        };
        // Resolve every injected target fully in memory before the first write, so
        // an unforced region drift, a parse or path error, or a missing target
        // leaves every file on disk unchanged.
        let resolved = self.resolve_edits(target, options.force)?;
        // The `git` question's remote is checked before the first write, so a
        // remote with history, or one the credential resolver refuses, leaves
        // the target unchanged.
        let git = self
            .git
            .as_ref()
            .map(|planned| crate::git_target::preflight(planned, target))
            .transpose()?;
        let mut written = Vec::new();
        let missing_directories: Vec<_> = self
            .directories
            .iter()
            .filter(|directory| !target.as_path().join(directory.as_path()).is_dir())
            .collect();
        // The stop signal is checked before each write, so a stopped apply
        // writes no later file.
        for directory in missing_directories {
            crate::stop::check()?;
            let path = target.as_path().join(directory.as_path());
            fs::create_dir_all(&path).map_err(|source| ApplyError::Io { path, source })?;
            on_written(directory);
            written.push(directory.clone());
        }
        // Whole-file targets that carry no edit write exactly as before. A target
        // with edits is committed once below, from its folded image.
        for file in &self.files {
            if resolved.iter().any(|e| e.path == file.path) {
                continue;
            }
            crate::stop::check()?;
            let path = target.as_path().join(file.path.as_path());
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|source| ApplyError::Io {
                    path: parent.into(),
                    source,
                })?;
            }
            match &file.content {
                Content::Rendered(text) => {
                    fs::write(&path, text).map_err(|source| ApplyError::Io {
                        path: path.clone(),
                        source,
                    })?
                }
                Content::Copied(source) => {
                    fs::copy(source, &path).map_err(|source| ApplyError::Io {
                        path: path.clone(),
                        source,
                    })?;
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&file.source)
                    .map_err(|source| ApplyError::Io {
                        path: file.source.clone(),
                        source,
                    })?
                    .permissions()
                    .mode()
                    & 0o111;
                if mode != 0 {
                    let mut permissions = fs::metadata(&path)
                        .map_err(|source| ApplyError::Io {
                            path: path.clone(),
                            source,
                        })?
                        .permissions();
                    permissions.set_mode(permissions.mode() | mode);
                    fs::set_permissions(&path, permissions).map_err(|source| ApplyError::Io {
                        path: path.clone(),
                        source,
                    })?;
                }
            }
            on_written(&file.path);
            written.push(file.path.clone());
        }
        // Commit each changed injected target once, atomically.
        for edited in &resolved {
            if let Some(bytes) = &edited.image {
                crate::stop::check()?;
                self.commit_edited(target, edited, bytes)?;
                on_written(&edited.path);
                written.push(edited.path.clone());
            }
        }
        // The repository exists before any hook runs, so a hook can use it.
        if git.is_some() {
            crate::stop::check()?;
        }
        let git = git
            .map(|preflight| crate::git_target::set_up(preflight, target))
            .transpose()?;
        // The only site where hook results exist. Each declared producer is
        // seeded not-run so a reader of a skipped producer sees a bound `none`;
        // real results overwrite the seed as producers run.
        let mut results = HookResults::default();
        for spec in &self.result_seed {
            results.seed(spec);
        }
        let mut hooks_run = 0usize;
        let mut hook_reports = Vec::new();
        for (index, planned) in self.hooks.iter().enumerate() {
            crate::stop::check()?;
            // Materialize the hook: a ready one as-is; a deferred one by rendering
            // its result-reading fields, which yields nothing when its `when` is
            // false (it does not run; its result stays the seeded not-run).
            let hook = match planned {
                Planned::Ready(hook) => hook.clone(),
                Planned::AfterHooks(deferred) => {
                    let mut rendered = deferred
                        .render_hooks(&results)
                        .map_err(ApplyError::Deferred)?;
                    let Some(hook) = rendered.pop() else {
                        continue;
                    };
                    // A deferred cwd is only now known.
                    if let Some(cwd) = &hook.cwd
                        && has_symlink_component(target.as_path(), cwd).map_err(|source| {
                            ApplyError::Io {
                                path: target.as_path().join(cwd.as_path()),
                                source,
                            }
                        })?
                    {
                        return Err(ApplyError::Symlink(cwd.clone()));
                    }
                    hook
                }
            };
            let outcome =
                runner
                    .run(&hook, target.as_path())
                    .map_err(|source| ApplyError::HookIo {
                        index,
                        hook: hook.clone(),
                        source,
                    })?;
            hooks_run += 1;
            // Failure is checked before any decode or parse: an untolerated
            // nonzero exit or a signal stops the apply and nothing is decoded, so
            // no captured bytes reach an error. `allow-failure` tolerates a
            // nonzero exit code only; a signal (no code) stays fatal.
            let tolerated = hook.allow_failure && outcome.code.is_some();
            if !outcome.success && !tolerated {
                return Err(ApplyError::Hook {
                    index,
                    hook,
                    outcome,
                });
            }
            hook_reports.push(HookReport {
                id: hook.id.clone(),
                exit_code: outcome.code,
                success: outcome.success,
            });
            if hook.id.is_some() {
                record_result(&mut results, &hook, &outcome, index)?;
            }
        }
        let after_apply = match self.after_apply {
            None => None,
            Some(Planned::Ready(text)) => Some(text),
            Some(Planned::AfterHooks(deferred)) => deferred
                .render_message(&results)
                .map_err(ApplyError::Deferred)?,
        };
        let versions = self.versions;
        let record = if let Some(inputs) = self.record {
            crate::stop::check()?;
            match crate::applied::Project::open(target)
                .map_err(|e| ApplyError::Record(e.to_string()))?
            {
                None => crate::applied::RecordOutcome::NotGit,
                Some(project) => {
                    let root = project.repo().workdir().expect("project has worktree");
                    let application = crate::applied::capture::capture(
                        project.repo(),
                        root,
                        project.target(),
                        &record_paths,
                        None,
                        inputs,
                        versions,
                        before.as_ref(),
                    )
                    .map_err(|e| ApplyError::Record(e.to_string()))?;
                    project
                        .write_application(application)
                        .map_err(|e| ApplyError::Record(e.to_string()))?;
                    crate::applied::RecordOutcome::Written(
                        project
                            .record_relative()
                            .map_err(|e| ApplyError::Record(e.to_string()))?,
                    )
                }
            }
        } else {
            crate::applied::RecordOutcome::Internal
        };
        Ok(Applied::Written {
            record,
            files: written,
            hooks_run,
            hooks: hook_reports,
            after_apply,
            git,
        })
    }

    /// Protect every recorded region against HEAD before retraction or takeover
    /// can erase it. The new plan's effective image is checked independently.
    #[allow(clippy::result_large_err)]
    pub(crate) fn preflight_owned_regions(
        &self,
        target: &CanonicalTarget,
        base: &crate::applied::Application,
        force: bool,
    ) -> Result<(), ApplyError> {
        let mut drift = Vec::new();
        for owned in base.paths() {
            let crate::applied::Origin::Edit { regions, .. } = owned.origin() else {
                continue;
            };
            if regions.is_empty() {
                continue;
            }
            let path = owned.path();
            check_edit_path(target, path)?;
            let Some(bytes) = read_current(target, path)? else {
                continue;
            };
            for key in regions {
                let region = RegionKey::parse(key).map_err(ApplyError::Record)?;
                let marker = base.region_marker(path, key);
                if crate::inject::region_has_drift(&bytes, &region, &marker)? && !force {
                    drift.push((path.clone(), region));
                }
            }
        }
        if drift.is_empty() {
            Ok(())
        } else {
            Err(ApplyError::Drift(drift))
        }
    }

    /// An edit-owned path has no template ancestor for its outside bytes.
    /// Whole-file takeover can proceed only when that operator content agrees.
    #[allow(clippy::result_large_err)]
    pub(crate) fn preflight_takeovers(
        &self,
        target: &CanonicalTarget,
        base: &crate::applied::Application,
        force: bool,
    ) -> Result<(), ApplyError> {
        let takeovers: Vec<_> = base
            .paths()
            .iter()
            .filter_map(|owned| {
                let crate::applied::Origin::Edit { regions, values } = owned.origin() else {
                    return None;
                };
                self.files
                    .iter()
                    .position(|file| &file.path == owned.path())
                    .map(|index| (owned.path(), regions, values, index))
            })
            .collect();
        if takeovers.is_empty() {
            return Ok(());
        }
        let resolved = self.resolve_edits(target, force)?;
        let mut conflicts = Vec::new();
        for (path, regions, values, index) in takeovers {
            check_edit_path(target, path)?;
            let current = read_current(target, path)?;
            let desired = match resolved.iter().find(|edit| &edit.path == path) {
                Some(edit) => edit
                    .image
                    .clone()
                    .expect("a whole-file image always writes"),
                None => self.file_image(index)?,
            };
            let outside = match current {
                Some(current) => {
                    self.outside_owned(&current, path, regions, values, base, false)?
                }
                // There is no document to mask after a committed deletion.
                None => Vec::new(),
            };
            let candidate = self.outside_owned(&desired, path, regions, values, base, true)?;
            if outside != candidate {
                conflicts.push(path.clone());
            }
        }
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(ApplyError::Conflicts(conflicts))
        }
    }

    #[allow(clippy::too_many_arguments, clippy::result_large_err)]
    fn outside_owned(
        &self,
        bytes: &[u8],
        path: &TargetPath,
        regions: &[String],
        values: &[String],
        base: &crate::applied::Application,
        candidate: bool,
    ) -> Result<Vec<u8>, ApplyError> {
        let mut bytes = bytes.to_vec();
        for key in regions {
            let region = RegionKey::parse(key).map_err(ApplyError::Record)?;
            bytes = crate::inject::retract_region(&bytes, &region, &base.region_marker(path, key))?;
        }
        let mut values = values.to_vec();
        if candidate {
            for edit in self.edits.iter().filter(|edit| edit.path() == path) {
                match edit {
                    PlannedEdit::Region(region) => {
                        bytes =
                            crate::inject::retract_region(&bytes, &region.region, &region.marker)?
                    }
                    PlannedEdit::JsonValue(value) => values.push(value.json_path.to_string()),
                }
            }
        }
        let mut values = values
            .into_iter()
            .map(|value| crate::inject::JsonPath::parse(&value).map_err(ApplyError::Record))
            .collect::<Result<Vec<_>, _>>()?;
        // Remove array siblings by numeric index, including multi-digit indexes.
        values.sort_by(|left, right| {
            use crate::inject::JsonPathSegment::{Index, Key};
            for (a, b) in left.segments().iter().zip(right.segments()) {
                let ordering = match (a, b) {
                    (Key(a), Key(b)) => a.cmp(b),
                    (Index(a), Index(b)) => a.cmp(b),
                    (Key(_), Index(_)) => std::cmp::Ordering::Less,
                    (Index(_), Key(_)) => std::cmp::Ordering::Greater,
                };
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }
            }
            left.segments().len().cmp(&right.segments().len())
        });
        values.dedup();
        for json_path in values.into_iter().rev() {
            bytes = crate::inject::retract_json_value(
                &bytes,
                &json_path,
                crate::applied::capture::json_format(path),
            )?;
        }
        Ok(bytes)
    }

    /// Validate the same effective edit images used by apply without writing.
    /// Updates use the invocation's force choice here before their internal
    /// whole-file overwrite can consume managed-region drift.
    #[allow(clippy::result_large_err)]
    pub(crate) fn preflight_edits(
        &self,
        target: &CanonicalTarget,
        force: bool,
    ) -> Result<(), ApplyError> {
        self.check_edit_paths(target)?;
        self.resolve_edits(target, force).map(|_| ())
    }

    #[allow(clippy::result_large_err)]
    fn check_edit_paths(&self, target: &CanonicalTarget) -> Result<(), ApplyError> {
        for edit in &self.edits {
            check_edit_path(target, edit.path())?;
        }
        Ok(())
    }

    /// Resolves every injected target in memory. Each target starts from its
    /// whole-file image when a `files:` rule supplies one, otherwise from the
    /// current bytes read once; its edits fold in source order. Returns one entry
    /// per target, or an error that leaves every file unchanged.
    #[allow(clippy::result_large_err)]
    fn resolve_edits(
        &self,
        target: &CanonicalTarget,
        force: bool,
    ) -> Result<Vec<EditedTarget>, ApplyError> {
        let mut resolved: Vec<EditedTarget> = Vec::new();
        let mut drift: Vec<(TargetPath, RegionKey)> = Vec::new();
        // Fold user-owned bodies before injections, and validate all affected
        // targets before the apply loop writes its first file.
        for (index, file) in self.files.iter().enumerate() {
            let Content::Rendered(text) = &file.content else {
                continue;
            };
            check_edit_path(target, &file.path)?;
            let current = match read_current(target, &file.path) {
                Ok(current) => current,
                // Ordinary whole-file write errors retain their apply-loop
                // behavior; only a declared section requires readable input.
                Err(_) if !text.contains("toha:user ") => continue,
                Err(error) => return Err(error),
            };
            if let Some(image) =
                crate::user_sections::preserve(text, current.as_deref()).map_err(|message| {
                    ApplyError::UserSections {
                        path: file.path.clone(),
                        message,
                    }
                })?
            {
                resolved.push(EditedTarget {
                    path: file.path.clone(),
                    image: Some(image),
                    whole_file: Some(index),
                });
            }
        }
        for (edit_index, edit) in self.edits.iter().enumerate() {
            let path = edit.path();
            if self.edits[..edit_index]
                .iter()
                .any(|other| other.path() == path)
            {
                continue;
            }
            let preserved = resolved
                .iter()
                .position(|e| &e.path == path)
                .map(|index| resolved.remove(index));
            let user_image = preserved.as_ref().and_then(|target| target.image.clone());
            let whole_file = self.files.iter().position(|f| &f.path == path);
            let mut buffer = match preserved {
                Some(target) => target.image,
                None => match whole_file {
                    Some(index) => Some(self.file_image(index)?),
                    None => read_current(target, path)?,
                },
            };
            // An injection-only plan must respect sections declared by an
            // earlier application, even without a whole-file rule in this plan.
            let user_image = user_image.or_else(|| {
                if whole_file.is_some() {
                    return None;
                }
                buffer
                    .as_ref()
                    .filter(|image| {
                        std::str::from_utf8(image).is_ok_and(|text| text.contains("toha:user "))
                    })
                    .cloned()
            });
            // A whole-file rule always writes; a pure injection writes only when
            // an edit changes the target.
            let mut changed = whole_file.is_some();
            for edit in self.edits.iter().filter(|e| e.path() == path) {
                let resolution = match edit {
                    PlannedEdit::Region(region) => resolve_region_edit(buffer.as_deref(), region)?,
                    PlannedEdit::JsonValue(json) => resolve_json_edit(buffer.as_deref(), json)?,
                };
                match resolution {
                    EditResolution::Unchanged => {}
                    EditResolution::Write(bytes) => {
                        buffer = Some(bytes);
                        changed = true;
                    }
                    EditResolution::Drift { forced } => {
                        if force {
                            buffer = Some(forced);
                            changed = true;
                        } else if let PlannedEdit::Region(region) = edit {
                            drift.push((path.clone(), region.region.clone()));
                        }
                    }
                }
            }
            // Injection content can introduce markers even when the starting
            // image had no user sections. Validate the final image before writes.
            if let Some(text) = buffer
                .as_deref()
                .and_then(|image| std::str::from_utf8(image).ok())
            {
                crate::user_sections::validate(text).map_err(|message| {
                    ApplyError::UserSections {
                        path: path.clone(),
                        message,
                    }
                })?;
            }
            if let (Some(before), Some(after)) = (&user_image, &buffer) {
                let after_text =
                    std::str::from_utf8(after).expect("text injection preserves UTF-8");
                if crate::user_sections::preserve(after_text, Some(before))
                    .map_err(|message| ApplyError::UserSections {
                        path: path.clone(),
                        message,
                    })?
                    .is_some_and(|preserved| preserved != *after)
                {
                    return Err(ApplyError::UserSections {
                        path: path.clone(),
                        message:
                            "injection changes a user-owned section; place it outside the section"
                                .into(),
                    });
                }
            }
            resolved.push(EditedTarget {
                path: path.clone(),
                image: changed.then(|| buffer.unwrap_or_default()),
                whole_file,
            });
        }
        if !drift.is_empty() {
            return Err(ApplyError::Drift(drift));
        }
        Ok(resolved)
    }

    /// The starting bytes a whole-file rule supplies for an injected target.
    #[allow(clippy::result_large_err)]
    fn file_image(&self, index: usize) -> Result<Vec<u8>, ApplyError> {
        match &self.files[index].content {
            Content::Rendered(text) => Ok(text.clone().into_bytes()),
            Content::Copied(source) => fs::read(source).map_err(|error| ApplyError::Io {
                path: source.clone(),
                source: error,
            }),
        }
    }

    /// Atomically replaces one injected target with its resolved image, writing a
    /// sibling temporary file and renaming it into place. Preserves the existing
    /// mode, adding the whole-file source's executable bit when one applies.
    #[allow(clippy::result_large_err)]
    fn commit_edited(
        &self,
        target: &CanonicalTarget,
        edited: &EditedTarget,
        bytes: &[u8],
    ) -> Result<(), ApplyError> {
        let path = target.as_path().join(edited.path.as_path());
        let parent = path
            .parent()
            .expect("a joined target path has a parent")
            .to_owned();
        fs::create_dir_all(&parent).map_err(|source| ApplyError::Io {
            path: parent.clone(),
            source,
        })?;
        let io = |source| ApplyError::Io {
            path: path.clone(),
            source,
        };
        let mut temp = tempfile::NamedTempFile::new_in(&parent).map_err(io)?;
        temp.write_all(bytes).map_err(io)?;
        temp.flush().map_err(io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut mode = fs::metadata(&path)
                .map(|meta| meta.permissions().mode() & 0o7777)
                .unwrap_or(0o644);
            if let Some(index) = edited.whole_file {
                let exec = fs::metadata(&self.files[index].source)
                    .map_err(|source| ApplyError::Io {
                        path: self.files[index].source.clone(),
                        source,
                    })?
                    .permissions()
                    .mode()
                    & 0o111;
                mode |= exec;
            }
            let mut permissions = temp.as_file().metadata().map_err(io)?.permissions();
            permissions.set_mode(mode);
            temp.as_file().set_permissions(permissions).map_err(io)?;
        }
        temp.persist(&path).map_err(|error| ApplyError::Io {
            path: path.clone(),
            source: error.error,
        })?;
        Ok(())
    }
}

/// Protect an injected or previously edit-owned path before reading its bytes.
#[allow(clippy::result_large_err)]
fn check_edit_path(target: &CanonicalTarget, path: &TargetPath) -> Result<(), ApplyError> {
    if has_symlink_component(target.as_path(), path).map_err(|source| ApplyError::Io {
        path: target.as_path().join(path.as_path()),
        source,
    })? {
        return Err(ApplyError::Symlink(path.clone()));
    }
    Ok(())
}

/// Reads a target's current bytes, or `None` when it does not yet exist.
#[allow(clippy::result_large_err)]
fn read_current(
    target: &CanonicalTarget,
    path: &TargetPath,
) -> Result<Option<Vec<u8>>, ApplyError> {
    let full = target.as_path().join(path.as_path());
    match fs::read(&full) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ApplyError::Io { path: full, source }),
    }
}

/// Strict-UTF-8 decodes one captured stream, mapping a non-UTF-8 stream to a
/// byte-free [`OutputFault::NotUtf8`] naming the hook and the fault position.
#[allow(clippy::result_large_err)]
fn decode_stream(
    bytes: &Option<Vec<u8>>,
    index: usize,
    id: &Id,
) -> Result<Option<String>, ApplyError> {
    match bytes {
        None => Ok(None),
        Some(bytes) => {
            decode(bytes.clone())
                .map(Some)
                .map_err(|valid_up_to| ApplyError::HookOutput {
                    index,
                    id: id.clone(),
                    fault: OutputFault::NotUtf8 { valid_up_to },
                })
        }
    }
}

/// Records one producer's result into the per-apply table. Runs only after the
/// failure gate, so decode and parse never see an untolerated failure. Strict
/// UTF-8 decode precedes JSON parse; on a tolerated nonzero exit an unparseable
/// stdout is lenient (the value is `none`), while on exit 0 it is fatal.
#[allow(clippy::result_large_err)]
fn record_result(
    results: &mut HookResults,
    hook: &PlannedHook,
    outcome: &HookOutcome,
    index: usize,
) -> Result<(), ApplyError> {
    let id = hook.id.clone().expect("recorded hook has an id");
    let stdout = decode_stream(&outcome.stdout, index, &id)?;
    let stderr = decode_stream(&outcome.stderr, index, &id)?;
    if !hook.parse_json {
        results.record_text(&id, outcome.code, stdout, stderr);
        return Ok(());
    }
    let spec = crate::hook::ResultSpec {
        id: id.clone(),
        json: true,
        status_id: hook.status_id.clone(),
    };
    // `parse: json` requires `capture: [stdout]`, so stdout is always captured.
    let raw = stdout.clone().unwrap_or_default();
    match parse_json(&raw) {
        Ok(value) => results.record_json(&spec, outcome.code, stdout, stderr, Some(value), true),
        Err(fault) => {
            if outcome.success {
                // Exit 0: empty or malformed stdout is fatal, byte-free.
                return Err(ApplyError::HookOutput { index, id, fault });
            }
            // Tolerated nonzero: lenient. `<id>` is none, `parsed` is false, and
            // the raw text remains in `status_id.stdout`.
            results.record_json(&spec, outcome.code, stdout, stderr, None, false);
        }
    }
    Ok(())
}

/// Parses a decoded stdout as one JSON value, mapping the failure to a byte-free
/// fault. An empty stdout is [`OutputFault::Empty`]; any other parse failure is
/// [`OutputFault::NotJson`] with only a position.
fn parse_json(text: &str) -> Result<serde_json::Value, OutputFault> {
    if text.is_empty() {
        return Err(OutputFault::Empty);
    }
    serde_json::from_str(text).map_err(|e| OutputFault::NotJson {
        line: e.line(),
        column: e.column(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hook::RecordingRunner,
        plan::{PlannedFile, PlannedProgram},
    };
    use std::{cell::RefCell, rc::Rc};

    /// A plan that renders `paths` in order from one support file, with
    /// `hooks` hooks.
    fn plan(source: &Path, paths: &[&str], hooks: usize) -> Plan {
        Plan {
            record: None,
            versions: Default::default(),
            files: paths
                .iter()
                .map(|path| PlannedFile {
                    path: TargetPath::parse(path).unwrap(),
                    content: Content::Rendered(format!("{path}\n")),
                    source: source.to_owned(),
                })
                .collect(),
            directories: vec![],
            edits: vec![],
            conflicts: vec![],
            hooks: (0..hooks)
                .map(|index| {
                    Planned::Ready(PlannedHook {
                        program: PlannedProgram::Run(vec!["tool".into(), index.to_string()]),
                        cwd: None,
                        template_root: source.parent().unwrap().to_owned(),
                        id: None,
                        capture: Default::default(),
                        allow_failure: false,
                        parse_json: false,
                        status_id: None,
                    })
                })
                .collect(),
            before_apply: None,
            after_apply: None,
            result_seed: vec![],
            git: None,
        }
    }

    fn support() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("support.txt");
        fs::write(&source, "support\n").unwrap();
        (folder, source)
    }

    /// Records each reported file and each hook run in one event list.
    struct EventRunner(Rc<RefCell<Vec<String>>>);
    impl HookRunner for EventRunner {
        fn run(&self, hook: &PlannedHook, _target: &Path) -> Result<HookOutcome, HookError> {
            self.0.borrow_mut().push(format!("hook {}", hook.argv()[1]));
            Ok(HookOutcome {
                success: true,
                code: Some(0),
                stdout: None,
                stderr: None,
            })
        }
    }

    #[allow(clippy::result_large_err)]
    fn apply(
        plan: Plan,
        target: &Path,
        options: ApplyOptions,
        runner: &dyn HookRunner,
        events: &Rc<RefCell<Vec<String>>>,
    ) -> Result<Applied, ApplyError> {
        let target = crate::staging::canonical_target(target).unwrap();
        plan.apply_reporting(&target, options, runner, &mut |path| {
            events.borrow_mut().push(format!("file {path}"))
        })
    }

    const TRUSTED: ApplyOptions = ApplyOptions {
        force: false,
        trusted: true,
    };

    #[test]
    fn reports_each_file_once_in_plan_order_before_any_hook() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan = plan(&source, &["b.txt", "a/c.txt", "a.txt"], 2);
        let runner = EventRunner(events.clone());
        apply(plan, target.path(), TRUSTED, &runner, &events).unwrap();
        assert_eq!(
            *events.borrow(),
            [
                "file b.txt",
                "file a/c.txt",
                "file a.txt",
                "hook 0",
                "hook 1"
            ]
        );
    }

    #[test]
    fn reports_a_forced_overwrite() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        fs::write(target.path().join("a.txt"), "existing\n").unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let options = ApplyOptions {
            force: true,
            trusted: true,
        };
        let plan = plan(&source, &["a.txt", "b.txt"], 0);
        apply(
            plan,
            target.path(),
            options,
            &RecordingRunner::new(),
            &events,
        )
        .unwrap();
        assert_eq!(*events.borrow(), ["file a.txt", "file b.txt"]);
        assert_eq!(
            fs::read_to_string(target.path().join("a.txt")).unwrap(),
            "a.txt\n"
        );
    }

    #[test]
    fn reports_nothing_on_a_conflict_or_without_trust() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        fs::write(target.path().join("b.txt"), "existing\n").unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan_a = plan(&source, &["a.txt", "b.txt"], 0);
        let error = apply(
            plan_a,
            target.path(),
            TRUSTED,
            &RecordingRunner::new(),
            &events,
        );
        assert!(matches!(error, Err(ApplyError::Conflicts(_))));
        let untrusted = ApplyOptions::default();
        let plan_b = plan(&source, &["c.txt"], 1);
        let applied = apply(
            plan_b,
            target.path(),
            untrusted,
            &RecordingRunner::new(),
            &events,
        );
        assert!(matches!(applied, Ok(Applied::NeedsTrust(_))));
        assert!(events.borrow().is_empty(), "{:?}", events.borrow());
    }

    #[test]
    fn a_failed_write_reports_only_the_files_written() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        fs::create_dir(target.path().join("dir")).unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let options = ApplyOptions {
            force: true,
            trusted: true,
        };
        let plan = plan(&source, &["a.txt", "dir", "z.txt"], 0);
        let error = apply(
            plan,
            target.path(),
            options,
            &RecordingRunner::new(),
            &events,
        );
        assert!(matches!(error, Err(ApplyError::Io { .. })), "{error:?}");
        assert_eq!(*events.borrow(), ["file a.txt"]);
    }

    #[test]
    fn a_failed_hook_keeps_the_reported_files() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan = plan(&source, &["a.txt", "b.txt"], 1);
        let error = apply(
            plan,
            target.path(),
            TRUSTED,
            &RecordingRunner::fail_at(0),
            &events,
        );
        assert!(matches!(error, Err(ApplyError::Hook { .. })));
        assert_eq!(*events.borrow(), ["file a.txt", "file b.txt"]);
    }

    /// Apply `plan` with a stop signal that fires when `event` is recorded.
    #[allow(clippy::result_large_err)]
    fn apply_stopping_at(
        plan: Plan,
        target: &Path,
        event: &'static str,
        events: &Rc<RefCell<Vec<String>>>,
    ) -> Result<Applied, ApplyError> {
        let signal = crate::stop::StopSignal::new();
        let runner = StoppingRunner {
            events: events.clone(),
            signal: signal.clone(),
            at: event,
        };
        let canonical = crate::staging::canonical_target(target).unwrap();
        crate::stop::with_stop_signal(signal.clone(), || {
            plan.apply_reporting(&canonical, TRUSTED, &runner, &mut |path| {
                let recorded = format!("file {path}");
                if recorded == event {
                    signal.stop();
                }
                events.borrow_mut().push(recorded);
            })
        })
    }

    /// Records each hook run, and fires the signal at the hook named `at`.
    struct StoppingRunner {
        events: Rc<RefCell<Vec<String>>>,
        signal: crate::stop::StopSignal,
        at: &'static str,
    }
    impl HookRunner for StoppingRunner {
        fn run(&self, hook: &PlannedHook, target: &Path) -> Result<HookOutcome, HookError> {
            let recorded = format!("hook {}", hook.argv()[1]);
            if recorded == self.at {
                self.signal.stop();
            }
            EventRunner(self.events.clone()).run(hook, target)
        }
    }

    #[test]
    fn a_stop_during_the_file_loop_writes_no_later_file_or_hook() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan = plan(&source, &["a.txt", "b.txt", "c.txt"], 1);
        let error = apply_stopping_at(plan, target.path(), "file a.txt", &events);
        assert!(matches!(error, Err(ApplyError::Stopped)), "{error:?}");
        assert_eq!(*events.borrow(), ["file a.txt"]);
        assert!(target.path().join("a.txt").is_file());
        assert!(!target.path().join("b.txt").exists());
        assert!(!target.path().join("c.txt").exists());
    }

    #[test]
    fn a_stop_during_a_hook_runs_no_later_hook() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan = plan(&source, &["a.txt"], 3);
        let error = apply_stopping_at(plan, target.path(), "hook 0", &events);
        assert!(matches!(error, Err(ApplyError::Stopped)), "{error:?}");
        assert_eq!(*events.borrow(), ["file a.txt", "hook 0"]);
    }

    #[test]
    fn a_stop_while_creating_directories_writes_no_later_directory_or_file() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let mut plan = plan(&source, &["a.txt"], 0);
        plan.directories = vec![
            TargetPath::parse("first").unwrap(),
            TargetPath::parse("second").unwrap(),
        ];
        let error = apply_stopping_at(plan, target.path(), "file first", &events);
        assert!(matches!(error, Err(ApplyError::Stopped)), "{error:?}");
        assert_eq!(*events.borrow(), ["file first"]);
        assert!(target.path().join("first").is_dir());
        assert!(!target.path().join("second").exists());
        assert!(!target.path().join("a.txt").exists());
    }

    #[test]
    // `ApplyError` is large, as elsewhere in the crate.
    #[allow(clippy::result_large_err)]
    fn a_stopped_signal_writes_nothing() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let mut plan = plan(&source, &["a.txt"], 0);
        plan.directories = vec![TargetPath::parse("empty").unwrap()];
        let signal = crate::stop::StopSignal::new();
        signal.stop();
        let canonical = crate::staging::canonical_target(target.path()).unwrap();
        let error = crate::stop::with_stop_signal(signal, || {
            plan.apply_reporting(&canonical, TRUSTED, &RecordingRunner::new(), &mut |_| {
                panic!("nothing is written")
            })
        });
        assert!(matches!(error, Err(ApplyError::Stopped)), "{error:?}");
        assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_signal_that_never_fires_applies_everything() {
        let (_folder, source) = support();
        let target = tempfile::tempdir().unwrap();
        let events = Rc::new(RefCell::new(vec![]));
        let plan = plan(&source, &["a.txt", "b.txt"], 1);
        apply_stopping_at(plan, target.path(), "never", &events).unwrap();
        assert_eq!(*events.borrow(), ["file a.txt", "file b.txt", "hook 0"]);
    }
}
