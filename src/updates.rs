// ---
// relationships:
//   implements: project-updates
// ---
//! Prepared template upgrades with explicit host inputs and an injected hook runner.
use crate::applied::{
    Application, Base, Cleanliness, MergeError, MergeOptions, Merged, Project, RecordInputs,
    UpdateReport,
};
use crate::{
    Id, RawAnswer, RawAnswers, Template, VersionChange,
    context::{EnvironmentDecision, InvocationContext, PreviousApplication},
    interview::Seed,
    resolve::{Paths as Dirs, ResolvedTemplate},
    staging::StagedRecord,
};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::path::Path;
/// Choices for one update apply or preview. Never stored in a staged record.
#[derive(Debug, Default, Clone, Copy)]
pub struct UpdateOptions {
    /// Explicitly replace a drifted managed region in this invocation.
    pub force: bool,
    /// Preview the merge without writing files or updating the applied record.
    pub dry_run: bool,
}
/// The base an update merges from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum UpdateBase {
    /// The application matching this source and target.
    Update,
    /// An empty base: the whole render is merged, three-way against nothing.
    Baseline,
}
/// Errors returned while preparing, resuming, or validating an update.
#[non_exhaustive]
#[derive(Debug)]
pub enum UpdateError {
    /// Environment admission or context assembly failed.
    Admission(Box<crate::operations::OperationError>),
    /// An update error paired with configuration warnings collected before failure.
    WithWarnings {
        /// Configuration warnings collected before the failure.
        warnings: Vec<String>,
        /// Underlying update error.
        source: Box<UpdateError>,
    },
    /// Generic update preparation or replay error.
    Error(String),
    /// Template resolution failed.
    Resolve(crate::resolve::ResolveError),
    /// One or more template requirements were not satisfied.
    Requirements(crate::MissingRequirements),
    /// Opening or inspecting the target git project failed.
    Project(crate::applied::ProjectError),
    /// Target directory is not inside a git repository.
    NotGit,
    /// Target repository has uncommitted changes.
    DirtyTarget,
    /// Recorded application entry changed after staging.
    StaleApplication,
    /// The installed entry a staged baseline pinned, or its absence, no longer
    /// matches the record.
    StaleBaseline,
    /// Staged application JSON payload could not be parsed.
    InvalidApplication,
    /// Restoring or rendering the historical merge base failed.
    Base {
        /// Template source identifier.
        template: String,
        /// Recorded template revision.
        revision: crate::applied::Revision,
        /// Failure details.
        reason: String,
    },
    /// The entry's recorded template version differs from the declaration at
    /// its recorded revision, so its merge base cannot be trusted.
    VersionMismatch {
        /// Relative path to the applied record file.
        record: String,
        /// Recorded revision of the installed entry.
        revision: crate::applied::Revision,
        /// The entry's `template_version`, if any.
        recorded: Option<String>,
        /// The `version` declared at the recorded revision, if any.
        declared: Option<String>,
    },
    /// The operation's [stop signal](crate::stop) fired while the update was
    /// prepared: while its template or merge base was fetched or loaded, which
    /// can fetch document schemas, or its merge base rendered.
    Stopped,
}
/// `error` from loading a template, or [`UpdateError::Stopped`] when the
/// operation's stop signal ended the load.
fn load_failure(
    error: crate::LoadError,
    otherwise: impl FnOnce(crate::LoadError) -> UpdateError,
) -> UpdateError {
    if error.stopped {
        UpdateError::Stopped
    } else {
        otherwise(error)
    }
}
impl From<crate::resolve::ResolveError> for UpdateError {
    fn from(error: crate::resolve::ResolveError) -> Self {
        match error {
            crate::resolve::ResolveError::Stopped => Self::Stopped,
            error => Self::Resolve(error),
        }
    }
}
impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WithWarnings { source, .. } => source.fmt(f),
            Self::Admission(e) => e.fmt(f),
            Self::Error(e) => e.fmt(f),
            Self::Resolve(e) => write!(f, "{e}"),
            Self::Requirements(e) => e.fmt(f),
            Self::Project(e) => e.fmt(f),
            Self::NotGit => {
                f.write_str("the target is not inside a git repository; an update needs git")
            }
            Self::DirtyTarget => f.write_str(
                "the target has uncommitted changes; commit or discard them before an update",
            ),
            Self::StaleApplication => f.write_str("the applied record entry changed"),
            Self::StaleBaseline => {
                f.write_str("the applied record entry changed since the baseline was staged")
            }
            Self::InvalidApplication => f.write_str("invalid staged application"),
            Self::Base {
                template,
                revision,
                reason,
            } => write!(
                f,
                "cannot render merge base for {template} at {revision}: {reason}"
            ),
            Self::VersionMismatch {
                record,
                revision,
                recorded,
                declared,
            } => {
                let show = |version: &Option<String>| {
                    version
                        .as_ref()
                        .map_or_else(|| "no version".to_owned(), |v| format!("version {v}"))
                };
                write!(
                    f,
                    "{record}: the entry records {} but its template at {revision} declares {}; reconcile the entry's template_version with its recorded revision",
                    show(recorded),
                    show(declared)
                )
            }
            Self::Stopped => f.write_str("the update was stopped"),
        }
    }
}
impl std::error::Error for UpdateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::WithWarnings { source, .. } => Some(source.as_ref()),
            Self::Admission(e) => Some(e.as_ref()),
            Self::Resolve(e) => Some(e),
            Self::Requirements(e) => Some(e),
            Self::Project(e) => Some(e),
            _ => None,
        }
    }
}
/// Host configuration, clock, privilege, and environment inputs for an update.
#[derive(Debug)]
pub struct Environment<'a, S: crate::context::FixedEnvironmentSource> {
    /// Loaded Toha configuration.
    pub config: &'a crate::config::Config,
    /// Template registry used to resolve template names.
    pub registry: &'a crate::registry::Registry,
    /// Working directory used when resolving relative template paths.
    pub cwd: &'a Path,
    /// Invocation timestamp used when rendering fresh templates.
    pub now: jiff::ZonedDateTime,
    /// Captured host platform facts.
    pub host: crate::context::HostFacts,
    /// Whether the caller runs with administrative privileges.
    pub is_admin: bool,
    /// Source used to capture fixed environment values when admitted.
    pub source: &'a mut S,
}
/// The shared pieces after resolving the base and template: project, merge base,
/// selected revision, render context, recorded submissions and trust grant.
/// It retains a thread-local Git handle; construct and consume it in one worker.
pub struct Prepared {
    /// Open git project containing the target.
    pub project: Project,
    /// Restored merge base for the three-way merge.
    pub merge_base: Base,
    /// Base application being updated, or `None` for a baseline run.
    pub base_application: Option<Application>,
    /// The entry this run replaces: the update's base application, or the entry
    /// a baseline adopts over. `None` for a first adoption.
    installed: Option<Application>,
    /// Resolved incoming template location and identity.
    pub resolved: ResolvedTemplate,
    /// Loaded incoming template.
    pub template: Template,
    /// Timestamp used for rendering the update.
    pub now: jiff::ZonedDateTime,
    /// Invocation context projected into template evaluation.
    pub context: InvocationContext,
    /// Flattened defaults resolved from presets and template configuration.
    pub configured_defaults: RawAnswers,
    /// Recorded answer submissions from the base application.
    pub recorded: Vec<IndexMap<Id, RawAnswer>>,
    /// Whether hooks and environment access are trusted for this run.
    pub trusted: bool,
    /// Configuration warnings produced while resolving defaults.
    pub warnings: Vec<String>,
}

