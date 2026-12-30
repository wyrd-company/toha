// ---
// relationships:
//   implements: architecture
// ---
//! The template-update route: `apply --update` and `apply --baseline`.
//!
//! An update re-renders a template and merges the difference into the target,
//! three-way against a base. `--update` reads the base from a stored application and
//! replays its recorded answers through the unchanged interview engine; the
//! `--answers` envelope supplies overrides and `--reanswer` re-asks every answer.
//! `--baseline` merges the whole render against an empty base, so unrelated local
//! edits survive. An update refuses a dirty target, an application taken for another
//! target, and a template whose source is not the application's. At a
//! terminal a one-shot update prompts the questions the recorded answers do not
//! settle; the agent stages it with `stage --update` (see `update_stage`).

use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{Value, json};
use std::io::IsTerminal;
use toha::hook::ProcessRunner;

use toha::applied::{Action, Change, ConflictKind, Merged, RepoPath, UpdateDrive, UpdateReport};
use toha::protocol::{self, AppliedHook, ApplyReport, Context};

use crate::{Dirs, Outcome, read_answers_text, requirement_error, setup};
use toha::protocol::ErrorKind;

pub use toha::updates::UpdateBase;

/// How a route reports a failure.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reporting {
    /// Text on standard error.
    Text,
    /// A document for the failures the scripted update route has one for, text
    /// for the rest.
    Scripted,
    /// `--unanswered-only`: one JSON result document for every failure.
    Documents,
}
impl Reporting {
    /// How `command` reports a failure before its route starts.
    pub(crate) fn at_startup(command: &crate::Command) -> Self {
        match command {
            crate::Command::Apply {
                unanswered_only: true,
                ..
            } => Self::Documents,
            _ => Self::Text,
        }
    }
    fn scripted(self) -> bool {
        self != Self::Text
    }
    /// `outcome`, with a text failure turned into an `error` document of `kind`
    /// when every failure is a document.
    pub(crate) fn fail(
        self,
        kind: ErrorKind,
        outcome: Outcome,
        context: Option<&Context>,
    ) -> Outcome {
        if self != Self::Documents {
            return outcome;
        }
        let (kind, message, commands, code) = match outcome {
            Outcome::Error(message) => (kind, message, vec![], 1),
            Outcome::Usage(message) => (ErrorKind::Input, message, vec![], 2),
            Outcome::Ambiguous { name, retry, .. } => (
                ErrorKind::Ambiguous,
                format!("ambiguous template name: {name}"),
                retry,
                5,
            ),
            other => return other,
        };
        Outcome::Document(
            protocol::error_document(
                &protocol::ResultError {
                    kind,
                    message,
                    commands,
                },
                context,
            ),
            code,
        )
    }
}

