// ---
// relationships:
//   implements: interview-protocol
// ---
//! The interview protocol boundary: the external answers envelope, the identity
//! gate, and the result documents.
//!
//! External JSON cannot yield a raw or verified answer capability without first
//! passing the identity gate. The removed public external-JSON parser no longer
//! compiles:
//!
//! ```compile_fail
//! let _ = toha::protocol::parse_answers("{}");
//! ```
//!
//! `VerifiedSubmission` is private and has no external constructor, so external
//! JSON cannot be turned into a `RawAnswers` around the gate:
//!
//! ```compile_fail
//! let submission: toha::protocol::VerifiedSubmission = unimplemented!();
//! let _ = submission.raw;
//! ```
//!
//! The removed `complete` result document no longer compiles:
//!
//! ```compile_fail
//! let _ = toha::protocol::complete_document(unimplemented!(), unimplemented!());
//! ```
use crate::{
    AnswerError, Batch, Completed, EndKind, Ended, EvalError, Id, Interview, Item, Pending,
    Planned, PlannedHook, Prompt, PromptKind, RawAnswer, RawAnswers, Rejections, Template,
    git_target::{GitSetup, PlannedGit},
    staging::{CanonicalTarget, StagedRecord},
};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

/// Target and template metadata included in protocol result documents.
#[derive(Debug, Clone)]
pub struct Context {
    target: String,
    template: String,
    /// The resolved commit of a git template; `None` for a local folder.
    commit: Option<String>,
}
impl Context {
    /// Creates a protocol context from a canonical target and a staged interview record.
    pub fn new(target: &CanonicalTarget, record: &StagedRecord) -> Self {
        Self::for_template(target, &record.template, &record.commit)
    }
    /// Context for a selected template before an interview record has been created.
    pub fn for_template(target: &CanonicalTarget, template: &str, commit: &str) -> Self {
        Self {
            target: target.to_string(),
            template: template.to_owned(),
            commit: Some(commit.to_owned()).filter(|value| !value.is_empty()),
        }
    }
}
fn context_value(context: &Context) -> Value {
    json!({"target": context.target, "template": context.template, "commit": context.commit})
}
/// The shared shell of a result document — `protocol`, `status`, and `context` —
/// that a caller extends with the members of a specific status. The update route
/// uses it to build the `applied`, `planned`, and `already-current` documents
/// with their `record` and `merge` members.
pub fn shell(status: &str, context: &Context) -> Value {
    json!({ "protocol": 1, "status": status, "context": context_value(context) })
}
fn text_rules(prompt: &Prompt) -> Map<String, Value> {
    let mut rules = Map::new();
    if let Some(v) = prompt.constraints.min {
        rules.insert("minLength".into(), json!(v));
    }
    if let Some(v) = prompt.constraints.max {
        rules.insert("maxLength".into(), json!(v));
    }
    if let Some(v) = &prompt.constraints.regex {
        rules.insert("pattern".into(), json!(schema_pattern(v)));
    }
    rules
}
/// `regex` as a JSON Schema `pattern`: ECMA-262 has no `\x{HHHH}` escape, so it
/// becomes the equal `\u{HHHH}`. Everything else stays as the template wrote it.
fn schema_pattern(regex: &str) -> String {
    let mut pattern = String::with_capacity(regex.len());
    let mut chars = regex.chars().peekable();
    while let Some(c) = chars.next() {
        pattern.push(c);
        if c == '\\'
            && let Some(escaped) = chars.next()
        {
            let scalar = escaped == 'x' && chars.peek() == Some(&'{');
            pattern.push(if scalar { 'u' } else { escaped });
        }
    }
    pattern
}
fn prompt_schema(prompt: &Prompt) -> Value {
    let mut property = Map::new();
    property.insert("title".into(), json!(prompt.title));
    if let Some(v) = &prompt.description {
        property.insert("description".into(), json!(v));
    }
    if let Some(v) = &prompt.default {
        property.insert("default".into(), v.to_json());
    }
    if let Some(v) = &prompt.placeholder {
        property.insert("examples".into(), json!([v]));
    }
    let kind = match prompt.kind {
        PromptKind::Text | PromptKind::TextLoop => "text",
        PromptKind::Multiline => "multiline",
        PromptKind::Git => "git",
        PromptKind::Document => "document",
        PromptKind::Confirm => "confirm",
        PromptKind::Select => "select",
        PromptKind::MultiSelect => "multiselect",
    };
    property.insert("x-toha-type".into(), json!(kind));
    match prompt.kind {
        PromptKind::Document => {
            property.insert("type".into(), json!("object"));
            if let Some(document) = &prompt.document {
                property.insert("x-toha-schemas".into(), json!(document.schemas));
                property.insert("x-toha-input".into(), json!(document.input));
            }
        }
        PromptKind::Text | PromptKind::Multiline | PromptKind::Git => {
            property.insert("type".into(), json!("string"));
            property.extend(text_rules(prompt));
            if prompt.kind == PromptKind::Multiline {
                property.insert("x-toha-multiline".into(), json!(true));
            }
        }
        PromptKind::TextLoop => {
            property.insert("type".into(), json!("array"));
            let mut items = text_rules(prompt);
            items.insert("type".into(), json!("string"));
            property.insert("items".into(), Value::Object(items));
            if let Some(v) = prompt.constraints.loop_min {
                property.insert("minItems".into(), json!(v));
            }
            if let Some(v) = prompt.constraints.loop_max {
                property.insert("maxItems".into(), json!(v));
            }
        }
        PromptKind::Confirm => {
            property.insert("type".into(), json!("boolean"));
        }
        PromptKind::Select => {
            property.insert("type".into(), json!("string"));
            property.insert("enum".into(), json!(prompt.options));
        }
        PromptKind::MultiSelect => {
            property.insert("type".into(), json!("array"));
            property.insert(
                "items".into(),
                json!({"type":"string", "enum":prompt.options}),
            );
            property.insert("uniqueItems".into(), json!(true));
            if let Some(v) = prompt.constraints.min {
                property.insert("minItems".into(), json!(v));
            }
            if let Some(v) = prompt.constraints.max {
                property.insert("maxItems".into(), json!(v));
            }
        }
    }
    if !prompt.constraints.required {
        let kind = property.get("type").cloned().unwrap();
        property.insert("type".into(), json!([kind, "null"]));
        // The enum lists only the options; null is accepted beside it.
        if let Some(options) = property.remove("enum") {
            property.insert("anyOf".into(), json!([{"enum": options}, {"type": "null"}]));
        }
    }
    Value::Object(property)
}
/// Builds a `questions` protocol document containing JSON Schema properties and errors for `batch`.
pub fn batch_document(batch: &Batch, context: &Context, errors: Option<&Rejections>) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    let mut messages = Vec::new();
    for item in &batch.items {
        match item {
            Item::Prompt(p) => {
                properties.insert(p.id.to_string(), prompt_schema(p));
                if p.constraints.required {
                    required.push(p.id.to_string());
                }
            }
            Item::Message(v) => messages.push(v.clone()),
        }
    }
    let mut result = json!({"protocol":1, "status":"questions", "context":context_value(context),
        "schema":{"$schema":"https://json-schema.org/draft/2020-12/schema", "type":"object", "properties":properties, "required":required}, "messages":messages});
    if errors.is_some() || !batch.errors.is_empty() {
        let errors = errors.map(Vec::as_slice).unwrap_or_default();
        let mut grouped: Map<String, Value> = Map::new();
        let carried = batch
            .errors
            .iter()
            .filter(|c| !errors.iter().any(|e| e.id == c.id));
        for error in carried.chain(errors) {
            grouped
                .entry(error.id.to_string())
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(json!(error.message));
        }
        result["errors"] = Value::Object(grouped);
    }
    result
}
/// One written target and the action that produced it: `create`, `overwrite`,
/// `inject`, or `update`. The CLI classifies each against the plan and target.
pub struct AppliedFile {
    /// The target-relative path of the written file.
    pub path: String,
    /// The file action name (`create`, `overwrite`, `inject`, or `update`).
    pub action: String,
}
/// One hook that ran during a successful apply: its id when the hook declares
/// one, its exit code, and whether it succeeded. Captured streams never appear
/// here, so a result document carries no hook output bytes.
pub struct AppliedHook {
    /// The optional identifier declared by the hook.
    pub id: Option<String>,
    /// The process exit code returned by the hook, if available.
    pub exit_code: Option<i32>,
    /// Whether the hook exited successfully.
    pub success: bool,
}
impl From<&crate::apply::HookReport> for AppliedHook {
    fn from(hook: &crate::apply::HookReport) -> Self {
        Self {
            id: hook.id.as_ref().map(ToString::to_string),
            exit_code: hook.exit_code,
            success: hook.success,
        }
    }
}
/// The record of a completed apply, built by the CLI from the plan, the written
/// paths, the completed interview's messages, and the hooks that ran. The
/// scripted route serializes it as the `applied` result document.
pub struct ApplyReport {
    /// Files written during the apply.
    pub files: Vec<AppliedFile>,
    /// Messages emitted during the interview and apply.
    pub messages: Vec<String>,
    /// Outcomes of hooks that ran during the apply.
    pub hooks: Vec<AppliedHook>,
    /// What the apply did for the template's `git` question, when reached.
    pub git: Option<GitSetup>,
}
/// The `git` member of an `applied` document.
fn git_setup_value(setup: &GitSetup) -> Value {
    match setup {
        GitSetup::Initialized { branch, remote } => json!({
            "setup": "initialized",
            "branch": branch,
            "remote": remote.as_deref().map(crate::source::without_userinfo),
        }),
        GitSetup::Existing => json!({ "setup": "existing" }),
    }
}
/// The `git` member of a `planned` document: the remote a reached `git`
/// question would add.
fn planned_git_value(planned: &PlannedGit) -> Value {
    json!({ "remote": planned.remote.as_deref().map(crate::source::without_userinfo) })
}
/// The `applied` result document: every written path with its action, the
/// completion messages, the hooks that ran, and the `git` setup when the
/// template's `git` question was reached. Exit 0.
pub fn applied_document(report: &ApplyReport, context: &Context) -> Value {
    let files: Vec<Value> = report
        .files
        .iter()
        .map(|file| json!({"path": file.path, "action": file.action}))
        .collect();
    let hooks: Vec<Value> = report
        .hooks
        .iter()
        .map(|hook| json!({"id": hook.id, "exit_code": hook.exit_code, "success": hook.success}))
        .collect();
    let mut document = json!({"protocol":1, "status":"applied", "context":context_value(context),
        "files":files, "messages":report.messages, "hooks":hooks});
    if let (Some(setup), Some(object)) = (&report.git, document.as_object_mut()) {
        object.insert("git".into(), git_setup_value(setup));
    }
    document
}
/// Whether a planned apply's hooks would run without an extra grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustState {
    /// Hooks are trusted and permitted to run.
    Trusted,
    /// Hooks are not yet trusted and will not run without consent.
    Untrusted,
}
/// One planned hook previewed for a dry run: its rendered argument vector and
/// cwd. A deferred hook shows its `{{ id.field }}` placeholders unrendered.
fn planned_hook_value(planned: &Planned<PlannedHook>) -> Value {
    let (argv, cwd) = match planned {
        Planned::Ready(hook) => (hook.argv(), hook.cwd.as_ref().map(ToString::to_string)),
        Planned::AfterHooks(deferred) => deferred
            .hook_preview()
            .expect("a deferred plan hook previews as a hook"),
    };
    json!({"command": argv, "cwd": cwd.unwrap_or_else(|| ".".into())})
}
/// One planned write: its path, its action (`create`/`overwrite`/`conflict` for
/// a whole-file rule, `inject`/`update` for an edit), and the region key or JSON
/// path an edit governs. The CLI classifies each against the target before any
/// write.
pub struct PlannedPath {
    /// The target-relative path of the planned write.
    pub path: String,
    /// The planned action name for this path.
    pub action: String,
    /// The region key or JSON path owned by an edit rule, if applicable.
    pub owner: Option<String>,
}
/// The `planned` result document: every planned path with its action, the
/// completion messages, the planned hooks, and whether they are trusted. Exit 0,
/// or exit 3 when the hooks are untrusted.
pub fn planned_document(
    files: &[PlannedPath],
    plan: &crate::Plan,
    messages: &[String],
    context: &Context,
    trust: TrustState,
) -> Value {
    let files: Vec<Value> = files
        .iter()
        .map(|file| match &file.owner {
            Some(owner) => json!({"path": file.path, "action": file.action, "owner": owner}),
            None => json!({"path": file.path, "action": file.action}),
        })
        .collect();
    let hooks: Vec<Value> = plan.hooks.iter().map(planned_hook_value).collect();
    let mut document = json!({"protocol":1, "status":"planned", "context":context_value(context),
        "files":files, "messages":messages, "hooks":hooks,
        "trusted": trust == TrustState::Trusted});
    if let (Some(planned), Some(object)) = (&plan.git, document.as_object_mut()) {
        object.insert("git".into(), planned_git_value(planned));
    }
    document
}
/// The kind of a scripted `error` result document. Every route-preparation and
/// document fault maps to exactly one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Invalid CLI arguments or input syntax.
    Input,
    /// The submitted answers JSON document is invalid.
    Document,
    /// The answers document template identity is missing, malformed, or mismatched.
    Identity,
    /// Staged interview state is missing, invalid, or conflicts with the request.
    Staged,
    /// Resolving, fetching, or loading the template source failed.
    Source,
    /// Replaying prior answers or staged submissions failed.
    Replay,
    /// Target file or directory conflicts prevent applying the template.
    Conflict,
    /// Template rendering or injection failed.
    Render,
    /// A template hook failed to run or exited non-zero.
    Hook,
    /// Multiple templates matched and the selection is ambiguous.
    Ambiguous,
    /// A `--like` seed selector could not be honoured (unknown, ambiguous,
    /// wrong-source, absent, or no project). Exit 1.
    Record,
    /// A program the template `requires` is not on `PATH`. Exit 1.
    Requirement,
    /// The `git` question's repository could not be set up: the remote already
    /// has history, or the target could not be inspected or initialized. Exit 1.
    Git,
}
impl ErrorKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Document => "document",
            Self::Identity => "identity",
            Self::Staged => "staged",
            Self::Source => "source",
            Self::Replay => "replay",
            Self::Conflict => "conflict",
            Self::Render => "render",
            Self::Hook => "hook",
            Self::Ambiguous => "ambiguous",
            Self::Record => "record",
            Self::Requirement => "requirement",
            Self::Git => "git",
        }
    }
}
/// A scripted-route failure: its kind, a message, and the commands that finish,
/// discard, or retry the request, when there are any.
pub struct ResultError {
    /// The machine-readable error classification.
    pub kind: ErrorKind,
    /// The human-readable error message.
    pub message: String,
    /// Suggested follow-up commands to recover or continue.
    pub commands: Vec<String>,
}
/// The `error` result document: a `kind`, a `message`, and optional `commands`.
/// `context` is present once the route established a target and template. Exit 1,
/// or exit 5 for an `ambiguous` template.
pub fn error_document(error: &ResultError, context: Option<&Context>) -> Value {
    let mut document = json!({"protocol":1, "status":"error", "kind":error.kind.as_str(),
        "message":error.message});
    if let Some(context) = context {
        document["context"] = context_value(context);
    }
    if !error.commands.is_empty() {
        document["commands"] = json!(error.commands);
    }
    document
}
/// The document for a flow `stop`/`abort`. The only serializer of an end, used
/// by the headless and staged drivers, so their bytes match for identical
/// submissions.
pub fn ended_document(ended: &Ended, context: &Context) -> Value {
    let kind = match ended.kind() {
        EndKind::Stop => "stop",
        EndKind::Abort => "abort",
    };
    let mut document = json!({"protocol":1, "status":"ended", "context":context_value(context),
        "kind":kind, "messages":ended.last_messages});
    if let Some(label) = ended.label() {
        document["label"] = json!(label);
    }
    document
}

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_norway::from_str(include_str!(
        "../docs/specifications/interview-protocol.schema.yml"
    ))
    .expect("embedded protocol schema")
});
/// Errors returned when validating and submitting an answers document.
#[derive(Debug, thiserror::Error)]
pub enum SubmitDocumentError {
    /// The answers document failed JSON, shape, or identity checks.
    #[error(transparent)]
    Document(#[from] AnswersDocumentError),

    /// Evaluating the interview with the submitted answers failed.
    #[error(transparent)]
    Evaluation(#[from] EvalError),
}

/// Errors returned when parsing or verifying an external answers document.
#[derive(Debug, thiserror::Error)]
pub enum AnswersDocumentError {
    /// The input text is not valid JSON.
    #[error("invalid JSON: {message}")]
    Json {
        /// The JSON parser error message.
        message: String,
    },

    /// The JSON value does not match the expected answers envelope shape.
    #[error("invalid answers document: {message}")]
    Shape {
        /// Description of the structural validation error.
        message: String,
    },

    /// The answers document omits the required `template` member.
    #[error("answers document has no template identity")]
    MissingIdentity,

    /// The `template` member is not a non-empty string.
    #[error("answers document template must be a non-empty string")]
    MalformedIdentity,

    /// The declared `template` does not match the expected template.
    #[error("answers template {declared:?} does not match expected template {expected:?}")]
    TemplateMismatch {
        /// The template string declared in the answers document.
        declared: String,
        /// The expected formal template string.
        expected: String,
    },
}

/// Verify an answers envelope before admitting document question values.
pub fn document_answers(
    expected_template: &str,
    text: &str,
) -> Result<RawAnswers, AnswersDocumentError> {
    parse_and_verify(expected_template, text).map(|v| v.raw)
}
/// The parsed envelope, before identity verification. Private, so external JSON
/// never yields a raw answer map without passing the identity gate first.
struct WireAnswersDocument {
    template: String,
    answers: Map<String, Value>,
}
/// A verified submission: the raw answers for the engine and the inner accepted
/// map for storage. Private, has no unchecked constructor, and cannot be turned
/// into `RawAnswers` by a caller.
struct VerifiedSubmission {
    raw: RawAnswers,
    stored: IndexMap<String, Value>,
}

/// Parses one external answers document and verifies its declared identity
/// against `expected_template` by exact string equality, before any answer is
/// evaluated. The declaration is never resolved, trimmed, canonicalized,
/// alias-mapped, fetched, or trust-checked.
fn parse_and_verify(
    expected_template: &str,
    text: &str,
) -> Result<VerifiedSubmission, AnswersDocumentError> {
    let value: Value = serde_json::from_str(text).map_err(|e| AnswersDocumentError::Json {
        message: e.to_string(),
    })?;
    let object = value
        .as_object()
        .ok_or_else(|| AnswersDocumentError::Shape {
            message: "expected a JSON object with \"template\" and \"answers\"".into(),
        })?;
    // No template assertion is a legacy bare answer map; the identity diagnostic
    // shows the required wrapper and the expected formal name.
    let template = match object.get("template") {
        None => return Err(AnswersDocumentError::MissingIdentity),
        Some(Value::String(template)) if template.is_empty() => {
            return Err(AnswersDocumentError::MalformedIdentity);
        }
        Some(Value::String(template)) => template.clone(),
        Some(_) => return Err(AnswersDocumentError::MalformedIdentity),
    };
    // The envelope carries exactly `template` and `answers`.
    if let Some(key) = object
        .keys()
        .find(|key| *key != "template" && *key != "answers")
    {
        return Err(AnswersDocumentError::Shape {
            message: format!(
                "unexpected member {key:?}; an answers document has only \"template\" and \"answers\""
            ),
        });
    }
    let answers = match object.get("answers") {
        None => {
            return Err(AnswersDocumentError::Shape {
                message: "missing \"answers\" object".into(),
            });
        }
        Some(Value::Object(answers)) => answers.clone(),
        Some(_) => {
            return Err(AnswersDocumentError::Shape {
                message: "\"answers\" must be a JSON object keyed by question id".into(),
            });
        }
    };
    if crate::source::has_password(&template) {
        return Err(AnswersDocumentError::Shape {
            message: format!("\"template\": {}", crate::source::PASSWORD_REFUSED),
        });
    }
    let wire = WireAnswersDocument { template, answers };
    // Exact string equality: a mismatch wins over every nested question or value
    // fault, and reaches no answer evaluation.
    if wire.template != expected_template {
        return Err(AnswersDocumentError::TemplateMismatch {
            declared: wire.template,
            expected: expected_template.to_string(),
        });
    }
    let mut raw = RawAnswers::new();
    let mut stored = IndexMap::new();
    for (key, value) in wire.answers {
        let id = Id::parse(&key).map_err(|message| AnswersDocumentError::Shape { message })?;
        raw.insert(id, RawAnswer(value.clone()));
        stored.insert(key, value);
    }
    Ok(VerifiedSubmission { raw, stored })
}

/// The outcome of `answer_document_once`: the interview advanced by one accepted
/// document, or the same batch with the rejections of a refused document.
#[allow(clippy::large_enum_variant)]
pub enum DocumentStep<'a> {
    /// The submission was accepted and the interview advanced.
    Accepted {
        /// The next interview state.
        interview: Interview<'a>,
        /// The accepted answer map to persist in the staged record.
        submission: IndexMap<String, Value>,
    },
    /// The submission was rejected and the same batch remains pending.
    Rejected {
        /// The pending batch returned for another attempt.
        pending: Box<Pending<'a>>,
        /// Per-question validation rejections.
        rejections: Rejections,
    },
}

/// `continue PATH FILE`: verifies the document identity, then submits it as one
/// step (`Pending::answer` at most once). On acceptance it returns the advanced
/// interview and the inner accepted map to store; on rejection it returns the
/// same batch and the rejections and nothing is stored.
pub fn answer_document_once<'a>(
    expected_template: &str,
    pending: Pending<'a>,
    text: &str,
) -> Result<DocumentStep<'a>, SubmitDocumentError> {
    let verified = parse_and_verify(expected_template, text)?;
    match pending.answer(verified.raw) {
        Ok(interview) => Ok(DocumentStep::Accepted {
            interview,
            submission: verified.stored,
        }),
        Err(AnswerError::Rejected {
            pending,
            rejections,
        }) => Ok(DocumentStep::Rejected {
            pending: Box::new(pending),
            rejections,
        }),
        Err(AnswerError::Eval(error)) => Err(SubmitDocumentError::Evaluation(error)),
    }
}