/// Open the project, resolve the base application and template, enforce the update
/// preconditions and identity (17), and build the render context and trust
/// grant. Shared by the one-shot update route and the staged update flow.
/// How `prepare` grants the environment and computes trust: an `apply` merges
/// now; a `stage` captures the grant for later batches.
#[non_exhaustive]
#[derive(Debug)]
pub enum PrepareMode {
    /// One-shot update that evaluates effective trust immediately.
    Apply,
    /// Staged update that carries or requires an explicit stage trust grant.
    Stage,
}

/// Open the project, resolve the base and template, and build a prepared update.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    base: &UpdateBase,
    template: &str,
    target: &crate::staging::CanonicalTarget,
    dirs: &Dirs,
    trust: bool,
    mode: PrepareMode,
    interactive: bool,
    environment: &mut Environment<impl crate::context::FixedEnvironmentSource>,
) -> Result<Prepared, UpdateError> {
    Preparation::new(
        base,
        template,
        target,
        dirs,
        environment.config,
        environment.registry,
        environment.cwd,
    )?
    .finish(trust, mode, interactive, environment)
}

/// Resolved update inputs with the merge base, requirements and configured defaults admitted.
/// Construct this before acquiring fallible clock or environment inputs. Like [`Prepared`],
/// it retains a request-local Git handle and must stay inside its blocking worker.
pub struct Preparation {
    project: Project,
    merge_base: Base,
    base_application: Option<Application>,
    installed: Option<Application>,
    resolved: ResolvedTemplate,
    template: Template,
    target: crate::staging::CanonicalTarget,
    prior_part_question: bool,
    configured_defaults: RawAnswers,
    warnings: Vec<String>,
}
impl Preparation {
    /// Resolve the project, merge base, template, and configured defaults before capturing environment values.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        base: &UpdateBase,
        template: &str,
        target: &crate::staging::CanonicalTarget,
        dirs: &Dirs,
        config: &crate::config::Config,
        registry: &crate::registry::Registry,
        cwd: &Path,
    ) -> Result<Self, UpdateError> {
        let project = open_project(target)?;
        let resolved = crate::resolve::resolve_template(template, config, registry, dirs, cwd)
            .map_err(UpdateError::from)?;
        // Both modes select the installed entry by source and target. An update
        // merges from it; a baseline keeps an empty base and only reads it for
        // consent and `toha_previous`.
        let source = crate::applied::source_identity(&resolved.formal_name);
        let (base_application, installed) = match base {
            UpdateBase::Update => {
                let application = project.application(&source).map_err(UpdateError::Project)?;
                (Some(application.clone()), Some(application))
            }
            UpdateBase::Baseline => (
                None,
                project.installed(&source).map_err(UpdateError::Project)?,
            ),
        };
        let (merge_base, base_application, prior_part_question) = restore_merge_base(
            &project,
            base_application,
            target,
            config,
            registry,
            dirs,
            cwd,
        )?;
        // The scripted route (`--answers`) reports a missing requirement as its
        // `requirement` error document; the other routes report it as text.
        let template = Template::load(&resolved.folder)
            .map_err(|e| load_failure(e, |e| UpdateError::Error(e.to_string())))?;
        if let Err(error) = crate::requirement::check(&template) {
            return Err(UpdateError::Requirements(error));
        }

        let resolution = crate::interview::configured_defaults(
            &resolved.formal_name,
            &template,
            &config.presets,
            &config.template_defaults,
        )
        .map_err(|e| UpdateError::Error(e.to_string()))?;
        let (configured_defaults, warnings) = resolution.into_flat_defaults();
        Ok(Self {
            project,
            merge_base,
            base_application,
            installed,
            resolved,
            template,
            target: target.clone(),
            prior_part_question,
            configured_defaults,
            warnings,
        })
    }

    /// The installed entry's recorded version and the incoming declaration.
    /// Inspect it before [`Self::finish`] to apply a downgrade policy; the
    /// library itself never asks.
    pub fn version_change(&self) -> VersionChange {
        version_change(self.installed.as_ref(), &self.template)
    }

    /// Capture environment inputs, enforce trust, and finish preparing the update.
    pub fn finish(
        self,
        trust: bool,
        mode: PrepareMode,
        interactive: bool,
        environment: &mut Environment<impl crate::context::FixedEnvironmentSource>,
    ) -> Result<Prepared, UpdateError> {
        let Self {
            project,
            merge_base,
            base_application,
            installed,
            resolved,
            template,
            target,
            prior_part_question,
            configured_defaults,
            warnings,
        } = self;
        let runtime_now = environment.now.clone();
        let now = match &base_application {
            Some(application) => application.generated().get().clone(),
            None => runtime_now,
        };

        // The environment decision and trust grant. An apply grants env values when
        // the template is already trusted (an approval or `--trust`). A stage
        // captures the fixed five when `--trust` is given, discovers the references
        // upfront, and refuses before any batch when one needs trust it lacks, so the
        // grant carries through every later batch and the apply.
        let (decision, trusted) = match mode {
            PrepareMode::Apply => {
                let trusted = crate::operations::effective_trust(trust, &resolved, &template);
                (EnvironmentDecision::grant_if_needed(trusted), trusted)
            }
            PrepareMode::Stage => {
                let decision = if trust {
                    EnvironmentDecision::CarryStageGrant
                } else {
                    EnvironmentDecision::RequireStageGrant
                };
                (decision, trust)
            }
        };
        let context = match crate::operations::invocation_context(
            &target,
            &resolved,
            &template,
            decision,
            environment.host.clone(),
            crate::context::ExecutionFacts::new(environment.is_admin, interactive),
            environment.source,
        ) {
            Ok(value) => value.with_previous(previous_of(installed.as_ref())),
            Err(error) => {
                return Err(UpdateError::WithWarnings {
                    warnings,
                    source: Box::new(UpdateError::Admission(Box::new(error))),
                });
            }
        };

        let recorded = match &base_application {
            Some(application) => candidate_submissions(application, &template, prior_part_question)
                .map_err(UpdateError::Error)?,
            None => Vec::new(),
        };

        Ok(Prepared {
            project,
            merge_base,
            base_application,
            installed,
            resolved,
            template,
            now,
            context,
            configured_defaults,
            recorded,
            trusted,
            warnings,
        })
    }
}