/// `apply --update PATH [--answers FILE] [--reanswer | --unanswered-only]` and `apply --baseline
/// TEMPLATE PATH --answers FILE`.
#[allow(clippy::too_many_arguments)]
pub fn run_update(
    base: UpdateBase,
    template_arg: Option<String>,
    path: &Path,
    answers: Option<String>,
    reanswer: bool,
    unanswered_only: bool,
    force: bool,
    dry_run: bool,
    trust: bool,
    allow_downgrade: bool,
    input: &[PathBuf],
    parts: toha::parts::Selection,
    dirs: &Dirs,
) -> Outcome {
    let reporting = match (unanswered_only, answers.is_some()) {
        (true, _) => Reporting::Documents,
        (false, true) => Reporting::Scripted,
        (false, false) => Reporting::Text,
    };
    let invocation = crate::guidance::Invocation::Apply {
        template: template_arg.as_deref().map(crate::guidance::Arg::Given),
        path,
        answers: answers.as_deref().map(crate::guidance::Arg::Given),
        force,
        dry_run,
        trust,
    };
    let baseline = matches!(base, UpdateBase::Baseline);
    let drift_guidance = crate::guidance::update_drift(
        &invocation,
        baseline,
        reanswer,
        allow_downgrade,
        input,
        &parts,
    );
    let retry = if unanswered_only {
        crate::guidance::update_unanswered_only(&invocation, true, input, &parts)
    } else {
        crate::guidance::update_downgrade(&invocation, baseline, reanswer, false, input, &parts)
    };
    // The downgrade choice precedes the interview, planning and trust, so a
    // dry run and an untrusted preview ask for it too.
    let downgrade = if allow_downgrade {
        Downgrade::Allowed
    } else if answers.is_some() {
        Downgrade::Document { retry: &retry }
    } else if std::io::stdin().is_terminal() {
        Downgrade::Ask
    } else {
        Downgrade::Refuse { retry: &retry }
    };
    let (target, _store) = match setup(path, dirs) {
        Ok(value) => value,
        Err(error) => return reporting.fail(ErrorKind::Input, Outcome::Error(error), None),
    };
    let prep = match prepare(
        &base,
        template_arg,
        &target,
        dirs,
        trust,
        PrepareMode::Apply,
        false,
        reporting,
        downgrade,
    ) {
        Ok(value) => value,
        Err(outcome) if unanswered_only => {
            let outcome = outcome.retry(|formal| {
                let formal = crate::guidance::formal_for("apply", formal);
                let invocation = crate::guidance::Invocation::Apply {
                    template: Some(crate::guidance::Arg::Given(formal)),
                    path,
                    answers: answers.as_deref().map(crate::guidance::Arg::Given),
                    force,
                    dry_run,
                    trust,
                };
                crate::guidance::update_unanswered_only(&invocation, allow_downgrade, input, &parts)
            });
            return reporting.fail(ErrorKind::Source, outcome, None);
        }
        Err(outcome) => return outcome,
    };
    let document_context =
        Context::for_template(&target, &prep.resolved.formal_name, &prep.resolved.commit);

    // The override answers from `--answers`, identity-checked against the
    // resolved template.
    let overrides = match &answers {
        Some(file) => {
            let text = match read_answers_text(file) {
                Ok(value) => value,
                Err(error) => {
                    return reporting.fail(
                        ErrorKind::Input,
                        Outcome::Error(error),
                        Some(&document_context),
                    );
                }
            };
            match toha::protocol::document_answers(&prep.resolved.formal_name, &text) {
                Ok(value) => value,
                Err(error) if unanswered_only => {
                    let error = crate::document_error(error.into(), &prep.resolved.formal_name);
                    return Outcome::Document(
                        protocol::error_document(&error, Some(&document_context)),
                        1,
                    );
                }
                Err(error) => return Outcome::Error(error.to_string()),
            }
        }
        None => IndexMap::new(),
    };

    // One-shot part flags are usage errors before lazy document-file admission.
    if let Err(error) = parts.admit(&prep.template, &overrides) {
        return reporting.fail(
            ErrorKind::Input,
            Outcome::Usage(error),
            Some(&document_context),
        );
    }

    let started = if unanswered_only {
        toha::updates::UpdateSession::start_unanswered_only(
            prep,
            target.clone(),
            base,
            parts,
            input,
            &overrides,
        )
    } else {
        toha::updates::UpdateSession::start(
            prep,
            target.clone(),
            base,
            reanswer,
            parts,
            input,
            &overrides,
        )
    };
    let mut session = match started {
        Ok(v) => v,
        Err(toha::updates::SessionError::Operation(e)) => {
            let kind = match &e {
                toha::operations::OperationError::Input(_) => ErrorKind::Input,
                _ => ErrorKind::Render,
            };
            let outcome = crate::operation_error(e, answers.as_ref().map(|_| &document_context));
            return reporting.fail(kind, outcome, Some(&document_context));
        }
        Err(e) => {
            return reporting.fail(
                ErrorKind::Render,
                Outcome::Error(e.to_string()),
                Some(&document_context),
            );
        }
    };
    if answers.is_none() && std::io::stdin().is_terminal() {
        loop {
            let submission = match session.replay() {
                Ok(UpdateDrive::Ask { pending, .. }) => {
                    match crate::terminal::prompt_batch(&pending, &mut crate::terminal::InquireAsk)
                    {
                        Ok(v) => v,
                        Err(e) => return Outcome::Error(e),
                    }
                }
                Ok(_) => break,
                Err(e) => return Outcome::Error(e.to_string()),
            };
            if let Err(e) = session.answer(submission) {
                return Outcome::Error(e.to_string());
            }
        }
    }
    let state = match session.state() {
        Ok(state) => state,
        Err(e) => {
            return reporting.fail(
                ErrorKind::Render,
                Outcome::Error(e.to_string()),
                Some(&document_context),
            );
        }
    };
    match state {
        toha::operations::SessionState::Completed(done) => finish_merge(
            session,
            done,
            toha::updates::UpdateOptions { force, dry_run },
            reporting,
            None,
            &drift_guidance,
        ),
        // The session leaves out the questions that recorded answers settle.
        toha::operations::SessionState::Asking { document, .. } if unanswered_only => {
            Outcome::Document(document, 4)
        }
        toha::operations::SessionState::Asking { .. } if answers.is_none() => Outcome::Error("the update has questions the recorded answers do not settle; stage it with `stage --update` to answer them".into()),
        toha::operations::SessionState::Asking { .. } => match session.replay() {
            Ok(UpdateDrive::Ask { pending, rejections, .. }) => Outcome::Document(toha::protocol::batch_document(pending.batch(), &crate::context(&target, &session.record), Some(&rejections)), 4),
            Err(e) => Outcome::Error(e.to_string()), _ => unreachable!("asking update"),
        },
        toha::operations::SessionState::Ended(ended) if unanswered_only => reporting.fail(
            ErrorKind::Replay,
            Outcome::Error(crate::guidance::flow_ended(&ended)),
            Some(&document_context),
        ),
        toha::operations::SessionState::Ended(ended) => { eprintln!("{}", crate::guidance::flow_ended(&ended)); Outcome::Error(format!("the template ended the interview: {:?}", ended.kind())) },
        _ => unreachable!("known session state"),
    }
}