/// Verify an answers envelope's identity against `expected_template` and return
/// its raw answer map. The update route uses this to read override answers and to
/// enforce that an update document names the base application's template: the same
/// exact-string identity check the scripted route applies, before any evaluation.
pub fn verify_answers(
    expected_template: &str,
    text: &str,
) -> Result<RawAnswers, AnswersDocumentError> {
    parse_and_verify(expected_template, text).map(|verified| verified.raw)
}

/// The scripted route: verifies the document identity, then drives the existing
/// multi-batch headless walk. The whole document is one submission; later batches
/// take their defaults.
pub fn answer_document_headless<'a>(
    expected_template: &str,
    template: &'a Template,
    interview: Interview<'a>,
    text: &str,
) -> Result<Headless<'a>, SubmitDocumentError> {
    let verified = parse_and_verify(expected_template, text)?;
    Ok(answer_headless(template, interview, verified.raw)?)
}
/// Returns the embedded interview protocol JSON Schema.
pub fn protocol_schema() -> &'static Value {
    &SCHEMA
}

/// Outcome of driving an interview headlessly with a single answers document.
#[allow(clippy::large_enum_variant)]
pub enum Headless<'a> {
    /// The interview finished and produced completed outputs.
    Completed {
        /// The completed interview outputs.
        completed: Completed,
        /// The answer batches accepted along the way.
        accepted: Vec<IndexMap<String, Value>>,
    },
    /// The interview stopped at a batch that rejected or lacked required answers.
    Pending {
        /// The pending batch requiring further input.
        pending: Box<Pending<'a>>,
        /// Validation rejections from the pending batch.
        rejections: Rejections,
        /// Answer batches accepted prior to the pending batch.
        accepted: Vec<IndexMap<String, Value>>,
    },
    /// A flow `stop`/`abort` ended the interview.
    Ended {
        /// Details of the flow `stop` or `abort` step that ended the interview.
        ended: Ended,
        /// Answer batches accepted before the interview ended.
        accepted: Vec<IndexMap<String, Value>>,
    },
}
/// Drives an interview through one or more batches using a single raw answers map.
pub fn answer_headless<'a>(
    template: &Template,
    mut interview: Interview<'a>,
    document: RawAnswers,
) -> Result<Headless<'a>, EvalError> {
    let mut accepted = Vec::new();
    // The whole document is one submission, as through `continue`: answers
    // for later questions are validated and held, then applied when their
    // questions are reached. Later batches take their defaults.
    let mut remaining = document;
    loop {
        let pending = match interview {
            Interview::Asking(pending) => pending,
            Interview::Complete(mut completed) => {
                // Only an interview complete before any submission leaves answers.
                if let Some(id) = remaining.keys().find(|id| !template.has_question_id(id)) {
                    return Err(EvalError {
                        id: id.clone(),
                        field: "answer",
                        message: "is not a question in this template".into(),
                        expression: None,
                        config_key: None,
                    });
                }
                // An interview complete before any submission skipped each of
                // its questions, so none of these answers is used.
                completed.warn_unused(&remaining);
                return Ok(Headless::Completed {
                    completed,
                    accepted,
                });
            }
            // A flow stop/abort ended the interview; any remaining answers are
            // unused. The driver removes the staged record on `Abort`.
            Interview::Ended(ended) => return Ok(Headless::Ended { ended, accepted }),
        };
        let submission = std::mem::take(&mut remaining);
        let raw: IndexMap<String, Value> = submission
            .iter()
            .map(|(id, value)| (id.to_string(), value.0.clone()))
            .collect();
        match pending.answer(submission) {
            Ok(next) => {
                accepted.push(raw);
                interview = next;
            }
            Err(AnswerError::Rejected {
                pending,
                rejections,
            }) => {
                return Ok(Headless::Pending {
                    pending: Box::new(pending),
                    rejections,
                    accepted,
                });
            }
            Err(AnswerError::Eval(error)) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::schema_pattern;

    #[test]
    fn a_schema_pattern_uses_ecma_scalar_escapes() {
        for (regex, pattern) in [
            (r"^[^\n\x{2028}\x{2029}]+$", r"^[^\n\u{2028}\u{2029}]+$"),
            (r"\x{1F600}", r"\u{1F600}"),
            (r"\x7F\u{2028}\d{2}", r"\x7F\u{2028}\d{2}"),
            // An escaped backslash before a literal `x{4}` is not an escape.
            (r"\\x{4}", r"\\x{4}"),
            (r"\\\x{4F}", r"\\\u{4F}"),
            ("^é+$", "^é+$"),
        ] {
            assert_eq!(schema_pattern(regex), pattern);
        }
    }
}