/// The comparison between an installed entry's recorded version and the
/// template's declaration; unknown without an installed entry.
fn version_change(installed: Option<&Application>, template: &Template) -> VersionChange {
    VersionChange::new(
        installed.and_then(|entry| entry.template_version().cloned()),
        template.version().cloned(),
    )
}

/// The `toha_previous` projection of the entry a run replaces; empty for a
/// fresh apply or a first adoption.
fn previous_of(installed: Option<&Application>) -> PreviousApplication {
    installed.map(PreviousApplication::of).unwrap_or_default()
}
impl std::fmt::Debug for Preparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preparation")
            .field("resolved", &self.resolved)
            .field("target", &self.target)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

/// Restore the pieces a staged-update resume needs from its record: reopen the
/// project, re-resolve the template and base application, restore the identity-
/// bearing context (not rebuilt), and recompute the trust grant for the apply.
/// The target's cleanliness is re-checked so a merge never runs on a dirty tree.
pub fn resume_prepared(
    saved: &StagedRecord,
    base: &UpdateBase,
    target: &crate::staging::CanonicalTarget,
    dirs: &Dirs,
    trust: bool,
    environment: &mut Environment<impl crate::context::FixedEnvironmentSource>,
) -> Result<Prepared, UpdateError> {
    let admission = admit_resume(saved, base, target)?;
    resume_admitted(admission, saved, target, dirs, trust, environment)
}

/// Repository and pinned application admitted before other host inputs are acquired.
pub struct ResumeAdmission {
    project: Project,
    base_application: Option<Application>,
    installed: Option<Application>,
}
/// Open the target project and verify that the pinned application or baseline still matches.
pub fn admit_resume(
    saved: &StagedRecord,
    base: &UpdateBase,
    target: &crate::staging::CanonicalTarget,
) -> Result<ResumeAdmission, UpdateError> {
    let project = open_project(target)?;

    let source = crate::applied::source_identity(&saved.template);
    let (base_application, installed) = match base {
        UpdateBase::Update => {
            let application = project
                .application(&source)
                .map_err(|e| UpdateError::Error(e.to_string()))?;
            let pinned: Value = serde_json::from_str(saved.base.as_deref().unwrap_or(""))
                .map_err(|_| UpdateError::InvalidApplication)?;
            if application.to_value() != pinned {
                return Err(UpdateError::StaleApplication);
            }
            (Some(application.clone()), Some(application))
        }
        // A baseline checks its pinned selection before projecting previous
        // values. A stage written before the pin existed admits only a target
        // that still has no entry.
        UpdateBase::Baseline => {
            let installed = project
                .installed(&source)
                .map_err(|e| UpdateError::Error(e.to_string()))?;
            let live = installed.as_ref().map(Application::to_value);
            let pinned = saved.baseline_entry.as_ref().map(|pin| pin.entry.clone());
            if pinned.unwrap_or(None) != live {
                return Err(UpdateError::StaleBaseline);
            }
            (None, installed)
        }
    };
    Ok(ResumeAdmission {
        project,
        base_application,
        installed,
    })
}

/// Reconstruct a `Prepared` update from a previously admitted staged record.
pub fn resume_admitted(
    admission: ResumeAdmission,
    saved: &StagedRecord,
    target: &crate::staging::CanonicalTarget,
    dirs: &Dirs,
    trust: bool,
    environment: &mut Environment<impl crate::context::FixedEnvironmentSource>,
) -> Result<Prepared, UpdateError> {
    let ResumeAdmission {
        project,
        base_application,
        installed,
    } = admission;
    let cwd = environment.cwd;
    let config = environment.config;
    let registry = environment.registry;
    let (merge_base, base_application, prior_part_question) = restore_merge_base(
        &project,
        base_application,
        target,
        config,
        registry,
        dirs,
        cwd,
    )?;

    let resolved = crate::resolve::resume_template(
        &saved.template,
        &saved.commit,
        saved.named,
        config,
        registry,
        dirs,
        cwd,
    )?;
    let mut template = Template::load(&resolved.folder)
        .map_err(|e| load_failure(e, |e| UpdateError::Error(e.to_string())))?;

    crate::requirement::check(&template).map_err(UpdateError::Requirements)?;
    template.part_selection = saved.part_selection.clone();
    let resolution = crate::interview::configured_defaults(
        &resolved.formal_name,
        &template,
        &config.presets,
        &config.template_defaults,
    )
    .map_err(|e| UpdateError::Error(e.to_string()))?;
    let (configured_defaults, warnings) = resolution.into_flat_defaults();
    let now = match saved.now.parse::<jiff::ZonedDateTime>() {
        Ok(value) => value,
        Err(error) => return Err(UpdateError::Error(error.to_string())),
    };
    let context = match saved.invocation_context(target) {
        Ok(value) => value.with_previous(previous_of(installed.as_ref())),
        Err(error) => return Err(UpdateError::Error(error.to_string())),
    };
    let trusted = crate::operations::effective_trust(trust, &resolved, &template);
    let recorded = match &base_application {
        Some(application) => candidate_submissions(application, &template, prior_part_question)
            .map_err(UpdateError::Error)?,
        None => Vec::new(),
    };
    Ok(Prepared {
        project,
        merge_base,
        base_application,
        installed,
        resolved,
        template,
        now,
        context,
        configured_defaults,
        recorded,
        trusted,
        warnings,
    })
}

/// A staged record's stored submissions as the interview's raw answers.
pub fn to_raw_staged(
    stored: &[IndexMap<String, Value>],
) -> Result<Vec<IndexMap<Id, RawAnswer>>, String> {
    stored
        .iter()
        .map(|submission| {
            submission
                .iter()
                .map(|(key, value)| {
                    Id::parse(key)
                        .map(|id| (id, RawAnswer(value.clone())))
                        .map_err(|message| format!("staged answer id {key:?}: {message}"))
                })
                .collect::<Result<IndexMap<_, _>, _>>()
        })
        .collect()
}