pub use toha::updates::{PrepareMode, Prepared};
/// The `error` document kind of a failure to prepare an update.
fn update_error_kind(error: &toha::updates::UpdateError) -> ErrorKind {
    use toha::updates::UpdateError as E;
    match error {
        E::NotGit | E::Project(_) | E::VersionMismatch { .. } => ErrorKind::Record,
        E::DirtyTarget => ErrorKind::Conflict,
        E::Base { .. } => ErrorKind::Replay,
        _ => ErrorKind::Source,
    }
}
fn update_error(error: toha::updates::UpdateError, reporting: Reporting) -> Outcome {
    let kind = update_error_kind(&error);
    let outcome = match error {
        toha::updates::UpdateError::WithWarnings { warnings, source } => {
            crate::report_config_warnings(&warnings);
            update_error(*source, reporting)
        }
        toha::updates::UpdateError::StaleApplication => Outcome::Error(
            "the applied record entry changed; run stage TEMPLATE PATH --update".into(),
        ),
        toha::updates::UpdateError::InvalidApplication => {
            Outcome::Error("invalid staged application; run stage TEMPLATE PATH --update".into())
        }
        toha::updates::UpdateError::StaleBaseline => Outcome::Error(
            "the applied record entry changed since the baseline was staged; run stage TEMPLATE PATH --baseline"
                .into(),
        ),
        toha::updates::UpdateError::Base {
            template,
            revision,
            reason,
        } => Outcome::Error(format!(
            "cannot render merge base for {template} at {revision:?}: {reason}; use apply TEMPLATE PATH --baseline to re-baseline"
        )),
        toha::updates::UpdateError::Error(e) => Outcome::Error(e),
        toha::updates::UpdateError::Resolve(e) => crate::resolve_error(e),
        toha::updates::UpdateError::Requirements(e) => {
            if reporting.scripted() {
                requirement_error(&e)
            } else {
                Outcome::Error(e.to_string())
            }
        }
        other => Outcome::Error(other.to_string()),
    };
    // An ambiguous name keeps its matches until the route names its commands.
    match outcome {
        Outcome::Ambiguous { .. } => outcome,
        outcome => reporting.fail(kind, outcome, None),
    }
}
/// How a route settles a downgrade after the installed entry is selected and
/// before the interview, hooks, planning or a staged write.
pub(crate) enum Downgrade<'a> {
    /// `--allow-downgrade` was given.
    Allowed,
    /// A direct terminal apply: ask, defaulting to no.
    Ask,
    /// A scripted apply: one `input` error document naming `retry`.
    Document { retry: &'a str },
    /// A nonterminal apply or any stage: guidance naming `retry`.
    Refuse { retry: &'a str },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    base: &UpdateBase,
    template_arg: Option<String>,
    target: &toha::staging::CanonicalTarget,
    dirs: &Dirs,
    trust: bool,
    mode: PrepareMode,
    interactive: bool,
    reporting: Reporting,
    downgrade: Downgrade,
) -> Result<Prepared, Outcome> {
    toha::updates::open_project(target).map_err(|e| update_error(e, reporting))?;
    let cwd = std::env::current_dir().map_err(|e| Outcome::Error(e.to_string()))?;
    let (config, registry) = cli_context(dirs, &cwd)?;
    let template_arg = template_arg.ok_or_else(|| {
        let message =
            "apply --update and --baseline need a template operand: apply TEMPLATE PATH --update";
        reporting.fail(ErrorKind::Input, Outcome::Error(message.into()), None)
    })?;
    let preparation = toha::updates::Preparation::new(
        base,
        &template_arg,
        target,
        dirs,
        &config,
        &registry,
        &cwd,
    )
    .map_err(|e| update_error(e, reporting))?;
    let change = preparation.version_change();
    if change.is_downgrade() {
        match downgrade {
            Downgrade::Allowed => {}
            Downgrade::Ask => {
                if !crate::terminal::confirm_downgrade(&change) {
                    return Err(Outcome::Error("Template downgrade declined.".into()));
                }
            }
            Downgrade::Document { retry } => {
                return Err(Outcome::Document(
                    toha::protocol::error_document(
                        &toha::protocol::ResultError {
                            kind: toha::protocol::ErrorKind::Input,
                            message: crate::guidance::downgrade_refused(&change, retry),
                            commands: vec![retry.to_owned()],
                        },
                        None,
                    ),
                    1,
                ));
            }
            Downgrade::Refuse { retry } => {
                return Err(Outcome::Error(crate::guidance::downgrade_refused(
                    &change, retry,
                )));
            }
        }
    }
    let now = crate::runtime_now().map_err(Outcome::Error)?;
    let mut source = crate::HostEnvironmentSource;
    let mut environment = toha::updates::Environment {
        config: &config,
        registry: &registry,
        cwd: &cwd,
        now,
        host: toha::context::HostFacts::capture(),
        is_admin: crate::is_admin(),
        source: &mut source,
    };
    let result = preparation
        .finish(trust, mode, interactive, &mut environment)
        .map_err(|e| update_error(e, reporting))?;
    crate::report_config_warnings(&result.warnings);
    Ok(result)
}
pub(crate) fn resume_prepared(
    saved: &crate::StagedRecord,
    base: &UpdateBase,
    target: &toha::staging::CanonicalTarget,
    dirs: &Dirs,
    trust: bool,
) -> Result<Prepared, Outcome> {
    let admission = toha::updates::admit_resume(saved, base, target)
        .map_err(|e| update_error(e, Reporting::Text))?;
    let cwd = std::env::current_dir().map_err(|e| Outcome::Error(e.to_string()))?;
    let (config, registry) = cli_context(dirs, &cwd)?;
    let now = crate::runtime_now().map_err(Outcome::Error)?;
    let mut source = crate::HostEnvironmentSource;
    let mut environment = toha::updates::Environment {
        config: &config,
        registry: &registry,
        cwd: &cwd,
        now,
        host: toha::context::HostFacts::capture(),
        is_admin: crate::is_admin(),
        source: &mut source,
    };
    let result =
        toha::updates::resume_admitted(admission, saved, target, dirs, trust, &mut environment)
            .map_err(|e| update_error(e, Reporting::Text))?;
    crate::report_config_warnings(&result.warnings);
    Ok(result)
}

/// Build the application inputs from a completed update interview and merge them
/// into the project, mapping the merge result to an `Outcome`.
pub(crate) fn finish_merge(
    session: toha::updates::UpdateSession,
    mut completed: toha::Completed,
    options: toha::updates::UpdateOptions,
    reporting: Reporting,
    store: Option<&toha::staging::Store>,
    drift_guidance: &str,
) -> Outcome {
    let scripted = reporting.scripted();
    let prep = &session.prepared;
    let target = &session.target;
    let dry_run = toha::updates::effective_dry_run(options.dry_run, &completed);
    // The result documents carry the invocation context; build it from `prep`
    // before the merge consumes the base.
    let saved = crate::StagedRecord::new_with_context(
        prep.context.clone(),
        prep.resolved.commit.clone(),
        prep.resolved.named,
        prep.now.to_string(),
        vec![],
    );
    let ctx = crate::context(target, &saved);
    // Record the revision actually rendered, including a newly selected content
    // revision when the caller names the current template explicitly.
    let revision = match crate::cli::resolve::applied_revision(
        &prep.resolved.formal_name,
        &prep.resolved.commit,
    ) {
        Ok(revision) => revision,
        Err(error) => {
            return reporting.fail(
                ErrorKind::Source,
                Outcome::Error(error.to_string()),
                Some(&ctx),
            );
        }
    };
    let metadata = crate::parts_output::metadata(
        prep.base_application.as_ref().map(|a| a.revision()),
        &revision,
        prep.base_application
            .as_ref()
            .map(|a| a.parts.as_slice())
            .unwrap_or(&[]),
        &prep.template.selected_parts(&completed),
    );
    let runner: &dyn toha::hook::HookRunner = if scripted {
        &crate::ScriptedRunner
    } else {
        &ProcessRunner
    };
    // The git user-name warning is shown before the merge writes anything.
    // A scripted result also keeps it in `messages`; a text result, which
    // lists messages after the changes, does not repeat it.
    if let Some(warning) = completed.git_user_name_warning().map(str::to_owned) {
        eprintln!("{warning}");
        if !scripted {
            completed.messages.retain(|message| *message != warning);
            completed
                .last_messages
                .retain(|message| *message != warning);
        }
    }
    match session.apply_with_options(&completed, options, runner, store) {
        Ok((merged, report)) => {
            let outcome = match merged_outcome(merged, &ctx, &report) {
                Outcome::Document(document, code) => {
                    Outcome::Document(crate::with_application(document, &metadata), code)
                }
                other => other,
            };
            if scripted {
                outcome
            } else {
                crate::update_output::text_outcome(outcome, &report, dry_run)
            }
        }
        Err(toha::updates::SessionError::Merge(toha::applied::MergeError::Apply(error)))
            if scripted =>
        {
            crate::scripted_apply_error(*error, &ctx)
        }
        Err(toha::updates::SessionError::Merge(toha::applied::MergeError::Apply(error)))
            if matches!(*error, toha::ApplyError::Drift(_)) =>
        {
            Outcome::Error(format!("{error}\n{drift_guidance}"))
        }
        Err(toha::updates::SessionError::Merge(toha::applied::MergeError::Apply(error)))
            if matches!(*error, toha::ApplyError::Conflicts(_)) =>
        {
            Outcome::Error(format!(
                "{error}\n{}",
                crate::guidance::update_outside_conflict()
            ))
        }
        Err(error) => {
            use toha::applied::MergeError as M;
            let kind = match &error {
                toha::updates::SessionError::Merge(M::Occupied(_) | M::Changed) => {
                    ErrorKind::Conflict
                }
                toha::updates::SessionError::Merge(M::Git(_)) => ErrorKind::Git,
                _ => ErrorKind::Render,
            };
            reporting.fail(kind, Outcome::Error(error.to_string()), Some(&ctx))
        }
    }
}

/// Load the command context, mapping a resolve error to an `Outcome`.
fn cli_context(
    dirs: &Dirs,
    cwd: &Path,
) -> Result<(toha::config::Config, toha::registry::Registry), Outcome> {
    crate::cli::resolve::load_context(dirs, cwd).map_err(crate::resolve_error)
}

/// Map a merge result to the caller's result document. Planned and written
/// results carry reached messages and merge details. Written results also
/// name the saved record and report the hooks that ran.
fn merged_outcome(merged: Merged, ctx: &Context, report: &UpdateReport) -> Outcome {
    match merged {
        Merged::AlreadyCurrent => {
            let document = protocol::shell("already-current", ctx);
            Outcome::Document(document, 0)
        }
        // An untrusted update previews the plan and writes nothing, like a dry run.
        Merged::NeedsTrust => {
            let mut document = protocol::shell("planned", ctx);
            document["files"] = json!([]);
            document["messages"] = json!(report.messages);
            document["hooks"] = json!([]);
            document["trusted"] = json!(false);
            document["merge"] = json!({ "changes": [], "conflicted": [] });
            Outcome::Document(document, 0)
        }
        Merged::Planned { changes } => {
            let mut document = protocol::shell("planned", ctx);
            document["files"] = json!([]);
            document["messages"] = json!(report.messages);
            document["hooks"] = json!([]);
            document["trusted"] = json!(true);
            document["merge"] = merge_member(&changes, &[]);
            Outcome::Document(document, 0)
        }
        Merged::Written {
            record,
            changes,
            conflicted,
        } => {
            let mut document = protocol::applied_document(
                &ApplyReport {
                    files: vec![],
                    messages: report.messages.clone(),
                    hooks: report.hooks.iter().map(AppliedHook::from).collect(),
                    git: None,
                },
                ctx,
            );
            document["record"] = json!({ "path": record });
            document["merge"] = merge_member(&changes, &conflicted);
            Outcome::Document(document, 0)
        }
    }
}

/// The `merge` member: the changed paths with their actions, and the conflicted
/// paths the operator must resolve.
fn merge_member(changes: &[Change], conflicted: &[RepoPath]) -> Value {
    json!({
        "changes": changes.iter().map(change_json).collect::<Vec<_>>(),
        "conflicted": conflicted.iter().map(|path| path.to_string()).collect::<Vec<_>>(),
    })
}

/// One merge change as `{ path, action, conflict? }`.
fn change_json(change: &Change) -> Value {
    let (action, conflict) = match change.action {
        Action::Added => ("added", None),
        Action::Updated => ("updated", None),
        Action::Merged => ("merged", None),
        Action::Deleted => ("deleted", None),
        Action::NotPreviewed => ("not-previewed", None),
        Action::Conflicted(kind) => ("conflicted", Some(conflict_name(kind))),
    };
    let mut object = json!({ "path": change.path.to_string(), "action": action });
    if let Some(conflict) = conflict {
        object["conflict"] = json!(conflict);
    }
    object
}

/// The stable name of a conflict kind.
fn conflict_name(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::Content => "content",
        ConflictKind::AddAdd => "add-add",
        ConflictKind::ModifyDelete => "modify-delete",
        ConflictKind::FileDirectory => "file-directory",
        ConflictKind::Binary => "binary",
        ConflictKind::Driver => "driver",
    }
}