/// Whether an update route's merge is a dry run: the invocation's `--dry-run`
/// composes with a completed interview's own `flow: dry-run` disposition by
/// union, either suppresses the write, matching the scripted and agent-apply
/// routes (`main.rs`'s `scripted_completed` and fresh-apply resume).
pub fn effective_dry_run(dry_run: bool, completed: &crate::Completed) -> bool {
    dry_run || matches!(completed.step(), crate::Step::Plan { apply: false })
}

fn candidate_submissions(
    application: &Application,
    template: &Template,
    prior_part_question: bool,
) -> Result<Vec<IndexMap<Id, RawAnswer>>, String> {
    let documents = template.document_question_ids();
    Ok(recorded_submissions(application, template)?
        .into_iter()
        .map(|mut submission| {
            submission.retain(|id, _| {
                !documents.contains(id)
                    && (prior_part_question || template.part_question().is_none_or(|q| &q.id != id))
            });
            submission
        })
        .filter(|submission| !submission.is_empty())
        .collect())
}

/// The base application's recorded submissions, as the interview's raw answers.
fn recorded_submissions(
    application: &Application,
    template: &Template,
) -> Result<Vec<IndexMap<Id, RawAnswer>>, String> {
    let mut submissions: Vec<IndexMap<Id, RawAnswer>> = application
        .submissions()
        .iter()
        .map(|submission| {
            submission
                .iter()
                .map(|(key, value)| {
                    Id::parse(key)
                        .map(|id| (id, RawAnswer(value.clone())))
                        .map_err(|message| format!("recorded answer id {key:?}: {message}"))
                })
                .collect::<Result<IndexMap<_, _>, _>>()
        })
        .collect::<Result<_, _>>()?;
    if let Some(q) = template.part_question() {
        submissions.push(IndexMap::from([(
            q.id.clone(),
            RawAnswer(json!(application.parts)),
        )]));
    }
    Ok(submissions)
}

#[allow(clippy::too_many_arguments)]
fn restore_merge_base(
    project: &Project,
    application: Option<Application>,
    target: &crate::staging::CanonicalTarget,
    config: &crate::config::Config,
    registry: &crate::registry::Registry,
    dirs: &Dirs,
    cwd: &Path,
) -> Result<(Base, Option<Application>, bool), UpdateError> {
    let Some(mut application) = application else {
        return Ok((Base::Empty, None, false));
    };
    let failure_source = application.source().to_owned();
    let failure_revision = application.revision().clone();
    let failure = |reason: String| UpdateError::Base {
        template: failure_source.clone(),
        revision: failure_revision.clone(),
        reason,
    };
    if matches!(
        application.revision(),
        crate::applied::Revision::Unversioned
    ) {
        return Err(failure("the template has no reproducible revision".into()));
    }
    let resolved = crate::resolve::resume_application_template(
        application.template(),
        application.revision(),
        config,
        registry,
        dirs,
        cwd,
    )
    .map_err(|e| match e {
        crate::resolve::ResolveError::Stopped => UpdateError::Stopped,
        e => failure(e.to_string()),
    })?;
    let template = Template::load(&resolved.folder)
        .map_err(|e| load_failure(e, |e| failure(e.to_string())))?;
    // The historical toha_template_version comes from the declaration at the
    // recorded revision; a record that disagrees with it is refused before any
    // version comparison or render.
    if template.version() != application.template_version() {
        return Err(UpdateError::VersionMismatch {
            record: project
                .record_relative()
                .map_err(|e| failure(e.to_string()))?,
            revision: application.revision().clone(),
            recorded: application.template_version().map(ToString::to_string),
            declared: template.version().map(ToString::to_string),
        });
    }
    let context = InvocationContext::new(
        target.clone(),
        crate::context::SelectedTemplate::new(
            template.name.clone(),
            application.template().into(),
            vec![],
            resolved.source.clone(),
        ),
        crate::context::HostFacts::new(String::new(), String::new(), None, None, vec![]),
        crate::context::ExecutionFacts::new(false, false),
        crate::context::EnvironmentSnapshot::Unavailable,
    )
    .map_err(|e| failure(e.to_string()))?
    .with_recorded(application.context.clone());
    // An entry that read a version built-in restores the previous members it
    // saved; any other entry renders with its original namespace. A member a
    // compiled surface can read must have been saved.
    let context = match &application.render_inputs {
        Some(inputs) if inputs.projection => {
            let reads = template.builtin_reads();
            let previous = inputs.previous.as_ref();
            let version = match previous.and_then(|previous| previous.version.clone()) {
                Some(version) => version,
                None if reads.previous_version => {
                    return Err(failure(
                        "a referenced previous version is missing from the record".into(),
                    ));
                }
                None => None,
            };
            let exists = match previous.and_then(|previous| previous.exists) {
                Some(exists) => exists,
                None if reads.previous_exists => {
                    return Err(failure(
                        "a referenced previous presence is missing from the record".into(),
                    ));
                }
                None => false,
            };
            let answers = match previous.and_then(|previous| previous.answers.clone()) {
                Some(answers) => answers,
                None if reads.previous_answers => {
                    return Err(failure(
                        "referenced previous answers are missing from the record".into(),
                    ));
                }
                None => Default::default(),
            };
            context.with_previous(PreviousApplication::new(exists, version, answers))
        }
        _ => context.with_original_namespace(),
    };
    if template
        .record_context(Some(&context))
        .keys()
        .any(|key| !application.context.contains_key(key))
    {
        return Err(failure(
            "a referenced render context value is missing from the record".into(),
        ));
    }
    let seed = Seed {
        now: application.generated().get().clone(),
        defaults: IndexMap::new(),
        context,
    };
    // Saved skipped answers settle their questions only at the skip branch.
    let skipped = application
        .render_inputs
        .as_ref()
        .and_then(|inputs| inputs.skipped.as_ref())
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            Id::parse(key)
                .map(|id| (id, value.clone()))
                .map_err(|message| failure(format!("saved skipped answer id {key:?}: {message}")))
        })
        .collect::<Result<IndexMap<_, _>, _>>()?;
    let mut interview = crate::Interview::start_historical(&template, seed, skipped)
        .map_err(|e| failure(e.to_string()))?;
    let mut remaining = recorded_submissions(&application, &template)
        .map_err(failure)?
        .into_iter()
        .flatten()
        .collect::<IndexMap<_, _>>();
    let completed = loop {
        match interview {
            crate::Interview::Complete(completed) => break completed,
            crate::Interview::Ended(_) => {
                return Err(failure("the recorded interview ended".into()));
            }
            crate::Interview::Asking(pending) => {
                let values = pending
                    .batch()
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        crate::interview::Item::Prompt(p) => {
                            remaining.shift_remove(&p.id).map(|v| (p.id.clone(), v))
                        }
                        _ => None,
                    })
                    .collect::<IndexMap<_, _>>();
                if values.is_empty() {
                    return Err(failure("a recorded question is unanswered".into()));
                }
                interview = pending
                    .answer(values)
                    .map_err(|_| failure("a recorded answer was rejected".into()))?;
            }
        }
    };
    let plan =
        crate::Plan::build(&template, &completed, target).map_err(|e| failure(e.to_string()))?;
    // The base renders in a throwaway checkout, so once the signal fired any
    // failure there is the stop.
    project.restore_base(&mut application, plan).map_err(|e| {
        if crate::stop::requested() {
            UpdateError::Stopped
        } else {
            failure(e.to_string())
        }
    })?;
    Ok((
        Base::Application(application.clone()),
        Some(application),
        template.part_question().is_some(),
    ))
}

impl Prepared {
    /// The replaced entry's recorded version and the incoming declaration.
    pub fn version_change(&self) -> VersionChange {
        version_change(self.installed.as_ref(), &self.template)
    }

    /// Preview or apply using the caller's runner. Flow dry-run always wins over a write request.
    pub fn finish(
        self,
        target: &crate::staging::CanonicalTarget,
        completed: &crate::Completed,
        dry_run: bool,
        runner: &dyn crate::hook::HookRunner,
    ) -> Result<(Merged, UpdateReport), MergeError> {
        self.finish_with_options(
            target,
            completed,
            UpdateOptions {
                dry_run,
                ..Default::default()
            },
            runner,
        )
    }

    /// Preview or apply with an explicit, invocation-local region force choice.
    pub fn finish_with_options(
        self,
        target: &crate::staging::CanonicalTarget,
        completed: &crate::Completed,
        options: UpdateOptions,
        runner: &dyn crate::hook::HookRunner,
    ) -> Result<(Merged, UpdateReport), MergeError> {
        if self.context.target() != target {
            return Err(MergeError::WrongTarget);
        }
        let revision =
            crate::resolve::applied_revision(&self.resolved.formal_name, &self.resolved.commit)
                .map_err(|e| MergeError::Io(e.to_string()))?;
        crate::applied::merge_apply_reported_with_force(
            &self.project,
            self.merge_base,
            &self.template,
            completed,
            RecordInputs {
                template: self.resolved.formal_name,
                revision,
            },
            MergeOptions {
                trusted: self.trusted,
                dry_run: effective_dry_run(options.dry_run, completed),
            },
            options.force,
            runner,
        )
    }
}

/// The baseline marker is distinct from a serialized application object.
pub const BASELINE_MARKER: &str = "@baseline";

/// Whether a staged record is an update (it carries a base).
pub fn is_staged_update(saved: &StagedRecord) -> bool {
    saved.base.is_some()
}

/// The stored base value for a staged record: the copied application, or the baseline
/// marker.
pub fn stored_base(base: &UpdateBase, base_application: Option<&Application>) -> String {
    match base {
        UpdateBase::Update => serde_json::to_string(
            &base_application
                .expect("--update resolves an application")
                .to_value(),
        )
        .expect("application serializes"),
        UpdateBase::Baseline => BASELINE_MARKER.to_owned(),
    }
}
/// Parse the staged base field into an `UpdateBase` variant.
pub fn base_of(saved: &StagedRecord) -> Result<UpdateBase, String> {
    let value = saved.base.as_deref().ok_or("record is not an update")?;
    if value == BASELINE_MARKER {
        Ok(UpdateBase::Baseline)
    } else {
        serde_json::from_str::<Value>(value)
            .map_err(|_| "invalid staged application".to_owned())?;
        Ok(UpdateBase::Update)
    }
}

/// The interview's raw submissions, in batch order.
pub type Submissions = Vec<IndexMap<Id, RawAnswer>>;

/// The interview's raw submissions as the string-keyed maps a record stores.
pub fn to_stored(submissions: Vec<IndexMap<Id, RawAnswer>>) -> Vec<IndexMap<String, Value>> {
    submissions
        .into_iter()
        .map(|submission| {
            submission
                .into_iter()
                .map(|(id, raw)| (id.as_str().to_owned(), raw.0))
                .collect()
        })
        .collect()
}

/// Build the staged record for an update from `prep`, the base value, the
/// `reanswer` flag, and the submissions accepted so far.
pub fn record(
    prep: &Prepared,
    base: &str,
    reanswer: bool,
    submissions: Vec<IndexMap<Id, RawAnswer>>,
) -> StagedRecord {
    let mut record = StagedRecord::new_with_context(
        prep.context.clone(),
        prep.resolved.commit.clone(),
        prep.resolved.named,
        prep.now.to_string(),
        to_stored(submissions),
    );
    record.base = Some(base.to_owned());
    if base == BASELINE_MARKER {
        record.baseline_entry = Some(crate::staging::BaselinePin {
            entry: prep.installed.as_ref().map(Application::to_value),
        });
    }
    record.reanswer = reanswer;
    record.part_selection = prep.template.part_selection.clone();
    crate::operations::save_document_answers(&prep.template, &mut record);
    record
}

/// One request's Git-bound operation. It is not `Send` with the current Git features.
/// Move owned [`StagedRecord`] inputs into a blocking worker, construct and consume
/// this operation there, and return its `Send` record/response across the worker boundary.
/// Serialize `record` and rebuild through `resume` for each subsequent request.
pub struct UpdateSession {
    ended: Option<crate::Ended>,
    /// Prepared update state and template.
    pub prepared: Prepared,
    /// Staged update record persisted across requests.
    pub record: StagedRecord,
    /// Canonical path to the target directory.
    pub target: crate::staging::CanonicalTarget,
}

/// Errors returned when starting, resuming, answering, or applying an `UpdateSession`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SessionError {
    /// Update preparation or resume error.
    #[error("{0}")]
    Update(#[from] UpdateError),
    /// Shared session operation error.
    #[error("{0}")]
    Operation(#[from] crate::operations::OperationError),
    /// Staged record persistence or replay error.
    #[error("{0}")]
    Staging(#[from] crate::staging::StagingError),
    /// Three-way merge or write error.
    #[error("{0}")]
    Merge(#[from] MergeError),
    /// Template or interview evaluation error.
    #[error("{0}")]
    Evaluation(#[from] crate::EvalError),
}
impl UpdateSession {
    /// Admit current document inputs and parts, then submit `overrides` together with
    /// the recorded answers. The owned record retains initial overrides, including
    /// rejected values, so state and structured rejections survive reconstruction.
    /// Accepted submissions and any flow end are retained.
    /// Unlike [`crate::operations::Session::start`]'s admission-only answers,
    /// these values also answer the update interview. Use [`Self::state`] before
    /// acquiring more input or applying; an ended interview must not be applied.
    #[allow(clippy::result_large_err)]
    pub fn start(
        prepared: Prepared,
        target: crate::staging::CanonicalTarget,
        base: UpdateBase,
        reanswer: bool,
        parts: crate::parts::Selection,
        inputs: &[std::path::PathBuf],
        overrides: &RawAnswers,
    ) -> Result<Self, SessionError> {
        Self::start_with(
            prepared, target, base, reanswer, parts, inputs, overrides, false,
        )
    }

    /// Start like [`Self::start`] for a caller that submits only the answers an
    /// update still needs, and accounts for each one. An answer to a question that
    /// the template does not define or that the interview skips is refused as
    /// [`crate::operations::OperationError::Input`]. An answer that its question
    /// rejects is asked again with the rejection, also when the question is
    /// optional or a file answers it, and so is a rejected recorded answer. When a
    /// flow node ends the interview, that end is reported instead.
    ///
    /// [`Self::answer`] adds to the overrides and replays them all, so it holds
    /// every submission to the same rules: a valid answer is kept, a rejected one
    /// stays open until another replaces it, and a refusal changes nothing. An
    /// accepted answer and an admitted document are fixed: an equal answer is
    /// ignored, and a different one rejects its whole submission. The
    /// question schemas are closed with `additionalProperties: false`. The record
    /// keeps this mode for [`Self::resume`] and [`Self::from_prepared`].
    #[allow(clippy::result_large_err)]
    pub fn start_unanswered_only(
        prepared: Prepared,
        target: crate::staging::CanonicalTarget,
        base: UpdateBase,
        parts: crate::parts::Selection,
        inputs: &[std::path::PathBuf],
        overrides: &RawAnswers,
    ) -> Result<Self, SessionError> {
        Self::start_with(
            prepared, target, base, false, parts, inputs, overrides, true,
        )
    }

    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    fn start_with(
        mut prepared: Prepared,
        target: crate::staging::CanonicalTarget,
        base: UpdateBase,
        reanswer: bool,
        parts: crate::parts::Selection,
        inputs: &[std::path::PathBuf],
        overrides: &RawAnswers,
        unanswered_only: bool,
    ) -> Result<Self, SessionError> {
        if prepared.context.target() != &target {
            return Err(crate::operations::OperationError::Input(
                "prepared update does not match the target".into(),
            )
            .into());
        }
        if unanswered_only {
            refuse_unknown(overrides, &prepared.template)?;
        }
        let admit = if unanswered_only {
            crate::document::prepare_asking_invalid
        } else {
            crate::document::prepare
        };
        admit(&mut prepared.template, target.as_path(), inputs, overrides)
            .map_err(crate::operations::OperationError::from)?;
        crate::operations::admit_parts(&mut prepared.template, parts, None, overrides)
            .map_err(crate::operations::OperationError::Parts)?;
        let base = stored_base(&base, prepared.base_application.as_ref());
        let mut record = record(&prepared, &base, reanswer, vec![]);
        record.unanswered_only = unanswered_only;
        record.update_overrides = overrides
            .iter()
            .map(|(id, raw)| (id.to_string(), raw.0.clone()))
            .collect();
        let driven = crate::applied::drive_update_resume_with_overrides(
            &prepared.template,
            Seed {
                now: prepared.now.clone(),
                defaults: prepared.configured_defaults.clone(),
                context: prepared.context.clone(),
            },
            &prepared.recorded,
            &[],
            overrides,
            reanswer,
            unanswered_only,
        )?;
        if unanswered_only {
            refuse_skipped(overrides, &driven)?;
        }
        let mut ended = None;
        match driven {
            crate::applied::UpdateDrive::Completed { submissions, .. } => {
                record.submissions = to_stored(submissions);
            }
            crate::applied::UpdateDrive::Ask { submissions, .. } => {
                record.submissions = to_stored(submissions);
            }
            crate::applied::UpdateDrive::Ended(end) => {
                ended = Some(end);
            }
        };
        crate::operations::save_document_answers(&prepared.template, &mut record);
        Ok(Self {
            prepared,
            record,
            target,
            ended,
        })
    }

    /// Reload a staged update session from its persisted record and environment.
    #[allow(clippy::too_many_arguments, clippy::result_large_err)]
    pub fn resume(
        record: StagedRecord,
        target: crate::staging::CanonicalTarget,
        paths: &Dirs,
        trust: bool,
        environment: &mut Environment<impl crate::context::FixedEnvironmentSource>,
    ) -> Result<Self, SessionError> {
        let base = base_of(&record).map_err(UpdateError::Error)?;
        let prepared = resume_prepared(&record, &base, &target, paths, trust, environment)?;
        Self::from_prepared(prepared, record, target)
    }

    /// Attach an admitted replay record to the matching prepared operation without new file reads.
    pub fn from_prepared(
        mut prepared: Prepared,
        record: StagedRecord,
        target: crate::staging::CanonicalTarget,
    ) -> Result<Self, SessionError> {
        record.invocation_context(&target)?;
        if prepared.context.target() != &target
            || record.template != prepared.resolved.formal_name
            || record.commit != prepared.resolved.commit
        {
            return Err(crate::operations::OperationError::Input(
                "prepared update does not match the replay record and target".into(),
            )
            .into());
        }
        crate::document::restore_missing(
            &mut prepared.template,
            &crate::operations::recorded_answers(&record),
        )
        .map_err(UpdateError::Error)?;
        Ok(Self {
            prepared,
            record,
            target,
            ended: None,
        })
    }
    /// Admit document inputs for unanswered questions in the active update session.
    pub fn admit_documents(
        &mut self,
        inputs: &[std::path::PathBuf],
        incoming: &RawAnswers,
    ) -> Result<(), SessionError> {
        if self.record.unanswered_only {
            let supplied = self.overrides()?;
            crate::document::prepare_staged_asking_invalid(
                &mut self.prepared.template,
                self.target.as_path(),
                inputs,
                &crate::operations::recorded_answers(&self.record),
                &supplied,
                incoming,
            )
            .map_err(crate::operations::OperationError::from)?;
            crate::operations::save_document_answers(&self.prepared.template, &mut self.record);
            return Ok(());
        }
        crate::operations::prepare_staged_documents(
            &mut self.prepared.template,
            self.target.as_path(),
            inputs,
            incoming,
            &mut self.record,
        )
        .map_err(crate::operations::OperationError::from)?;
        Ok(())
    }
    /// Save replay-normalized accepted progress. Refusal/preview retain the record; an end consumes it.
    pub fn persist(&mut self, store: &crate::staging::Store) -> Result<(), SessionError> {
        if self.record_progress()? {
            store.save(&self.target, &self.record)?;
        } else {
            store.remove(&self.target)?;
        }
        Ok(())
    }

    fn overrides(&self) -> Result<RawAnswers, SessionError> {
        Ok(
            to_raw_staged(std::slice::from_ref(&self.record.update_overrides))
                .map_err(UpdateError::Error)?
                .into_iter()
                .flatten()
                .collect(),
        )
    }

    /// Replay the staged update interview from recorded and staged submissions.
    pub fn replay(&self) -> Result<crate::applied::UpdateDrive<'_>, SessionError> {
        if let Some(ended) = &self.ended {
            return Ok(crate::applied::UpdateDrive::Ended(ended.clone()));
        }
        // With this mode the overrides hold every answer the caller submitted, so
        // the recorded batches follow from them.
        let staged = if self.record.unanswered_only {
            vec![]
        } else {
            to_raw_staged(&self.record.submissions).map_err(UpdateError::Error)?
        };
        let overrides = self.overrides()?;
        let driven = crate::applied::drive_update_resume_with_overrides(
            &self.prepared.template,
            Seed {
                now: self.prepared.now.clone(),
                defaults: self.prepared.configured_defaults.clone(),
                context: self.prepared.context.clone(),
            },
            &self.prepared.recorded,
            &staged,
            &overrides,
            self.record.reanswer,
            self.record.unanswered_only,
        )?;
        if self.record.unanswered_only {
            refuse_skipped(&overrides, &driven)?;
        }
        Ok(driven)
    }

    /// Compute the current protocol session state for this update.
    pub fn state(&self) -> Result<crate::operations::SessionState, SessionError> {
        use crate::{applied::UpdateDrive, operations::SessionState};
        Ok(match self.replay()? {
            UpdateDrive::Completed { completed, .. } => SessionState::Completed(completed),
            UpdateDrive::Ended(ended) => SessionState::Ended(ended),
            UpdateDrive::Ask {
                pending,
                rejections,
                submissions,
            } => self.response(&pending, rejections, &submissions)?,
        })
    }

    fn response(
        &self,
        pending: &crate::Pending<'_>,
        rejections: crate::Rejections,
        submissions: &[RawAnswers],
    ) -> Result<crate::operations::SessionState, SessionError> {
        let covered = crate::applied::covered_answers(
            pending,
            &self.prepared.recorded,
            submissions,
            &self.overrides()?,
            &self.prepared.configured_defaults,
            self.record.reanswer,
        )?;
        let mut document = crate::protocol::batch_document(
            pending.batch(),
            &crate::protocol::Context::new(&self.target, &self.record),
            (!rejections.is_empty()).then_some(&rejections),
        );
        for id in covered.keys() {
            document["schema"]["properties"]
                .as_object_mut()
                .expect("batch properties")
                .remove(id.as_str());
            document["schema"]["required"]
                .as_array_mut()
                .expect("batch required")
                .retain(|value| value.as_str() != Some(id.as_str()));
        }
        if self.record.unanswered_only {
            document["schema"]["additionalProperties"] = json!(false);
        }
        Ok(crate::operations::SessionState::Asking {
            document,
            rejections,
        })
    }

    /// Submit answers for the current pending batch and advance the update interview.
    #[allow(clippy::result_large_err)]
    pub fn answer(
        &mut self,
        answers: RawAnswers,
    ) -> Result<crate::operations::SessionState, SessionError> {
        if self.record.unanswered_only {
            return self.answer_unanswered_only(answers);
        }
        let accepted = match self.replay()? {
            crate::applied::UpdateDrive::Ask {
                pending,
                mut submissions,
                ..
            } => {
                let mut submitted = crate::applied::covered_answers(
                    &pending,
                    &self.prepared.recorded,
                    &submissions,
                    &self.overrides()?,
                    &self.prepared.configured_defaults,
                    self.record.reanswer,
                )?;
                submitted.extend(answers);
                match pending.answer(submitted.clone()) {
                    Ok(crate::Interview::Ended(ended)) if ended.kind() == crate::EndKind::Abort => {
                        return Ok(self.end(ended));
                    }
                    // The replay can have accepted batches after the last
                    // recorded one; they come before this submission.
                    Ok(_) => {
                        submissions.push(submitted);
                        submissions
                    }
                    Err(crate::AnswerError::Rejected {
                        pending,
                        rejections,
                    }) => return self.response(&pending, rejections, &submissions),
                    Err(crate::AnswerError::Eval(e)) => return Err(e.into()),
                }
            }
            _ => return Err(submission_after_end()),
        };
        self.record.submissions = to_stored(accepted);
        match self.state()? {
            crate::operations::SessionState::Ended(ended) => Ok(self.end(ended)),
            state => Ok(state),
        }
    }

    /// Add `answers` to the overrides and replay them all, as a new run of the
    /// command does with an accumulated answers document. An answer that a replay
    /// accepted and an admitted document are fixed: an equal answer changes
    /// nothing and a different one rejects the submission. A rejected answer stays
    /// with its question until another replaces it, and a refusal changes nothing.
    #[allow(clippy::result_large_err)]
    fn answer_unanswered_only(
        &mut self,
        mut answers: RawAnswers,
    ) -> Result<crate::operations::SessionState, SessionError> {
        use crate::interview::{Repeated, already_answered};
        let template = &self.prepared.template;
        refuse_unknown(&answers, template)?;
        // The record is persisted, so it never takes a password.
        if let Some(id) = template.git_question()
            && let Some(url) = answers.get(id).and_then(|raw| raw.0.as_str())
            && crate::source::has_password(url)
        {
            return Err(crate::operations::OperationError::Input(format!(
                "question \"{id}\": {}",
                crate::source::PASSWORD_REFUSED
            ))
            .into());
        }
        let crate::applied::UpdateDrive::Ask {
            pending,
            submissions,
            mut rejections,
        } = self.replay()?
        else {
            return Err(submission_after_end());
        };
        let admitted = crate::document::admitted(template);
        let mut conflicts = vec![];
        let mut equal = vec![];
        for (id, raw) in &answers {
            // The replay refuses an answer to a skipped question.
            if pending.was_skipped(id) {
                continue;
            }
            if let Some(document) = admitted.get(id) {
                // An equal one stays an override, in case its question is skipped.
                if document.0 != raw.0 {
                    conflicts.push(already_answered(id, &document.0));
                }
                continue;
            }
            let question = template.question(id).expect("a known question");
            match pending.repeated(question, &raw.0)? {
                Repeated::Not => {}
                Repeated::Same => equal.push(id.clone()),
                Repeated::Different(rejection) => conflicts.push(rejection),
            }
        }
        if !conflicts.is_empty() {
            rejections.extend(conflicts);
            return self.response(&pending, rejections, &submissions);
        }
        answers.retain(|id, _| !equal.contains(id));
        let earlier = self.record.clone();
        self.record
            .update_overrides
            .extend(to_stored(vec![answers]).into_iter().flatten());
        match self.record_progress().and_then(|_| self.state()) {
            Ok(crate::operations::SessionState::Ended(ended)) => Ok(self.end(ended)),
            Ok(state) => Ok(state),
            Err(error) => {
                self.record = earlier;
                Err(error)
            }
        }
    }

    fn end(&mut self, ended: crate::Ended) -> crate::operations::SessionState {
        self.ended = Some(ended.clone());
        crate::operations::SessionState::Ended(ended)
    }

    /// Record the batches a replay accepts; `false` when a flow ended it.
    #[allow(clippy::result_large_err)]
    fn record_progress(&mut self) -> Result<bool, SessionError> {
        let submissions = match self.replay()? {
            crate::applied::UpdateDrive::Completed { submissions, .. }
            | crate::applied::UpdateDrive::Ask { submissions, .. } => to_stored(submissions),
            crate::applied::UpdateDrive::Ended(_) => return Ok(false),
        };
        self.record.submissions = submissions;
        crate::operations::save_document_answers(&self.prepared.template, &mut self.record);
        Ok(true)
    }

    /// Consume the loaded request while leaving its persisted record intact on preview/refusal/failure.
    #[allow(clippy::result_large_err)]
    pub fn apply(
        self,
        completed: &crate::Completed,
        dry_run: bool,
        runner: &dyn crate::hook::HookRunner,
        store: Option<&crate::staging::Store>,
    ) -> Result<(Merged, UpdateReport), SessionError> {
        self.apply_with_options(
            completed,
            UpdateOptions {
                dry_run,
                ..Default::default()
            },
            runner,
            store,
        )
    }

    /// Apply or preview with a force choice for this request only. Trust and
    /// persisted interview progress do not authorize replacement of region drift.
    #[allow(clippy::result_large_err)]
    pub fn apply_with_options(
        self,
        completed: &crate::Completed,
        options: UpdateOptions,
        runner: &dyn crate::hook::HookRunner,
        store: Option<&crate::staging::Store>,
    ) -> Result<(Merged, UpdateReport), SessionError> {
        let preview = effective_dry_run(options.dry_run, completed);
        let result = self
            .prepared
            .finish_with_options(&self.target, completed, options, runner)?;
        if !preview
            && matches!(result.0, Merged::Written { .. } | Merged::AlreadyCurrent)
            && let Some(store) = store
        {
            store.remove(&self.target)?;
        }
        Ok(result)
    }
}

fn submission_after_end() -> SessionError {
    UpdateError::Error("submission after completed interview".into()).into()
}

/// Refuse the answers to questions that `template` does not define.
#[allow(clippy::result_large_err)]
fn refuse_unknown(answers: &RawAnswers, template: &Template) -> Result<(), SessionError> {
    refuse_unused(answers, "this template does not define", |id| {
        !template.has_question_id(id)
    })
}

/// Refuse the overrides of questions that `driven` skipped. A flow end stands
/// instead: nothing is planned, and the template gives its own reason.
#[allow(clippy::result_large_err)]
fn refuse_skipped(
    overrides: &RawAnswers,
    driven: &crate::applied::UpdateDrive<'_>,
) -> Result<(), SessionError> {
    use crate::applied::UpdateDrive;
    refuse_unused(overrides, "this update skips", |id| match driven {
        UpdateDrive::Completed { completed, .. } => completed.was_skipped(id),
        UpdateDrive::Ask { pending, .. } => pending.was_skipped(id),
        UpdateDrive::Ended(_) => false,
    })
}

/// Refuse the overrides that `unused` selects, naming each question but no value.
#[allow(clippy::result_large_err)]
fn refuse_unused(
    overrides: &RawAnswers,
    reason: &str,
    unused: impl Fn(&Id) -> bool,
) -> Result<(), SessionError> {
    let ids: Vec<String> = overrides
        .keys()
        .filter(|id| unused(id))
        .map(|id| format!("\"{id}\""))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    Err(crate::operations::OperationError::Input(format!(
        "the answers document answers questions {reason}: {}; remove them and retry",
        ids.join(", ")
    ))
    .into())
}

/// Check repository/record cleanliness before resolving other run inputs.
pub fn open_project(target: &crate::staging::CanonicalTarget) -> Result<Project, UpdateError> {
    let project = match Project::open(target) {
        Ok(Some(project)) => project,
        Ok(None) => {
            return Err(UpdateError::NotGit);
        }
        Err(error) => return Err(UpdateError::Project(error)),
    };

    project
        .ensure_record_clean()
        .map_err(UpdateError::Project)?;
    match project.cleanliness() {
        Ok(Cleanliness::Clean) => {}
        Ok(Cleanliness::Dirty { .. }) => {
            return Err(UpdateError::DirtyTarget);
        }
        Err(error) => return Err(UpdateError::Project(error)),
    }
    Ok(project)
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("resolved", &self.resolved)
            .field("context", &self.context)
            .field("trusted", &self.trusted)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for UpdateSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateSession")
            .field("prepared", &self.prepared)
            .field("record", &self.record)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ResumeAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResumeAdmission")
            .field("base_application", &self.base_application)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_template_load_is_a_stopped_update() {
        let load = |stopped| crate::LoadError {
            problems: vec![],
            stopped,
        };
        let other = |_| UpdateError::NotGit;
        assert!(matches!(
            load_failure(load(true), other),
            UpdateError::Stopped
        ));
        assert!(matches!(
            load_failure(load(false), other),
            UpdateError::NotGit
        ));
    }

    #[test]
    fn a_stopped_template_fetch_is_a_stopped_update() {
        use crate::resolve::ResolveError;
        assert!(matches!(
            UpdateError::from(ResolveError::Stopped),
            UpdateError::Stopped
        ));
        assert!(matches!(
            UpdateError::from(ResolveError::NotFound("sample".into())),
            UpdateError::Resolve(ResolveError::NotFound(_))
        ));
    }
}
