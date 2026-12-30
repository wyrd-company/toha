// ---
// relationships:
//   implements: architecture
// ---
//! Interactive template interview state machine, answer validation, and default resolution.
use crate::{
    config::{ConfigEntry, DefaultSource, PresetName},
    context::InvocationContext,
    jinja::{Expr, Typed, context_from_answers, is_global},
    template::{FlowAction, Id, Node, Question, QuestionKind, SkipScope, Template},
};
use indexmap::IndexMap;
use serde_json::Value;
use std::{collections::HashSet, fmt};

/// Typed answer recorded for an interview question or computed node.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Single string answer (`text`, `multiline`, `git`, `select`).
    Text(String),
    /// Boolean answer (`confirm`).
    Bool(bool),
    /// List of string answers (`multiselect`, `loop`).
    List(Vec<String>),
    /// Empty or skipped answer with no value.
    None,
    /// Arbitrary JSON value (`document` or `computed`).
    Value(Value),
}
impl Answer {
    /// Converts this answer into its corresponding `serde_json::Value`.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Text(v) => Value::String(v.clone()),
            Self::Bool(v) => Value::Bool(*v),
            Self::List(v) => serde_json::json!(v),
            Self::None => Value::Null,
            Self::Value(v) => v.clone(),
        }
    }
}
/// Ordered map from question or computed node identifiers to their resolved `Answer`.
pub type Answers = IndexMap<Id, Answer>;
/// Unvalidated JSON answer value submitted by a caller or loaded from a record.
#[derive(Debug, Clone)]
pub struct RawAnswer(
    /// Underlying JSON value before kind validation and formatting.
    pub Value,
);
/// Ordered map from question identifiers to unvalidated `RawAnswer` values.
pub type RawAnswers = IndexMap<Id, RawAnswer>;
/// Initial timestamp, default answers, and invocation context used to start an interview.
#[derive(Debug, Clone)]
pub struct Seed {
    /// Current timestamp exposed to template expressions during the interview.
    pub now: jiff::ZonedDateTime,
    /// Pre-populated default raw answers keyed by question identifier.
    pub defaults: IndexMap<Id, RawAnswer>,
    /// Host and environment metadata projected into template rendering contexts.
    pub context: InvocationContext,
}
#[derive(Debug, Clone)]
struct InterviewSeed {
    now: jiff::ZonedDateTime,
    defaults: IndexMap<Id, DefaultBankEntry>,
    part_selection: crate::parts::Selection,
    /// The invocation context, or `None` for the pre-context legacy projection
    /// route used by [`Resolution::start`], which projects none of the reserved
    /// names.
    context: Option<InvocationContext>,
    /// A historical merge-base render's saved skipped answers. Read only at the
    /// skip branch, ahead of the default bank; empty for every other render.
    historical: IndexMap<Id, Value>,
    /// Which bank values an update took from the record or from the caller,
    /// so a value that does not fit its question names its real source. An id
    /// not listed keeps the generic configured-default attribution.
    sources: IndexMap<Id, BankSource>,
}
/// Where an update's default bank value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BankSource {
    /// The answer the replaced application recorded.
    Recorded,
    /// A recorded answer in a run that asks again when it no longer fits a
    /// question it reaches, instead of failing the update.
    RecordedOrAsk,
    /// An answer the caller supplied to the update.
    Supplied,
}
#[derive(Debug, Clone)]
enum DefaultBankEntry {
    Seed(RawAnswer),
    Configured(ResolvedDefault),
    /// A default sourced from an application's recorded answers (the generate axis's
    /// `--like`). Carries the application target as provenance so a prompt or a
    /// rejection can name where the default came from. Precedence is resolved
    /// before the bank is built, so an `Application` entry and a `Configured` entry
    /// never coexist for one id: the bank still holds exactly one occupant per id.
    Application {
        raw: RawAnswer,
        from: String,
    },
}
/// An application-sourced seed for [`Resolution::start_with_seed`]: the folded
/// defaults (one raw answer per id) and the application target they came from. Built at
/// the CLI-side boundary from a selected application; the engine never sees a
/// `Application`, a `Project`, or any gitoxide type.
#[derive(Debug, Clone)]
pub struct ApplicationSeed {
    /// Folded raw answers keyed by question identifier.
    pub defaults: IndexMap<Id, RawAnswer>,
    /// The application target, for prompt and rejection provenance and the result docs.
    pub from: String,
}
/// Current state of an interview walk.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Interview<'a> {
    /// Waiting on answers for the next batch of prompts.
    Asking(Pending<'a>),
    /// Finished walking all nodes and ready for planning or apply.
    Complete(Completed),
    /// A flow `stop` or `abort` ended the interview. No `Completed` exists, so
    /// there is no API path to a plan or apply.
    Ended(Ended),
}
/// How a completed interview's plan step is treated. A `dry-run` flow action
/// rides here as [`Disposition::DryRun`]; re-derived on every walk, never
/// persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Disposition {
    /// Apply changes normally after planning.
    #[default]
    Proceed,
    /// Suppress apply and execute planning only.
    DryRun,
}
/// How a flow terminated the interview. Both write no files and run no hooks;
/// `Abort` additionally asks the driver to remove the staged record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndKind {
    /// End the interview without writing files or running hooks.
    Stop,
    /// End the interview and ask the driver to remove the target's staged record.
    Abort,
}
/// The routing outcome of a completed interview. Stop/abort are not here — they
/// are [`Interview::Ended`], handled before any [`Completed`] exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Proceed to planning, applying changes only when `apply` is true.
    Plan {
        /// Whether the planned changes should be applied.
        apply: bool,
    },
}
/// A stop or abort. Carries only what a driver prints; nothing a plan consumes.
#[derive(Debug, Clone)]
pub struct Ended {
    /// `Abort` instructs the driver to remove the target's staged record.
    pub kind: EndKind,
    /// Every message reached, in interview order.
    pub messages: Vec<String>,
    /// The messages reached by the step that ended the interview.
    pub last_messages: Vec<String>,
    /// The diagnostic label of the flow node that ended the interview.
    pub label: Option<String>,
}
impl Ended {
    /// Returns whether the interview ended with `Stop` or `Abort`.
    pub fn kind(&self) -> EndKind {
        self.kind
    }
    /// Returns all messages reached before the interview ended.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }
    /// Returns the optional diagnostic label of the terminating flow node.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
}
/// Active interview state waiting on the user or caller to answer a batch of prompts.
#[derive(Debug)]
pub struct Pending<'a> {
    template: &'a Template,
    seed: InterviewSeed,
    answers: Answers,
    accepted_raw: IndexMap<Id, RawAnswer>,
    held: RawAnswers,
    skipped: Skipped,
    messages: Vec<String>,
    hooks: Vec<RenderedHook>,
    visited: HashSet<String>,
    batch: Batch,
}
/// Completed interview holding final answers, rendered hooks, messages, and disposition.
#[derive(Debug)]
pub struct Completed {
    /// Final resolved answers keyed by question or computed node identifier.
    pub answers: Answers,
    /// The accepted EFFECTIVE RAW value per id BEFORE formatting — the submitted
    /// raw for an answered id, or the pre-format default (incl. an application seed)
    /// for a defaulted id. An internal in-process readback seam; not serialized.
    accepted_raw: IndexMap<Id, RawAnswer>,
    /// Every message reached, in interview order.
    pub messages: Vec<String>,
    /// The messages reached by the step that completed the interview.
    pub last_messages: Vec<String>,
    /// Interview hooks rendered and queued for execution during apply.
    pub hooks: Vec<RenderedHook>,
    /// Timestamp carried from the interview `Seed`.
    pub now: jiff::ZonedDateTime,
    /// Whether a flow `dry-run` fired; re-derived each walk, never persisted.
    pub disposition: Disposition,
    /// The immutable invocation context carried from the seed, or `None` for a
    /// context-free start (`Resolution::start`).
    context: Option<InvocationContext>,
    skipped: Skipped,
    step_start: usize,
    /// The warning for a `git` answer whose URL carries a user name outside
    /// SSH, also among `messages`; `None` otherwise.
    git_warning: Option<String>,
}
/// The questions skipped by a `when`, in interview order.
type Skipped = IndexMap<Id, Skip>;
/// One skipped question.
#[derive(Clone)]
struct Skip {
    /// The number of messages reached before it was skipped.
    position: usize,
    /// The raw value the default bank supplied (a recorded, configured or
    /// seeded answer), or `None` when the template's own default or the empty
    /// answer settled it.
    banked: Option<Value>,
}
/// The banked value stays out of diagnostics.
impl fmt::Debug for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Skip")
            .field("position", &self.position)
            .field("banked", &self.banked.is_some())
            .finish()
    }
}
impl Completed {
    /// The accepted effective raw values (pre-format) per id, including the
    /// application-seeded defaults the interview applied.
    pub fn accepted_raw(&self) -> &IndexMap<Id, RawAnswer> {
        &self.accepted_raw
    }
    /// Returns whether a flow `dry-run` disposition is active for this interview.
    pub fn disposition(&self) -> Disposition {
        self.disposition
    }
    /// The immutable invocation context this interview carried, or `None` for a
    /// context-free start.
    pub fn context(&self) -> Option<&InvocationContext> {
        self.context.as_ref()
    }
    /// The one policy seam: how a completed interview's plan step is treated.
    pub fn step(&self) -> Step {
        match self.disposition {
            Disposition::Proceed => Step::Plan { apply: true },
            Disposition::DryRun => Step::Plan { apply: false },
        }
    }
    /// Whether the question `id` was skipped, by its own `when`, an enclosing
    /// group's, or a flow skip.
    pub fn was_skipped(&self, id: &Id) -> bool {
        self.skipped.contains_key(id)
    }
    /// The warning for a `git` answer whose URL carries a user name outside
    /// SSH, which can be a token, in the accepted answer that the applied record
    /// keeps or in the formatted answer that renders. It names the question,
    /// never the URL, and is also among `messages`. A command shows it before
    /// it writes the project.
    pub fn git_user_name_warning(&self) -> Option<&str> {
        self.git_warning.as_deref()
    }
    /// The skipped questions whose value the default bank supplied, with the
    /// raw value taken. A template-authored default is not among them: a
    /// historical render recomputes it from the pinned template.
    pub(crate) fn banked_skips(&self) -> impl Iterator<Item = (&Id, &Value)> {
        self.skipped
            .iter()
            .filter_map(|(id, skip)| skip.banked.as_ref().map(|raw| (id, raw)))
    }
    /// Adds the warning for each answer in `unused` whose question was
    /// skipped, at the position the question was skipped.
    pub(crate) fn warn_unused(&mut self, unused: &RawAnswers) {
        let mut added = 0;
        for (id, skip) in &self.skipped {
            if unused.contains_key(id) {
                self.messages
                    .insert(skip.position + added, skipped_warning(id));
                added += 1;
            }
        }
        self.last_messages = self.messages[self.step_start..].to_vec();
    }
}
/// The warning for an answer to `id` that is not used because its question
/// is skipped.
pub fn skipped_warning(id: &Id) -> String {
    format!("warning: answer for \"{id}\" was not used: the question was skipped")
}
/// Interview hook with its command, working directory, and capture settings rendered.
#[derive(Debug, Clone)]
pub struct RenderedHook {
    /// Rendered command or script invocation to execute.
    pub program: RenderedProgram,
    /// Optional rendered working directory for the hook process.
    pub cwd: Option<String>,
    /// Opt-in result identity, carried from the hook node so the plan and apply
    /// can record this hook's result. `None` for a hook exactly as before.
    pub id: Option<crate::template::Id>,
    /// Streams piped to Toha so later surfaces can read the hook output.
    pub capture: crate::template::Capture,
    /// Whether a nonzero exit status is tolerated instead of failing apply.
    pub allow_failure: bool,
    /// Whether captured standard output is parsed as JSON.
    pub parse_json: bool,
    /// Optional identifier receiving execution metadata when `parse_json` is enabled.
    pub status_id: Option<crate::template::Id>,
}
/// Rendered command invocation for a `RenderedHook`.
#[derive(Debug, Clone)]
pub enum RenderedProgram {
    /// Direct command and rendered argument strings.
    Run(Vec<String>),
    /// Template-confined script path with rendered argument strings.
    Script {
        /// Root-relative path to the executable script.
        path: std::path::PathBuf,
        /// Rendered argument strings passed to the script.
        args: Vec<String>,
    },
}
/// A fault in the template expression `source` of a hook's `field`.
#[derive(Debug)]
pub(crate) struct HookFault {
    pub field: &'static str,
    pub source: String,
    pub message: String,
}
fn render_hook(
    hook: &crate::template::HookNode,
    ctx: &impl serde::Serialize,
) -> Result<RenderedHook, HookFault> {
    use crate::template::HookProgram;
    let render = |field: &'static str| {
        move |t: &crate::jinja::Tmpl| {
            t.render(ctx).map_err(|e| HookFault {
                field,
                source: t.source().into(),
                message: e.to_string(),
            })
        }
    };
    let program = match &hook.command.program {
        HookProgram::Run(args) => {
            RenderedProgram::Run(args.iter().map(render("run")).collect::<Result<_, _>>()?)
        }
        HookProgram::Script { path, args } => RenderedProgram::Script {
            path: path.clone(),
            args: args.iter().map(render("args")).collect::<Result<_, _>>()?,
        },
    };
    Ok(RenderedHook {
        program,
        cwd: hook.command.cwd.as_ref().map(render("cwd")).transpose()?,
        id: hook.id.clone(),
        capture: hook.capture,
        allow_failure: hook.allow_failure,
        parse_json: hook.parse_json,
        status_id: hook.status_id.clone(),
    })
}
/// Renders a hook once, or once per item of its `each`.
pub(crate) fn render_hooks(
    hook: &crate::template::HookNode,
    ctx: &std::collections::BTreeMap<String, Value>,
) -> Result<Vec<RenderedHook>, HookFault> {
    match &hook.each {
        None => Ok(vec![render_hook(hook, ctx)?]),
        Some(each) => each
            .contexts(ctx)
            .map_err(|message| HookFault {
                field: "each",
                source: each.expr.source().into(),
                message,
            })?
            .iter()
            .map(|local| render_hook(hook, local))
            .collect(),
    }
}
/// Next batch of prompts and messages produced by advancing an interview.
#[derive(Debug, Default)]
pub struct Batch {
    /// Ordered prompts and messages ready for display or answering.
    pub items: Vec<Item>,
    /// Recoverable errors for configured defaults and for answers held from an
    /// earlier document that failed validation when their question was reached.
    pub errors: Rejections,
    default_sources: IndexMap<Id, PreparedDefaultSource>,
}
// Keep the public prompt variant inline; document metadata adds one pointer.
/// Single element in a `Batch`, either an interactive prompt or a message.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Item {
    /// Question ready to be answered.
    Prompt(Prompt),
    /// Informational message emitted at this point in the interview.
    Message(String),
}
/// Rendered prompt ready for presentation to a user or caller.
#[derive(Debug)]
pub struct Prompt {
    /// Identifier of the question being asked.
    pub id: Id,
    /// Input type of the question.
    pub kind: PromptKind,
    /// Rendered prompt title.
    pub title: String,
    /// Optional rendered description text.
    pub description: Option<String>,
    /// Optional rendered placeholder text.
    pub placeholder: Option<String>,
    /// Optional pre-populated default answer.
    pub default: Option<Answer>,
    /// Rendered selectable options for `Select` and `MultiSelect` prompts.
    pub options: Vec<String>,
    /// Rendered validation constraints for the answer.
    pub constraints: Constraints,
    /// Schema and file metadata for `Document` prompts.
    pub document: Option<Box<DocumentPrompt>>,
}
/// Schema and input file metadata for a document prompt.
#[derive(Debug, Clone)]
pub struct DocumentPrompt {
    /// Optional target directory against which `input` is resolved.
    pub target: Option<std::path::PathBuf>,
    /// Schema identifiers validating the document answer.
    pub schemas: Vec<String>,
    /// Relative default-file path for the document question.
    pub input: std::path::PathBuf,
}
#[derive(Debug)]
struct PreparedPrompt {
    prompt: Prompt,
    default_source: Option<PreparedDefaultSource>,
    configured_rejection: Option<Rejection>,
}
#[derive(Debug, Clone)]
struct PreparedDefault {
    answer: Answer,
    source: PreparedDefaultSource,
}
#[derive(Debug, Clone)]
enum PreparedDefaultSource {
    Template {
        expression: Option<String>,
    },
    Configured(ConfiguredDefaultOrigin),
    Seed,
    /// An application-seeded default, naming the application it came from.
    Application {
        from: String,
    },
}
/// Input type of a rendered `Prompt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// JSON object validated against schemas.
    Document,
    /// Single-line text input.
    Text,
    /// Multi-line text input.
    Multiline,
    /// A one-line remote URL for the target repository; answered as text.
    Git,
    /// Boolean yes/no confirmation.
    Confirm,
    /// Single-choice selection from options.
    Select,
    /// Multi-choice selection from options.
    MultiSelect,
    /// Repeated single-line text entries forming a list.
    TextLoop,
}
/// Evaluated validation bounds attached to a `Prompt`.
#[derive(Debug, Default)]
pub struct Constraints {
    /// Whether an answer must be provided and non-empty.
    pub required: bool,
    /// Minimum character length (or minimum item count for multiselect).
    pub min: Option<u32>,
    /// Maximum character length (or maximum item count for multiselect).
    pub max: Option<u32>,
    /// Regular expression pattern string that text answers must match.
    pub regex: Option<String>,
    /// Minimum number of items for a `TextLoop` prompt.
    pub loop_min: Option<u32>,
    /// Maximum number of items for a `TextLoop` prompt.
    pub loop_max: Option<u32>,
}
/// Validation or state rejection for a single question answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    /// Identifier of the question whose answer was rejected.
    pub id: Id,
    /// Human-readable reason the answer was rejected.
    pub message: String,
    /// Classification of why the answer was rejected.
    pub kind: RejectionKind,
}
/// Why an answer is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionKind {
    /// The answer fails a constraint of its question.
    Invalid,
    /// The question already has a different answer. A driver adds how to
    /// change it.
    Answered,
}
/// Collection of answer rejections.
pub type Rejections = Vec<Rejection>;
/// A failure to evaluate the interview. When `expression` is set, the fault
/// is in that template expression at `id`.`field`. When `field` is
/// [`CONFIGURED_DEFAULT`], the fault is in the configured default of `id`.
#[derive(Debug)]
pub struct EvalError {
    /// Identifier of the node or question where evaluation failed.
    pub id: Id,
    /// Field name or attribution constant identifying the failing expression or source.
    pub field: &'static str,
    /// Error message describing the evaluation failure.
    pub message: String,
    /// Optional template expression source string that failed.
    pub expression: Option<String>,
    /// Optional configuration key provenance when a configured default failed.
    pub config_key: Option<String>,
}
/// The `field` of an [`EvalError`] in a configured default.
pub const CONFIGURED_DEFAULT: &str = "configured default";
/// The `field` of an [`EvalError`] in an answer the applied record holds: a
/// recorded answer an update offers, or a saved skipped answer a merge base
/// restores.
pub const RECORDED_ANSWER: &str = "recorded answer";
/// The `field` of an [`EvalError`] in an answer the caller supplied to an
/// update, which the update offers ahead of the recorded one.
pub const SUPPLIED_ANSWER: &str = "supplied answer";
/// Generic attribution retained after the flat configured value enters the engine.
fn configured_default_source(id: &Id) -> String {
    format!("configured default for question \"{id}\"")
}
impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field == CONFIGURED_DEFAULT {
            let key = self
                .config_key
                .clone()
                .unwrap_or_else(|| configured_default_source(&self.id));
            return write!(f, "{key}: {}", self.message);
        }
        if self.field == RECORDED_ANSWER || self.field == SUPPLIED_ANSWER {
            return write!(
                f,
                "{} for question \"{}\": {}",
                self.field, self.id, self.message
            );
        }
        match (&self.expression, self.field) {
            (Some(source), _) => write!(
                f,
                "template error in {}.{} `{}`: {}",
                self.id, self.field, source, self.message
            ),
            (None, "default") => {
                write!(f, "template error in {}.default: {}", self.id, self.message)
            }
            (None, _) => write!(f, "{}.{}: {}", self.id, self.field, self.message),
        }
    }
}
impl std::error::Error for EvalError {}
/// Error returned when submitting answers to a `Pending` interview fails.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum AnswerError<'a> {
    /// One or more submitted answers were rejected; returns the unchanged `Pending` state.
    Rejected {
        /// Unchanged pending interview state ready to retry.
        pending: Pending<'a>,
        /// Individual answer rejections explaining what failed.
        rejections: Rejections,
    },
    /// Template expression or default evaluation failed while advancing the interview.
    Eval(EvalError),
}
impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.id, self.message)
    }
}
fn eval_error(id: &Id, field: &'static str, error: impl ToString) -> EvalError {
    EvalError {
        id: id.clone(),
        field,
        message: error.to_string(),
        expression: None,
        config_key: None,
    }
}
/// A fault in the template expression `source` at `id`.`field`.
fn fault(id: &Id, field: &'static str, source: Option<&str>, error: impl ToString) -> EvalError {
    EvalError {
        expression: source.map(str::to_owned),
        ..eval_error(id, field, error)
    }
}
fn context(
    template: &Template,
    answers: &Answers,
    seed: &InterviewSeed,
) -> std::collections::BTreeMap<String, Value> {
    let mut values = context_from_answers(answers, &template.data, &seed.now);
    // The single context builder: a current invocation projects the seventeen
    // reserved names; a legacy or context-free invocation projects none.
    // Readiness, interview rendering, and planning all build the context here.
    if let Some(context) = &seed.context {
        context.project(&mut values);
        context.project_versions(template, &mut values);
    }
    values
}
fn has_refs(refs: &HashSet<String>, answers: &Answers, template: &Template) -> bool {
    refs.iter().all(|r| {
        template.data.keys().any(|id| id.as_str() == r)
            || answers.keys().any(|id| id.as_str() == r)
            || is_global(r)
            || template.provides(r)
    })
}
fn typed_ready<T: Clone + serde::de::DeserializeOwned>(
    v: &Typed<T>,
    a: &Answers,
    t: &Template,
) -> bool {
    has_refs(&v.references(), a, t)
}
fn tmpl_ready(v: &crate::jinja::Tmpl, a: &Answers, t: &Template) -> bool {
    has_refs(v.references(), a, t)
}
fn expr_ready(v: &Expr, a: &Answers, t: &Template) -> bool {
    has_refs(v.references(), a, t)
}
fn hook_ready(h: &crate::template::HookNode, a: &Answers, t: &Template) -> bool {
    use crate::template::HookProgram;
    let binding = h.each.as_ref().map(|e| e.binding.as_str());
    let ready = |v: &crate::jinja::Tmpl| {
        v.references()
            .iter()
            .filter(|name| Some(name.as_str()) != binding)
            .all(|name| has_refs(&HashSet::from([name.clone()]), a, t))
    };
    h.each.as_ref().is_none_or(|e| expr_ready(&e.expr, a, t))
        && h.command.cwd.as_ref().is_none_or(ready)
        && match &h.command.program {
            HookProgram::Run(v) => v.iter().all(ready),
            HookProgram::Script { args, .. } => args.iter().all(ready),
        }
}
fn question_ready(q: &Question, a: &Answers, t: &Template, seed: &InterviewSeed) -> bool {
    let base = tmpl_ready(&q.prompt, a, t)
        && q.description.as_ref().is_none_or(|v| tmpl_ready(v, a, t))
        && q.placeholder.as_ref().is_none_or(|v| tmpl_ready(v, a, t))
        && typed_ready(&q.required, a, t)
        && q.when.as_ref().is_none_or(|v| expr_ready(v, a, t))
        && q.validate.min.as_ref().is_none_or(|v| typed_ready(v, a, t))
        && q.validate.max.as_ref().is_none_or(|v| typed_ready(v, a, t))
        && q.format.as_ref().is_none_or(|v| {
            v.references()
                .iter()
                .filter(|name| name.as_str() != "value")
                .all(|name| has_refs(&HashSet::from([name.clone()]), a, t))
        });
    if !base {
        return false;
    }
    let override_default = seed.defaults.contains_key(&q.id);
    match &q.kind {
        QuestionKind::Document { .. } => true,
        QuestionKind::Text { default }
        | QuestionKind::Multiline { default }
        | QuestionKind::Git { default } => {
            override_default || default.as_ref().is_none_or(|v| tmpl_ready(v, a, t))
        }
        QuestionKind::Confirm { default } => {
            override_default || default.as_ref().is_none_or(|v| typed_ready(v, a, t))
        }
        QuestionKind::Select { options, default } => {
            typed_ready(options, a, t)
                && (override_default || default.as_ref().is_none_or(|v| tmpl_ready(v, a, t)))
        }
        QuestionKind::MultiSelect { options, default } => {
            typed_ready(options, a, t)
                && (override_default || default.as_ref().is_none_or(|v| typed_ready(v, a, t)))
        }
        QuestionKind::TextLoop { default, min, max } => {
            (override_default || default.as_ref().is_none_or(|v| typed_ready(v, a, t)))
                && min.as_ref().is_none_or(|v| typed_ready(v, a, t))
                && max.as_ref().is_none_or(|v| typed_ready(v, a, t))
        }
    }
}
fn eval_typed<T: Clone + serde::de::DeserializeOwned>(
    v: &Typed<T>,
    ctx: &impl serde::Serialize,
    id: &Id,
    field: &'static str,
) -> Result<T, EvalError> {
    v.eval(ctx).map_err(|e| fault(id, field, v.source(), e))
}
fn default_ready(q: &Question, a: &Answers, t: &Template, seed: &InterviewSeed) -> bool {
    if seed.defaults.contains_key(&q.id) {
        return true;
    }
    match &q.kind {
        QuestionKind::Document { .. } => true,
        QuestionKind::Text { default }
        | QuestionKind::Multiline { default }
        | QuestionKind::Git { default }
        | QuestionKind::Select { default, .. } => {
            default.as_ref().is_none_or(|v| tmpl_ready(v, a, t))
        }
        QuestionKind::Confirm { default } => default.as_ref().is_none_or(|v| typed_ready(v, a, t)),
        QuestionKind::MultiSelect { default, .. } | QuestionKind::TextLoop { default, .. } => {
            default.as_ref().is_none_or(|v| typed_ready(v, a, t))
        }
    }
}
/// A saved skipped answer with answer semantics: an explicit null is the
/// empty answer, any other value parses as the question's kind.
fn raw_default(id: &Id, kind: PromptKind, raw: Value) -> Result<Answer, EvalError> {
    if raw.is_null() {
        Ok(empty_answer(kind))
    } else {
        parse_kind(id, kind, raw)
    }
    .map_err(|e| bank_error(id, kind, Some(BankSource::Recorded), e.message))
}
/// A bank value that does not fit its question, attributed to its source and
/// naming the expected answer; the value itself is never shown.
fn bank_error(id: &Id, kind: PromptKind, source: Option<BankSource>, message: String) -> EvalError {
    match source {
        None => eval_error(id, CONFIGURED_DEFAULT, message),
        Some(source) => eval_error(
            id,
            match source {
                BankSource::Recorded | BankSource::RecordedOrAsk => RECORDED_ANSWER,
                BankSource::Supplied => SUPPLIED_ANSWER,
            },
            format!("{message} for a {} question", kind_name(kind)),
        ),
    }
}
/// The template `type` a question kind is declared with.
fn kind_name(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::Document => "document",
        PromptKind::Text => "text",
        PromptKind::Multiline => "multiline",
        PromptKind::Git => "git",
        PromptKind::Confirm => "confirm",
        PromptKind::Select => "select",
        PromptKind::MultiSelect => "multiselect",
        PromptKind::TextLoop => "looped text",
    }
}
/// The raw value the default bank supplies to a skipped `q`, in the same
/// precedence as [`render_default`]: none for a document question or for a
/// part question with a base selection.
fn banked_raw(q: &Question, seed: &InterviewSeed) -> Option<Value> {
    if matches!(q.kind, QuestionKind::Document { .. })
        || (q.parts && seed.part_selection.base.is_some())
    {
        return None;
    }
    seed.defaults.get(&q.id).map(|entry| match entry {
        DefaultBankEntry::Seed(raw) | DefaultBankEntry::Application { raw, .. } => raw.0.clone(),
        DefaultBankEntry::Configured(value) => value.raw.0.clone(),
    })
}
fn render_default(
    q: &Question,
    t: &Template,
    a: &Answers,
    seed: &InterviewSeed,
) -> Result<Option<PreparedDefault>, EvalError> {
    let id = &q.id;
    if matches!(q.kind, QuestionKind::Document { .. }) {
        return Ok(None);
    }
    let kind = prompt_kind(q);
    if q.parts
        && let Some(parts) = &seed.part_selection.base
    {
        return Ok(Some(PreparedDefault {
            answer: Answer::List(parts.clone()),
            source: PreparedDefaultSource::Seed,
        }));
    }
    if let Some(entry) = seed.defaults.get(id) {
        let (raw, source) = match entry {
            DefaultBankEntry::Seed(raw) => (raw, PreparedDefaultSource::Seed),
            DefaultBankEntry::Configured(value) => (
                &value.raw,
                PreparedDefaultSource::Configured(value.origin.clone()),
            ),
            DefaultBankEntry::Application { raw, from } => (
                raw,
                PreparedDefaultSource::Application { from: from.clone() },
            ),
        };
        // Raw replay values use answer semantics: explicit null is the empty
        // answer, not a configured/template default or a fallback to one.
        let answer = if raw.0.is_null() && matches!(source, PreparedDefaultSource::Seed) {
            Ok(empty_answer(kind))
        } else {
            parse_kind(id, kind, raw.0.clone())
        };
        return answer
            .map(|answer| Some(PreparedDefault { answer, source }))
            .map_err(|e| bank_error(id, kind, seed.sources.get(id).copied(), e.message));
    }
    let ctx = context(t, a, seed);
    match &q.kind {
        QuestionKind::Document { .. } => Ok(None),
        QuestionKind::Text { default }
        | QuestionKind::Multiline { default }
        | QuestionKind::Git { default }
        | QuestionKind::Select { default, .. } => default
            .as_ref()
            .map(|v| {
                v.render(&ctx)
                    .map(|answer| PreparedDefault {
                        answer: Answer::Text(answer),
                        source: PreparedDefaultSource::Template {
                            expression: Some(v.source().into()),
                        },
                    })
                    .map_err(|e| fault(id, "default", Some(v.source()), e))
            })
            .transpose(),
        QuestionKind::Confirm { default } => default
            .as_ref()
            .map(|v| {
                eval_typed(v, &ctx, id, "default").map(|answer| PreparedDefault {
                    answer: Answer::Bool(answer),
                    source: PreparedDefaultSource::Template {
                        expression: v.source().map(str::to_owned),
                    },
                })
            })
            .transpose(),
        QuestionKind::MultiSelect { default, .. } | QuestionKind::TextLoop { default, .. } => {
            default
                .as_ref()
                .map(|v| {
                    eval_typed(v, &ctx, id, "default").map(|answer| PreparedDefault {
                        answer: Answer::List(answer),
                        source: PreparedDefaultSource::Template {
                            expression: v.source().map(str::to_owned),
                        },
                    })
                })
                .transpose()
        }
    }
}
fn make_prompt(
    q: &Question,
    t: &Template,
    a: &Answers,
    seed: &InterviewSeed,
) -> Result<PreparedPrompt, EvalError> {
    let ctx = context(t, a, seed);
    let id = &q.id;
    let title = q
        .prompt
        .render(&ctx)
        .map_err(|e| fault(id, "prompt", Some(q.prompt.source()), e))?;
    let description = q
        .description
        .as_ref()
        .map(|v| {
            v.render(&ctx)
                .map_err(|e| fault(id, "description", Some(v.source()), e))
        })
        .transpose()?;
    let placeholder = q
        .placeholder
        .as_ref()
        .map(|v| {
            v.render(&ctx)
                .map_err(|e| fault(id, "placeholder", Some(v.source()), e))
        })
        .transpose()?;
    let required = matches!(q.kind, QuestionKind::Document { .. })
        || eval_typed(&q.required, &ctx, id, "required")?;
    let min = q
        .validate
        .min
        .as_ref()
        .map(|v| eval_typed(v, &ctx, id, "validate.min"))
        .transpose()?;
    let max = q
        .validate
        .max
        .as_ref()
        .map(|v| eval_typed(v, &ctx, id, "validate.max"))
        .transpose()?;
    let mut options = vec![];
    let mut loop_min = None;
    let mut loop_max = None;
    let kind = match &q.kind {
        QuestionKind::Document { .. } => PromptKind::Document,
        QuestionKind::Text { .. } => PromptKind::Text,
        QuestionKind::Multiline { .. } => PromptKind::Multiline,
        QuestionKind::Git { .. } => PromptKind::Git,
        QuestionKind::Confirm { .. } => PromptKind::Confirm,
        QuestionKind::Select { options: o, .. } => {
            options = eval_typed(o, &ctx, id, "options")?;
            PromptKind::Select
        }
        QuestionKind::MultiSelect { options: o, .. } => {
            options = eval_typed(o, &ctx, id, "options")?;
            PromptKind::MultiSelect
        }
        QuestionKind::TextLoop { min, max, .. } => {
            loop_min = min
                .as_ref()
                .map(|v| eval_typed(v, &ctx, id, "loop.min"))
                .transpose()?;
            loop_max = max
                .as_ref()
                .map(|v| eval_typed(v, &ctx, id, "loop.max"))
                .transpose()?;
            PromptKind::TextLoop
        }
    };
    let prepared = match render_default(q, t, a, seed) {
        // The question stays unanswered; the replay reports the rejection.
        Err(_) if seed.sources.get(id) == Some(&BankSource::RecordedOrAsk) => None,
        other => other?,
    };
    let document = match &q.kind {
        QuestionKind::Document { contract } => Some(Box::new(DocumentPrompt {
            target: contract.target.clone(),
            schemas: contract.schemas.clone(),
            input: contract.input.clone(),
        })),
        _ => None,
    };
    let mut prompt = Prompt {
        document,
        id: id.clone(),
        kind,
        title,
        description,
        placeholder,
        default: prepared.as_ref().map(|value| value.answer.clone()),
        options,
        constraints: Constraints {
            required,
            min,
            max,
            regex: q.validate.regex.as_ref().map(|r| r.as_str().into()),
            loop_min,
            loop_max,
        },
    };
    let default_source = prepared.as_ref().map(|value| value.source.clone());
    let mut configured_rejection = None;
    if let Some(prepared) = prepared
        && let Err(rejected) =
            validate(id, &Rules::of_prompt(&prompt, q), prepared.answer.to_json())
    {
        match prepared.source {
            PreparedDefaultSource::Template { expression } => {
                return Err(EvalError {
                    id: id.clone(),
                    field: "default",
                    message: format!(
                        "default {} is not allowed: {}",
                        prepared.answer.to_json(),
                        rejected.message
                    ),
                    expression,
                    config_key: None,
                });
            }
            PreparedDefaultSource::Configured(origin) => {
                prompt.default = None;
                configured_rejection = Some(rejection(
                    id,
                    format!(
                        "default {} from {} is not allowed: {}",
                        prepared.answer.to_json(),
                        origin.description(),
                        rejected.message
                    ),
                ));
            }
            // An application-seeded default is an optional default, like a replay
            // seed: keep it shown so the person can accept or override, and
            // let the headless walk re-ask (exit 4) rather than writing an
            // invalid value. It is never a hard error.
            PreparedDefaultSource::Seed | PreparedDefaultSource::Application { .. } => {}
        }
    }
    Ok(PreparedPrompt {
        prompt,
        default_source,
        configured_rejection,
    })
}
fn parse_kind(id: &Id, kind: PromptKind, value: Value) -> Result<Answer, Rejection> {
    let fail = |msg: &str| rejection(id, msg);
    match kind {
        PromptKind::Document => {
            if value.is_object() {
                Ok(Answer::Value(value))
            } else {
                Err(fail("must be a JSON object"))
            }
        }
        PromptKind::Git if value.as_str().is_some_and(crate::source::has_password) => {
            Err(fail(crate::source::PASSWORD_REFUSED))
        }
        PromptKind::Text | PromptKind::Multiline | PromptKind::Git | PromptKind::Select => value
            .as_str()
            .map(|v| Answer::Text(v.into()))
            .ok_or_else(|| fail("must be a string")),
        PromptKind::Confirm => value
            .as_bool()
            .map(Answer::Bool)
            .ok_or_else(|| fail("must be true or false")),
        PromptKind::MultiSelect | PromptKind::TextLoop => value
            .as_array()
            .and_then(|v| {
                v.iter()
                    .map(|x| x.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .map(Answer::List)
            .ok_or_else(|| fail("must be an array of strings")),
    }
}
/// The answer of a question left empty with no default: `[]` for a list
/// answer, `none` otherwise.
fn empty_answer(kind: PromptKind) -> Answer {
    match kind {
        PromptKind::MultiSelect | PromptKind::TextLoop => Answer::List(vec![]),
        _ => Answer::None,
    }
}
fn count(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
/// The constraints an answer must satisfy. A constraint that is `None` is
/// absent or not yet known.
struct Rules<'q> {
    kind: PromptKind,
    document: Option<&'q crate::document::DocumentQuestion>,
    required: Option<bool>,
    min: Option<u32>,
    max: Option<u32>,
    loop_min: Option<u32>,
    loop_max: Option<u32>,
    options: Option<Vec<String>>,
    regex: Option<&'q regex::Regex>,
}
impl<'q> Rules<'q> {
    fn of_prompt(prompt: &Prompt, q: &'q Question) -> Self {
        let c = &prompt.constraints;
        Self {
            kind: prompt.kind,
            document: match &q.kind {
                QuestionKind::Document { contract } => Some(contract),
                _ => None,
            },
            required: Some(c.required),
            min: c.min,
            max: c.max,
            loop_min: c.loop_min,
            loop_max: c.loop_max,
            options: matches!(prompt.kind, PromptKind::Select | PromptKind::MultiSelect)
                .then(|| prompt.options.clone()),
            regex: q.validate.regex.as_ref(),
        }
    }
}
impl<'q> Rules<'q> {
    /// The constraints of `q` that are known before its question is reached:
    /// literal values only.
    fn of_question(q: &'q Question) -> Self {
        let literal = |v: &Option<Typed<u32>>| v.as_ref().and_then(|v| v.literal().copied());
        let (options, loop_min, loop_max) = match &q.kind {
            QuestionKind::Select { options, .. } | QuestionKind::MultiSelect { options, .. } => {
                (options.literal().cloned(), None, None)
            }
            QuestionKind::TextLoop { min, max, .. } => (None, literal(min), literal(max)),
            _ => (None, None, None),
        };
        Self {
            kind: prompt_kind(q),
            document: match &q.kind {
                QuestionKind::Document { contract } => Some(contract),
                _ => None,
            },
            required: if matches!(q.kind, QuestionKind::Document { .. }) {
                Some(true)
            } else {
                q.required.literal().copied()
            },
            min: literal(&q.validate.min),
            max: literal(&q.validate.max),
            loop_min,
            loop_max,
            options,
            regex: q.validate.regex.as_ref(),
        }
    }
}
fn prompt_kind(q: &Question) -> PromptKind {
    match q.kind {
        QuestionKind::Document { .. } => PromptKind::Document,
        QuestionKind::Text { .. } => PromptKind::Text,
        QuestionKind::Multiline { .. } => PromptKind::Multiline,
        QuestionKind::Git { .. } => PromptKind::Git,
        QuestionKind::Confirm { .. } => PromptKind::Confirm,
        QuestionKind::Select { .. } => PromptKind::Select,
        QuestionKind::MultiSelect { .. } => PromptKind::MultiSelect,
        QuestionKind::TextLoop { .. } => PromptKind::TextLoop,
    }
}
/// Checks `value` against `rules`. Each error is one sentence that names the
/// constraint it fails.
fn validate(id: &Id, rules: &Rules, value: Value) -> Result<Answer, Rejection> {
    let fail = |msg: String| Err(rejection(id, msg));
    if value.is_null() {
        if rules.required == Some(true) {
            return fail("is required".into());
        }
        return Ok(empty_answer(rules.kind));
    }
    if let Some(contract) = rules.document {
        contract.validate(&value).map_err(|e| rejection(id, e))?;
    }
    let answer = parse_kind(id, rules.kind, value)?;
    if rules.required == Some(true)
        && match &answer {
            Answer::Text(v) => v.is_empty(),
            Answer::List(v) => v.is_empty(),
            _ => false,
        }
    {
        return fail("is required".into());
    }
    let (strings, prefix): (Vec<&str>, &str) = match &answer {
        Answer::Text(v) => (vec![v], ""),
        Answer::List(v) if rules.kind == PromptKind::TextLoop => {
            (v.iter().map(String::as_str).collect(), "each item ")
        }
        _ => (vec![], ""),
    };
    for s in strings {
        let len = s.chars().count() as u32;
        if let Some(n) = rules.min.filter(|n| len < *n) {
            return fail(format!(
                "{prefix}must be at least {}",
                count(n, "character", "characters")
            ));
        }
        if let Some(n) = rules.max.filter(|n| len > *n) {
            return fail(format!(
                "{prefix}must be at most {}",
                count(n, "character", "characters")
            ));
        }
        if let Some(r) = rules.regex.filter(|r| !r.is_match(s)) {
            return fail(format!("{prefix}must match {}", r.as_str()));
        }
    }
    let (at_least, at_most) = match rules.kind {
        PromptKind::MultiSelect => (rules.min, rules.max),
        _ => (rules.loop_min, rules.loop_max),
    };
    if let Answer::List(v) = &answer {
        let len = v.len() as u32;
        if let Some(n) = at_least.filter(|n| len < *n) {
            return fail(format!("must have at least {}", count(n, "item", "items")));
        }
        if let Some(n) = at_most.filter(|n| len > *n) {
            return fail(format!("must have at most {}", count(n, "item", "items")));
        }
        if rules.kind == PromptKind::MultiSelect {
            if let Some(options) = &rules.options
                && v.iter().any(|s| !options.contains(s))
            {
                return fail(format!("each item must be one of: {}", options.join(", ")));
            }
            let mut seen = HashSet::new();
            if !v.iter().all(|s| seen.insert(s)) {
                return fail("must not repeat an item".into());
            }
        }
    }
    if let (Answer::Text(v), PromptKind::Select, Some(options)) =
        (&answer, rules.kind, &rules.options)
        && !options.contains(v)
    {
        return fail(format!("must be one of: {}", options.join(", ")));
    }
    Ok(answer)
}
/// Resolved configured defaults and warnings produced for a template.
#[derive(Debug)]
pub struct Resolution {
    defaults: IndexMap<Id, ResolvedDefault>,
    warnings: Vec<String>,
}

#[derive(Debug, Clone)]
struct ResolvedDefault {
    raw: RawAnswer,
    origin: ConfiguredDefaultOrigin,
}

#[derive(Debug, Clone)]
struct ConfiguredDefaultOrigin {
    mapping: MappingSite,
    preset: Option<PresetSite>,
}

#[derive(Debug, Clone)]
struct MappingSite {
    origin: crate::config::ConfigOrigin,
    formal_name: String,
    id: Id,
}

#[derive(Debug, Clone)]
struct PresetSite {
    origin: crate::config::ConfigOrigin,
    name: PresetName,
    value: Value,
}

impl ConfiguredDefaultOrigin {
    fn description(&self) -> String {
        let identity =
            serde_json::to_string(&self.mapping.formal_name).expect("string is a JSON value");
        let mapping = format!(
            "{}: template-defaults.{}.{id}",
            self.mapping.origin.path.display(),
            identity,
            id = self.mapping.id
        );
        match &self.preset {
            Some(preset) => format!(
                "{mapping} → {}: presets.\"{}\" ({})",
                preset.origin.path.display(),
                preset.name,
                preset.value
            ),
            None => mapping,
        }
    }
}

impl Resolution {
    /// Returns warnings emitted while resolving configured defaults against the template.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The existing consuming producer entry: moves each origin-bearing
    /// `ResolvedDefault` into the configured default bank and starts with the
    /// pre-context legacy projection (no reserved names). Its context-aware
    /// sibling is [`Self::start_with_context`].
    pub fn start<'a>(
        self,
        template: &'a Template,
        now: jiff::ZonedDateTime,
    ) -> Result<Interview<'a>, EvalError> {
        Interview::start_with_bank(
            template,
            InterviewSeed {
                part_selection: template.part_selection.clone(),
                now,
                defaults: self
                    .defaults
                    .into_iter()
                    .map(|(id, value)| (id, DefaultBankEntry::Configured(value)))
                    .collect(),
                context: None,
                historical: IndexMap::new(),
                sources: IndexMap::new(),
            },
        )
    }

    /// Consumes the origin-bearing configured defaults and the supplied
    /// invocation context, moving each `ResolvedDefault` into the configured
    /// default bank. This is the configured sibling of [`Interview::start`]; it
    /// never flattens provenance through `Seed` or `into_flat_defaults`.
    pub fn start_with_context<'a>(
        self,
        template: &'a Template,
        now: jiff::ZonedDateTime,
        context: InvocationContext,
    ) -> Result<Interview<'a>, EvalError> {
        Interview::start_with_bank(
            template,
            InterviewSeed {
                part_selection: template.part_selection.clone(),
                now,
                defaults: self
                    .defaults
                    .into_iter()
                    .map(|(id, value)| (id, DefaultBankEntry::Configured(value)))
                    .collect(),
                context: Some(context),
                historical: IndexMap::new(),
                sources: IndexMap::new(),
            },
        )
    }

    /// Start an interview with application-sourced defaults layered over the
    /// configured defaults (the generate axis, `--like`). For each question the
    /// template defines, precedence resolves at this seam, before the bank is
    /// built, so the single-occupant invariant holds:
    ///
    ///   1. an application value that parses to the question's kind → an `Application`
    ///      entry, shadowing any configured entry for that id;
    ///   2. else the configured default (this `Resolution`) → a `Configured` entry;
    ///   3. else the template's own `default` expression (no bank entry);
    ///   4. else the question is asked.
    ///
    /// An application value whose kind no longer matches the question is dropped and
    /// returned as a warning; it falls through to (2)/(3) and is never a hard
    /// error and never forces an invalid value. An application value for an id the
    /// template no longer defines is silently ignored (ordinary template
    /// evolution). With `seed == None` this is byte-for-byte `start_with_context`,
    /// so the no-`--like` path and every driver's parity are unchanged.
    pub fn start_with_seed<'a>(
        self,
        template: &'a Template,
        now: jiff::ZonedDateTime,
        context: InvocationContext,
        seed: Option<ApplicationSeed>,
    ) -> Result<(Interview<'a>, Vec<String>), EvalError> {
        self.start_with_selection(
            template,
            now,
            context,
            seed,
            template.part_selection.clone(),
        )
    }

    pub(crate) fn start_with_selection<'a>(
        self,
        template: &'a Template,
        now: jiff::ZonedDateTime,
        context: InvocationContext,
        seed: Option<ApplicationSeed>,
        part_selection: crate::parts::Selection,
    ) -> Result<(Interview<'a>, Vec<String>), EvalError> {
        let Some(seed) = seed else {
            // None ≡ start_with_context: the configured defaults enter the bank
            // exactly as they do without a seed, and no warning is produced.
            let defaults = self
                .defaults
                .into_iter()
                .map(|(id, value)| (id, DefaultBankEntry::Configured(value)))
                .collect();
            return Interview::start_with_bank(
                template,
                InterviewSeed {
                    now,
                    defaults,
                    context: Some(context),
                    part_selection,
                    historical: IndexMap::new(),
                    sources: IndexMap::new(),
                },
            )
            .map(|interview| (interview, Vec::new()));
        };
        let mut defaults: IndexMap<Id, DefaultBankEntry> = self
            .defaults
            .into_iter()
            .map(|(id, value)| (id, DefaultBankEntry::Configured(value)))
            .collect();
        let mut warnings = Vec::new();
        for (id, raw) in seed.defaults {
            // An application value for an id the template no longer defines is
            // ignored: templates evolve, and a seed is optional.
            let Some(question) = question_by_id(&template.interview, &id) else {
                continue;
            };
            // Only a kind-matching value becomes a default; a wrong-kind value is
            // dropped with a warning and the id falls back to its configured or
            // template default. The bank keeps one occupant per id: a Application
            // entry replaces the configured entry for that id in place.
            if parse_kind(&id, prompt_kind(question), raw.0.clone()).is_ok() {
                defaults.insert(
                    id,
                    DefaultBankEntry::Application {
                        raw,
                        from: seed.from.clone(),
                    },
                );
            } else {
                warnings.push(format!(
                    "application {} default for \"{id}\" does not match the question's type; ignored",
                    seed.from
                ));
            }
        }
        Interview::start_with_bank(
            template,
            InterviewSeed {
                part_selection,
                now,
                defaults,
                context: Some(context),
                historical: IndexMap::new(),
                sources: IndexMap::new(),
            },
        )
        .map(|interview| (interview, warnings))
    }

    /// Consumes this resolution and returns flat raw defaults alongside any warnings.
    pub fn into_flat_defaults(self) -> (IndexMap<Id, RawAnswer>, Vec<String>) {
        (
            self.defaults
                .into_iter()
                .map(|(id, value)| (id, value.raw))
                .collect(),
            self.warnings,
        )
    }
}

/// Resolves configured template defaults and preset references for `formal_name` against `template`.
pub fn configured_defaults(
    formal_name: &str,
    template: &Template,
    presets: &IndexMap<PresetName, ConfigEntry<Value>>,
    mappings: &IndexMap<String, IndexMap<Id, ConfigEntry<DefaultSource>>>,
) -> Result<Resolution, EvalError> {
    let mut defaults = IndexMap::new();
    let mut warnings = Vec::new();
    let Some(values) = mappings.get(formal_name) else {
        return Ok(Resolution { defaults, warnings });
    };
    for (id, entry) in values {
        let identity = serde_json::to_string(formal_name).expect("string is a JSON value");
        let mapping = MappingSite {
            origin: entry.origin.clone(),
            formal_name: formal_name.into(),
            id: id.clone(),
        };
        let mapping_key = format!(
            "{}: template-defaults.{}.{id}",
            mapping.origin.path.display(),
            identity
        );
        let Some(question) = question_by_id(&template.interview, id) else {
            warnings.push(format!(
                "{mapping_key}: question is not defined by the selected template; ignored"
            ));
            continue;
        };
        let (value, preset) = match &entry.value {
            DefaultSource::Literal(value) => (value, None),
            DefaultSource::Ref(name) => {
                let Some(preset) = presets.get(name) else {
                    return Err(EvalError {
                        id: id.clone(),
                        field: CONFIGURED_DEFAULT,
                        message: format!("no preset named \"{name}\""),
                        expression: None,
                        config_key: Some(mapping_key),
                    });
                };
                (
                    &preset.value,
                    Some(PresetSite {
                        origin: preset.origin.clone(),
                        name: name.clone(),
                        value: preset.value.clone(),
                    }),
                )
            }
        };
        let origin = ConfiguredDefaultOrigin { mapping, preset };
        // A refused password names the mapping that sets it, never the value
        // the description of a preset shows.
        let refused = value.as_str().is_some_and(crate::source::has_password);
        parse_kind(id, prompt_kind(question), value.clone()).map_err(|error| EvalError {
            id: id.clone(),
            field: CONFIGURED_DEFAULT,
            message: error.message,
            expression: None,
            config_key: Some(if refused {
                mapping_key.clone()
            } else {
                origin.description()
            }),
        })?;
        defaults.insert(
            id.clone(),
            ResolvedDefault {
                raw: RawAnswer(value.clone()),
                origin,
            },
        );
    }
    Ok(Resolution { defaults, warnings })
}
fn question_by_id<'a>(nodes: &'a [Node], id: &Id) -> Option<&'a Question> {
    for n in nodes {
        match n {
            Node::Question(q) if &q.id == id => return Some(q),
            Node::Group(g) => {
                if let Some(q) = question_by_id(&g.nodes, id) {
                    return Some(q);
                }
            }
            _ => {}
        }
    }
    None
}
fn skipped_descendants_ready(
    nodes: &[Node],
    answers: &Answers,
    template: &Template,
    seed: &InterviewSeed,
) -> bool {
    let mut available = answers.clone();
    fn visit(
        nodes: &[Node],
        available: &mut Answers,
        template: &Template,
        seed: &InterviewSeed,
    ) -> bool {
        for node in nodes {
            match node {
                Node::Question(q) => {
                    if !default_ready(q, available, template, seed) {
                        return false;
                    }
                    available.insert(q.id.clone(), Answer::None);
                }
                Node::Computed(c) => {
                    available.insert(c.id.clone(), Answer::None);
                }
                Node::Group(g) => {
                    if !visit(&g.nodes, available, template, seed) {
                        return false;
                    }
                }
                Node::Message(_) | Node::Hook(_) | Node::Flow(_) => {}
            }
        }
        true
    }
    visit(nodes, &mut available, template, seed)
}
/// Validates `raw` against `prompt` and applies the question's `format`.
fn check_answer(
    template: &Template,
    answers: &Answers,
    seed: &InterviewSeed,
    prompt: &Prompt,
    raw: RawAnswer,
) -> Result<Answer, CheckError> {
    let id = &prompt.id;
    let q = question_by_id(&template.interview, id).expect("prompt has question");
    let empty = raw.0.is_null();
    let answer = validate(id, &Rules::of_prompt(prompt, q), raw.0)?;
    if empty {
        return Ok(answer);
    }
    let answer =
        format_answer(template, answers, seed, q, prompt.kind, answer).map_err(CheckError::Eval)?;
    if q.parts {
        let Answer::List(parts) = validate(id, &Rules::of_prompt(prompt, q), answer.to_json())?
        else {
            unreachable!("parts is multiselect")
        };
        return Ok(Answer::List(
            crate::parts::options(q)
                .iter()
                .filter(|p| parts.contains(p))
                .cloned()
                .collect(),
        ));
    }
    Ok(answer)
}
/// Applies the `format` expression of `q` to a non-empty `answer`.
fn format_answer(
    template: &Template,
    answers: &Answers,
    seed: &InterviewSeed,
    q: &Question,
    kind: PromptKind,
    answer: Answer,
) -> Result<Answer, EvalError> {
    let id = &q.id;
    let Some(expr) = &q.format else {
        return Ok(answer);
    };
    let ctx = context(template, answers, seed);
    let fail = |e: &dyn fmt::Display| fault(id, "format", Some(expr.source()), e);
    let apply = |value: Value| -> Result<Value, EvalError> {
        let mut c = ctx.clone();
        c.insert("value".into(), value);
        expr.eval(c)
            .and_then(|v| {
                serde_json::to_value(v).map_err(|e| {
                    minijinja::Error::new(minijinja::ErrorKind::InvalidOperation, e.to_string())
                })
            })
            .map_err(|e| fail(&e))
    };
    Ok(match answer {
        Answer::Text(v) => {
            Answer::Text(serde_json::from_value(apply(Value::String(v))?).map_err(|e| fail(&e))?)
        }
        Answer::Bool(v) => {
            Answer::Bool(serde_json::from_value(apply(Value::Bool(v))?).map_err(|e| fail(&e))?)
        }
        Answer::List(v) if kind == PromptKind::MultiSelect => Answer::List(
            serde_json::from_value(apply(serde_json::json!(v))?).map_err(|e| fail(&e))?,
        ),
        Answer::List(v) => Answer::List(
            v.into_iter()
                .map(|s| serde_json::from_value(apply(Value::String(s))?).map_err(|e| fail(&e)))
                .collect::<Result<Vec<_>, EvalError>>()?,
        ),
        a => a,
    })
}
/// Whether `raw`, parsed and formatted as the engine records an answer to
/// `q`, equals `recorded`. `null` records the empty answer without format.
/// A value of the wrong type differs; a fault in `format` is an error.
fn same_answer(
    template: &Template,
    answers: &Answers,
    seed: &InterviewSeed,
    q: &Question,
    raw: &Value,
    recorded: &Answer,
) -> Result<bool, EvalError> {
    let kind = prompt_kind(q);
    if raw.is_null() {
        return Ok(empty_answer(kind) == *recorded);
    }
    let Ok(answer) = parse_kind(&q.id, kind, raw.clone()) else {
        return Ok(false);
    };
    Ok(format_answer(template, answers, seed, q, kind, answer)? == *recorded)
}
/// A template expression of a node: its field, source, and the ids it
/// references.
type Expression<'n> = (&'static str, &'n str, HashSet<String>);
/// The id that names `node` in errors, and its template expressions.
fn expressions(node: &Node) -> (Id, Vec<Expression<'_>>) {
    use crate::template::HookProgram;
    fn tmpl<'n>(field: &'static str, v: &'n crate::jinja::Tmpl) -> Expression<'n> {
        (field, v.source(), v.references().clone())
    }
    fn expr<'n>(field: &'static str, v: &'n Expr) -> Expression<'n> {
        (field, v.source(), v.references().clone())
    }
    fn typed<'n, T: Clone + serde::de::DeserializeOwned>(
        field: &'static str,
        v: &'n Typed<T>,
    ) -> Option<Expression<'n>> {
        v.source().map(|source| (field, source, v.references()))
    }
    let mut out = Vec::new();
    let id = match node {
        Node::Question(q) => {
            out.push(tmpl("prompt", &q.prompt));
            out.extend(q.description.as_ref().map(|v| tmpl("description", v)));
            out.extend(q.placeholder.as_ref().map(|v| tmpl("placeholder", v)));
            out.extend(typed("required", &q.required));
            out.extend(q.when.as_ref().map(|v| expr("when", v)));
            out.extend(
                q.validate
                    .min
                    .as_ref()
                    .and_then(|v| typed("validate.min", v)),
            );
            out.extend(
                q.validate
                    .max
                    .as_ref()
                    .and_then(|v| typed("validate.max", v)),
            );
            if let Some(v) = &q.format {
                let (field, source, mut refs) = expr("format", v);
                refs.remove("value");
                out.push((field, source, refs));
            }
            match &q.kind {
                QuestionKind::Document { .. } => {}
                QuestionKind::Text { default }
                | QuestionKind::Multiline { default }
                | QuestionKind::Git { default } => {
                    out.extend(default.as_ref().map(|v| tmpl("default", v)));
                }
                QuestionKind::Confirm { default } => {
                    out.extend(default.as_ref().and_then(|v| typed("default", v)));
                }
                QuestionKind::Select { options, default } => {
                    out.extend(typed("options", options));
                    out.extend(default.as_ref().map(|v| tmpl("default", v)));
                }
                QuestionKind::MultiSelect { options, default } => {
                    out.extend(typed("options", options));
                    out.extend(default.as_ref().and_then(|v| typed("default", v)));
                }
                QuestionKind::TextLoop { default, min, max } => {
                    out.extend(default.as_ref().and_then(|v| typed("default", v)));
                    out.extend(min.as_ref().and_then(|v| typed("loop.min", v)));
                    out.extend(max.as_ref().and_then(|v| typed("loop.max", v)));
                }
            }
            q.id.clone()
        }
        Node::Computed(c) => {
            out.extend(c.when.as_ref().map(|v| expr("when", v)));
            out.push(expr("computed", &c.expr));
            c.id.clone()
        }
        Node::Group(g) => {
            out.extend(g.when.as_ref().map(|v| expr("when", v)));
            g.name.clone()
        }
        Node::Hook(h) => {
            out.extend(h.when.as_ref().map(|v| expr("when", v)));
            out.extend(h.each.as_ref().map(|e| expr("each", &e.expr)));
            let binding = h.each.as_ref().map(|e| e.binding.as_str());
            let mut command = match &h.command.program {
                HookProgram::Run(v) => v.iter().map(|v| tmpl("run", v)).collect::<Vec<_>>(),
                HookProgram::Script { args, .. } => args.iter().map(|v| tmpl("args", v)).collect(),
            };
            command.extend(h.command.cwd.as_ref().map(|v| tmpl("cwd", v)));
            for (field, source, mut refs) in command {
                if let Some(binding) = binding {
                    refs.remove(binding);
                }
                out.push((field, source, refs));
            }
            Id::parse("hook").unwrap()
        }
        Node::Message(m) => {
            out.extend(m.when.as_ref().map(|v| expr("when", v)));
            out.push(tmpl("message", &m.text));
            Id::parse("message").unwrap()
        }
        Node::Flow(f) => {
            out.extend(f.when.as_ref().map(|v| expr("when", v)));
            Id::parse("flow").unwrap()
        }
    };
    (id, out)
}
/// The fault behind unresolved question dependencies: the first expression,
/// in `nodes` and their descendants, that references an id with no answer.
fn unresolved(nodes: &[Node], available: &mut HashSet<String>, t: &Template) -> Option<EvalError> {
    for node in nodes {
        let (id, fields) = expressions(node);
        for (field, source, refs) in fields {
            let mut missing: Vec<_> = refs
                .iter()
                .filter(|r| {
                    !available.contains(*r)
                        && !t.data.keys().any(|d| d.as_str() == r.as_str())
                        && !is_global(r)
                        && !t.provides(r)
                })
                .collect();
            missing.sort();
            if let Some(name) = missing.first() {
                return Some(fault(
                    &id,
                    field,
                    Some(source),
                    format!("{name} has no answer when this node is reached"),
                ));
            }
        }
        if let Node::Group(g) = node
            && let Some(error) = unresolved(&g.nodes, available, t)
        {
            return Some(error);
        }
        if let Node::Question(Question { id, .. })
        | Node::Computed(crate::template::Computed { id, .. }) = node
        {
            available.insert(id.to_string());
        }
    }
    None
}
/// The outcome of one frame of the walk. Replaces the earlier `bool`, which
/// was `true` for [`Walk::Complete`] and `false` for [`Walk::Blocked`].
enum Walk {
    /// The frame walked to its end.
    Complete,
    /// The walk stopped at a node that waits for an answer.
    Blocked,
    /// A flow `stop`/`abort` ended the interview.
    Ended(EndKind),
    /// A flow `{ skip: rest }` fired; the frame and every ancestor skip the
    /// rest of their nodes.
    SkipRest,
}
struct Advance<'a> {
    template: &'a Template,
    seed: InterviewSeed,
    answers: Answers,
    accepted_raw: IndexMap<Id, RawAnswer>,
    held: RawAnswers,
    skipped: Skipped,
    messages: Vec<String>,
    /// The number of messages reached before this step.
    step_start: usize,
    hooks: Vec<RenderedHook>,
    visited: HashSet<String>,
    batch: Batch,
    /// The node that stopped the walk before its references had answers.
    blocked: Option<&'a Node>,
    /// Raised by a fired flow `dry-run`; re-derived each walk.
    disposition: Disposition,
    /// Set by a fired flow `stop`/`abort`, with its label.
    ended: Option<(EndKind, Option<String>)>,
    /// A flow `{ skip: rest }` fired; propagates to every frame.
    skip_rest: bool,
}
impl<'a> Advance<'a> {
    /// Stops the walk at `node`, which waits for an answer.
    fn block(&mut self, node: &'a Node) -> Result<Walk, EvalError> {
        self.blocked = Some(node);
        Ok(Walk::Blocked)
    }
    /// Reaches `message` in interview order.
    fn message(&mut self, message: String) {
        self.batch.items.push(Item::Message(message.clone()));
        self.messages.push(message);
    }
    /// Records the question's default or empty answer without applying prompt
    /// rules. A historical render takes a saved skipped answer first.
    fn skip(&mut self, q: &Question) -> Result<(), EvalError> {
        let kind = prompt_kind(q);
        let (answer, banked) = match self.seed.historical.get(&q.id) {
            Some(saved) => (raw_default(&q.id, kind, saved.clone())?, None),
            None => (
                render_default(q, self.template, &self.answers, &self.seed)?
                    .map_or_else(|| empty_answer(kind), |value| value.answer),
                banked_raw(q, &self.seed),
            ),
        };
        if kind == PromptKind::Git
            && let Answer::Text(url) = &answer
            && crate::source::has_password(url)
        {
            return Err(eval_error(
                &q.id,
                "default",
                crate::source::PASSWORD_REFUSED,
            ));
        }
        self.answers.insert(q.id.clone(), answer);
        self.skipped.insert(
            q.id.clone(),
            Skip {
                position: self.messages.len(),
                banked,
            },
        );
        self.warn_if_held(&q.id);
        Ok(())
    }
    /// Reaches the warning for an answer held for the skipped question `id`,
    /// which is not used.
    fn warn_if_held(&mut self, id: &Id) {
        if self.held.shift_remove(id).is_some() {
            self.message(skipped_warning(id));
        }
    }
    fn walk(
        &mut self,
        nodes: &'a [Node],
        prefix: &str,
        ancestor_skip: bool,
    ) -> Result<Walk, EvalError> {
        // A flow `{ skip: group }` raises `skip` for the rest of this frame; a
        // `{ skip: rest }` raises `self.skip_rest`, which forces skip here and
        // in every ancestor frame on return.
        let mut skip = ancestor_skip;
        for (i, node) in nodes.iter().enumerate() {
            if self.skip_rest {
                skip = true;
            }
            let key = format!("{prefix}/{i}");
            match node {
                Node::Question(q) => {
                    if self.answers.contains_key(&q.id) {
                        if self.skipped.contains_key(&q.id) {
                            self.warn_if_held(&q.id);
                        }
                        continue;
                    }
                    if skip {
                        if !default_ready(q, &self.answers, self.template, &self.seed) {
                            return self.block(node);
                        }
                        self.skip(q)?;
                        continue;
                    }
                    if !question_ready(q, &self.answers, self.template, &self.seed) {
                        return self.block(node);
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = !skip
                        && q.when
                            .as_ref()
                            .map(|w| {
                                w.eval(&ctx)
                                    .map(|v| v.is_true())
                                    .map_err(|e| fault(&q.id, "when", Some(w.source()), e))
                            })
                            .transpose()?
                            .unwrap_or(true);
                    if active {
                        let prepared = make_prompt(q, self.template, &self.answers, &self.seed)?;
                        let prompt = prepared.prompt;
                        let selected = if q.parts && self.seed.part_selection.is_present() {
                            let default = match &prompt.default {
                                Some(Answer::List(parts)) => parts.clone(),
                                _ => vec![],
                            };
                            Some(RawAnswer(serde_json::json!(
                                self.seed.part_selection.settle(default)
                            )))
                        } else {
                            None
                        };
                        if let Some(raw) = selected.or_else(|| self.held.shift_remove(&q.id)) {
                            match check_answer(
                                self.template,
                                &self.answers,
                                &self.seed,
                                &prompt,
                                raw.clone(),
                            ) {
                                Ok(answer) => {
                                    self.accepted_raw.insert(q.id.clone(), raw);
                                    self.answers.insert(q.id.clone(), answer);
                                    continue;
                                }
                                Err(CheckError::Rejected(r)) => {
                                    self.batch.errors.push(rejection(
                                        &q.id,
                                        format!(
                                            "value recorded earlier is not allowed: {}",
                                            r.message
                                        ),
                                    ));
                                }
                                Err(CheckError::Eval(e)) => return Err(e),
                            }
                        }
                        if let Some(error) = prepared.configured_rejection {
                            self.batch.errors.push(error);
                        }
                        if let Some(source) = prepared.default_source {
                            self.batch.default_sources.insert(q.id.clone(), source);
                        }
                        self.batch.items.push(Item::Prompt(prompt));
                    } else {
                        if !default_ready(q, &self.answers, self.template, &self.seed) {
                            return self.block(node);
                        }
                        self.skip(q)?;
                    }
                }
                Node::Computed(c) => {
                    if self.answers.contains_key(&c.id) {
                        continue;
                    }
                    if !skip
                        && (!expr_ready(&c.expr, &self.answers, self.template)
                            || c.when
                                .as_ref()
                                .is_some_and(|w| !expr_ready(w, &self.answers, self.template)))
                    {
                        return self.block(node);
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = !skip
                        && c.when
                            .as_ref()
                            .map(|w| {
                                w.eval(&ctx)
                                    .map(|v| v.is_true())
                                    .map_err(|e| fault(&c.id, "when", Some(w.source()), e))
                            })
                            .transpose()?
                            .unwrap_or(true);
                    let value = if active {
                        let value = c
                            .expr
                            .eval(&ctx)
                            .map_err(|e| fault(&c.id, "computed", Some(c.expr.source()), e))?;
                        serde_json::to_value(value)
                            .map(Answer::Value)
                            .map_err(|e| fault(&c.id, "computed", Some(c.expr.source()), e))?
                    } else {
                        Answer::None
                    };
                    self.answers.insert(c.id.clone(), value);
                }
                Node::Group(g) => {
                    if !skip
                        && g.when
                            .as_ref()
                            .is_some_and(|w| !expr_ready(w, &self.answers, self.template))
                    {
                        return self.block(node);
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = !skip
                        && g.when
                            .as_ref()
                            .map(|w| {
                                w.eval(&ctx)
                                    .map(|v| v.is_true())
                                    .map_err(|e| fault(&g.name, "when", Some(w.source()), e))
                            })
                            .transpose()?
                            .unwrap_or(true);
                    if !active
                        && !skipped_descendants_ready(
                            &g.nodes,
                            &self.answers,
                            self.template,
                            &self.seed,
                        )
                    {
                        return self.block(node);
                    }
                    match self.walk(&g.nodes, &key, !active)? {
                        Walk::Blocked => return Ok(Walk::Blocked),
                        Walk::Ended(kind) => return Ok(Walk::Ended(kind)),
                        // A `{ skip: rest }` inside the group is carried on
                        // `self.skip_rest`, which this frame observes at the top
                        // of the next iteration.
                        Walk::Complete | Walk::SkipRest => {}
                    }
                }
                Node::Hook(h) => {
                    if self.visited.contains(&key) {
                        continue;
                    }
                    if !skip
                        && (h
                            .when
                            .as_ref()
                            .is_some_and(|w| !expr_ready(w, &self.answers, self.template))
                            || !hook_ready(h, &self.answers, self.template))
                    {
                        return self.block(node);
                    }
                    self.visited.insert(key);
                    if skip {
                        continue;
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = h
                        .when
                        .as_ref()
                        .map(|w| {
                            w.eval(&ctx).map(|v| v.is_true()).map_err(|e| {
                                fault(&Id::parse("hook").unwrap(), "when", Some(w.source()), e)
                            })
                        })
                        .transpose()?
                        .unwrap_or(true);
                    if active {
                        self.hooks.extend(render_hooks(h, &ctx).map_err(|f| {
                            fault(
                                &Id::parse("hook").unwrap(),
                                f.field,
                                Some(&f.source),
                                f.message,
                            )
                        })?);
                    }
                }
                Node::Message(m) => {
                    if self.visited.contains(&key) {
                        continue;
                    }
                    if !skip
                        && (!tmpl_ready(&m.text, &self.answers, self.template)
                            || m.when
                                .as_ref()
                                .is_some_and(|w| !expr_ready(w, &self.answers, self.template)))
                    {
                        return self.block(node);
                    }
                    self.visited.insert(key);
                    if skip {
                        continue;
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = m
                        .when
                        .as_ref()
                        .map(|w| {
                            w.eval(&ctx).map(|v| v.is_true()).map_err(|e| {
                                fault(&Id::parse("message").unwrap(), "when", Some(w.source()), e)
                            })
                        })
                        .transpose()?
                        .unwrap_or(true);
                    if active {
                        let text = m.text.render(&ctx).map_err(|e| {
                            fault(
                                &Id::parse("message").unwrap(),
                                "message",
                                Some(m.text.source()),
                                e,
                            )
                        })?;
                        if !text.trim().is_empty() {
                            self.message(text);
                        }
                    }
                }
                Node::Flow(f) => {
                    // Same-batch readiness: a flow whose `when` references a
                    // question still pending in this batch is not ready and
                    // blocks, so it fires only after that answer commits.
                    if !skip
                        && f.when
                            .as_ref()
                            .is_some_and(|w| !expr_ready(w, &self.answers, self.template))
                    {
                        return self.block(node);
                    }
                    // Inert under an ancestor skip or a skip raised earlier in
                    // this frame.
                    if skip {
                        continue;
                    }
                    let ctx = context(self.template, &self.answers, &self.seed);
                    let active = f
                        .when
                        .as_ref()
                        .map(|w| {
                            w.eval(&ctx).map(|v| v.is_true()).map_err(|e| {
                                fault(&Id::parse("flow").unwrap(), "when", Some(w.source()), e)
                            })
                        })
                        .transpose()?
                        .unwrap_or(true);
                    if active {
                        match f.action {
                            FlowAction::Stop => {
                                self.ended = Some((EndKind::Stop, f.label.clone()));
                                return Ok(Walk::Ended(EndKind::Stop));
                            }
                            FlowAction::Abort => {
                                self.ended = Some((EndKind::Abort, f.label.clone()));
                                return Ok(Walk::Ended(EndKind::Abort));
                            }
                            // Idempotent raise: re-derived on every walk.
                            FlowAction::DryRun => self.disposition = Disposition::DryRun,
                            // Rest of the current group's siblings.
                            FlowAction::Skip(SkipScope::Group) => skip = true,
                            // Rest of the whole interview, climbing every frame.
                            FlowAction::Skip(SkipScope::Rest) => {
                                self.skip_rest = true;
                                skip = true;
                            }
                        }
                    }
                }
            }
        }
        Ok(if self.skip_rest {
            Walk::SkipRest
        } else {
            Walk::Complete
        })
    }
}
fn advance(mut state: Advance<'_>) -> Result<Interview<'_>, EvalError> {
    let template = state.template;
    let outcome = state.walk(&template.interview, "", false)?;
    if let Walk::Ended(kind) = outcome {
        let label = state.ended.take().and_then(|(_, label)| label);
        return Ok(Interview::Ended(Ended {
            kind,
            last_messages: state.messages[state.step_start..].to_vec(),
            messages: state.messages,
            label,
        }));
    }
    // A `{ skip: rest }` walked the whole interview in skip mode; both finish it.
    let complete = matches!(outcome, Walk::Complete | Walk::SkipRest);
    let has_prompt = state
        .batch
        .items
        .iter()
        .any(|i| matches!(i, Item::Prompt(_)));
    if !complete && !has_prompt {
        let mut available = state.answers.keys().map(Id::to_string).collect();
        return Err(state
            .blocked
            .and_then(|node| unresolved(std::slice::from_ref(node), &mut available, template))
            .unwrap_or_else(|| {
                eval_error(
                    &Id::parse("interview").unwrap(),
                    "batch",
                    "unresolved question dependencies",
                )
            }));
    }
    if complete && !has_prompt {
        // A git answer whose URL carries a user name outside SSH is kept as
        // given. Warn once, without the URL, when either the accepted answer
        // the record keeps or the formatted answer that renders has one.
        let git_warning = template
            .git_question()
            .filter(|id| {
                let accepted = state
                    .accepted_raw
                    .get(*id)
                    .and_then(|raw| raw.0.as_str())
                    .is_some_and(crate::source::has_non_ssh_user);
                let effective = matches!(
                    state.answers.get(*id),
                    Some(Answer::Text(url)) if crate::source::has_non_ssh_user(url)
                );
                accepted || effective
            })
            .map(|id| crate::source::user_name_warning(id.as_str()));
        if let Some(warning) = &git_warning {
            state.messages.push(warning.clone());
        }
        Ok(Interview::Complete(Completed {
            answers: state.answers,
            accepted_raw: state.accepted_raw,
            last_messages: state.messages[state.step_start..].to_vec(),
            messages: state.messages,
            hooks: state.hooks,
            now: state.seed.now,
            disposition: state.disposition,
            context: state.seed.context,
            skipped: state.skipped,
            step_start: state.step_start,
            git_warning,
        }))
    } else {
        Ok(Interview::Asking(Pending {
            template,
            seed: state.seed,
            answers: state.answers,
            accepted_raw: state.accepted_raw,
            held: state.held,
            skipped: state.skipped,
            messages: state.messages,
            hooks: state.hooks,
            visited: state.visited,
            batch: state.batch,
        }))
    }
}
/// Walks tentatively to classify a step's early-answer failures: which
/// questions it skips, and whether a flow `stop`/`abort` ends it (which drops
/// the early failures for every question the end prevents reaching).
fn probe_skips(mut state: Advance<'_>) -> (Skipped, bool) {
    let template = state.template;
    let ended = matches!(
        state.walk(&template.interview, "", false),
        Ok(Walk::Ended(_))
    );
    (state.skipped, ended)
}
impl<'a> Interview<'a> {
    /// Starts an interview for `template` using the provided `seed`.
    pub fn start(template: &'a Template, seed: Seed) -> Result<Self, EvalError> {
        Self::start_with_selection(template, seed, template.part_selection.clone())
    }

    /// Start an update's candidate interview with `seed`'s default bank and
    /// the source of each value that came from the record or the caller.
    pub(crate) fn start_update(
        template: &'a Template,
        seed: Seed,
        sources: IndexMap<Id, BankSource>,
    ) -> Result<Self, EvalError> {
        Self::start_with_bank(
            template,
            InterviewSeed {
                part_selection: template.part_selection.clone(),
                now: seed.now,
                defaults: seed
                    .defaults
                    .into_iter()
                    .map(|(id, value)| (id, DefaultBankEntry::Seed(value)))
                    .collect(),
                context: Some(seed.context),
                historical: IndexMap::new(),
                sources,
            },
        )
    }

    /// Start the historical render of a merge base: the recorded seed, with
    /// `skipped` taken at the skip branch ahead of any default. A missing id
    /// renders the template's own default; an explicit null is the empty
    /// answer.
    pub(crate) fn start_historical(
        template: &'a Template,
        seed: Seed,
        skipped: IndexMap<Id, Value>,
    ) -> Result<Self, EvalError> {
        Self::start_with_bank(
            template,
            InterviewSeed {
                part_selection: template.part_selection.clone(),
                now: seed.now,
                defaults: seed
                    .defaults
                    .into_iter()
                    .map(|(id, value)| (id, DefaultBankEntry::Seed(value)))
                    .collect(),
                context: Some(seed.context),
                historical: skipped,
                sources: IndexMap::new(),
            },
        )
    }

    pub(crate) fn start_with_selection(
        template: &'a Template,
        seed: Seed,
        part_selection: crate::parts::Selection,
    ) -> Result<Self, EvalError> {
        Self::start_with_bank(
            template,
            InterviewSeed {
                part_selection,
                now: seed.now,
                defaults: seed
                    .defaults
                    .into_iter()
                    .map(|(id, value)| (id, DefaultBankEntry::Seed(value)))
                    .collect(),
                context: Some(seed.context),
                historical: IndexMap::new(),
                sources: IndexMap::new(),
            },
        )
    }

    fn start_with_bank(template: &'a Template, seed: InterviewSeed) -> Result<Self, EvalError> {
        advance(Advance {
            template,
            seed,
            answers: Answers::new(),
            accepted_raw: IndexMap::new(),
            held: crate::document::admitted(template),
            skipped: Skipped::new(),
            messages: vec![],
            step_start: 0,
            hooks: vec![],
            visited: HashSet::new(),
            batch: Batch::default(),
            blocked: None,
            disposition: Disposition::default(),
            ended: None,
            skip_rest: false,
        })
    }
}
fn rejection(id: &Id, message: impl Into<String>) -> Rejection {
    Rejection {
        id: id.clone(),
        message: message.into(),
        kind: RejectionKind::Invalid,
    }
}
/// How a submitted answer relates to the one its question already has.
pub(crate) enum Repeated {
    /// The question has no answer yet.
    Not,
    /// The answers are equal after the same parsing and `format`.
    Same,
    /// The question keeps its answer, and this one is rejected.
    Different(Rejection),
}
/// The rejection of another answer to a question that has the answer `recorded`.
pub(crate) fn already_answered(id: &Id, recorded: &Value) -> Rejection {
    Rejection {
        kind: RejectionKind::Answered,
        ..rejection(id, format!("is already answered with {recorded}"))
    }
}
impl Pending<'_> {
    /// Returns the current batch of prompts and messages awaiting answers.
    pub fn batch(&self) -> &Batch {
        &self.batch
    }
    /// Returns the number of messages reached so far in the interview.
    pub fn messages_reached(&self) -> usize {
        self.messages.len()
    }
    /// Returns whether `id` identifies any question defined by the template.
    pub fn accepts_id(&self, id: &Id) -> bool {
        self.template.has_question_id(id)
    }
    /// Whether the walk so far skipped the question `id`.
    pub(crate) fn was_skipped(&self, id: &Id) -> bool {
        self.skipped.contains_key(id)
    }
    /// Compares `raw` with the answer `q` already has.
    pub(crate) fn repeated(&self, q: &Question, raw: &Value) -> Result<Repeated, EvalError> {
        let Some(recorded) = self.answers.get(&q.id) else {
            return Ok(Repeated::Not);
        };
        let same = same_answer(self.template, &self.answers, &self.seed, q, raw, recorded)?;
        Ok(if same {
            Repeated::Same
        } else {
            Repeated::Different(already_answered(&q.id, &recorded.to_json()))
        })
    }
    fn check_inner(&self, id: &Id, raw: RawAnswer) -> Result<Answer, CheckError> {
        let prompt = self
            .batch
            .items
            .iter()
            .find_map(|i| match i {
                Item::Prompt(p) if &p.id == id => Some(p),
                _ => None,
            })
            .ok_or_else(|| rejection(id, "is not in the current batch"))?;
        check_answer(self.template, &self.answers, &self.seed, prompt, raw)
    }
    /// Whether an answer is held for a question that has not been reached.
    pub fn holds(&self, id: &Id) -> bool {
        self.held.contains_key(id)
    }
    /// Validates and formats a raw answer against the matching prompt in the current batch.
    pub fn check(&self, id: &Id, raw: RawAnswer) -> Result<Answer, CheckError> {
        self.check_inner(id, raw)
    }
}
/// Error returned by `Pending::check` when validating a single answer.
#[derive(Debug)]
pub enum CheckError {
    /// The answer failed constraint or type validation.
    Rejected(Rejection),
    /// Formatting or evaluating the answer failed.
    Eval(EvalError),
}
impl From<Rejection> for CheckError {
    fn from(v: Rejection) -> Self {
        Self::Rejected(v)
    }
}
impl From<EvalError> for CheckError {
    fn from(v: EvalError) -> Self {
        Self::Eval(v)
    }
}
impl<'a> Pending<'a> {
    /// Submits incoming answers, validates the current batch, and advances the interview.
    #[allow(clippy::result_large_err)]
    pub fn answer(self, incoming: RawAnswers) -> Result<Interview<'a>, AnswerError<'a>> {
        let mut held = self.held.clone();
        let mut rejections = vec![];
        let mut unless_skipped = vec![];
        for (id, raw) in incoming {
            let Some(q) = question_by_id(&self.template.interview, &id) else {
                rejections.push(rejection(&id, "is not a question in this template"));
                continue;
            };
            // Refused even for a question the step skips or has not reached,
            // so it is never held, accepted, stored or repeated.
            if prompt_kind(q) == PromptKind::Git
                && raw.0.as_str().is_some_and(crate::source::has_password)
            {
                rejections.push(rejection(&id, crate::source::PASSWORD_REFUSED));
                continue;
            }
            if self.skipped.contains_key(&id) {
                // Not used; the walk warns at the skipped question.
                held.insert(id, raw);
                continue;
            }
            match self.repeated(q, &raw.0).map_err(AnswerError::Eval)? {
                Repeated::Not => {}
                Repeated::Same => continue,
                Repeated::Different(rejected) => {
                    rejections.push(rejected);
                    continue;
                }
            }
            let early = !self.answers.contains_key(&id)
                && !self
                    .batch
                    .items
                    .iter()
                    .any(|i| matches!(i, Item::Prompt(p) if p.id == id));
            if early {
                // What can be checked now is checked now; the rest is checked
                // when the question is reached.
                // A failure stands unless this document skips the question.
                if let Err(r) = validate(&id, &Rules::of_question(q), raw.0.clone()) {
                    rejections.push(r);
                    unless_skipped.push(id.clone());
                }
            }
            held.insert(id, raw);
        }
        let mut next = Answers::new();
        let mut raw_next: IndexMap<Id, RawAnswer> = IndexMap::new();
        for item in &self.batch.items {
            let Item::Prompt(p) = item else { continue };
            let raw = held.get(&p.id).cloned();
            let carried = self.batch.errors.iter().find(|e| e.id == p.id);
            // The submitted raw, captured before the match consumes it.
            let raw_captured: Option<Value> = raw.as_ref().map(|r| r.0.clone());
            let checked = match (raw, carried) {
                (Some(raw), _) => self.check_inner(&p.id, raw),
                // A value recorded earlier that failed stays an error until
                // a document answers its question.
                (None, Some(error)) => Err(error.clone().into()),
                (None, None) => match &p.default {
                    Some(v)
                        if matches!(
                            self.batch.default_sources.get(&p.id),
                            Some(PreparedDefaultSource::Seed)
                        ) =>
                    {
                        self.check_inner(&p.id, RawAnswer(v.to_json()))
                            .map_err(|e| match e {
                                CheckError::Rejected(r) => rejection(
                                    &p.id,
                                    format!(
                                        "default {} from {} is not allowed: {}",
                                        v.to_json(),
                                        configured_default_source(&p.id),
                                        r.message
                                    ),
                                )
                                .into(),
                                e => e,
                            })
                    }
                    // An application-seeded default the new template rejects on a
                    // constraint re-asks (the rejection stands, exit 4); it is
                    // never written. The message names the application it came from.
                    Some(v)
                        if matches!(
                            self.batch.default_sources.get(&p.id),
                            Some(PreparedDefaultSource::Application { .. })
                        ) =>
                    {
                        let from = match self.batch.default_sources.get(&p.id) {
                            Some(PreparedDefaultSource::Application { from }) => from.clone(),
                            _ => unreachable!("matched an application default source"),
                        };
                        self.check_inner(&p.id, RawAnswer(v.to_json()))
                            .map_err(|e| match e {
                                CheckError::Rejected(r) => rejection(
                                    &p.id,
                                    format!(
                                        "default {} from application {from} is not allowed: {}",
                                        v.to_json(),
                                        r.message
                                    ),
                                )
                                .into(),
                                e => e,
                            })
                    }
                    Some(v) => self.check_inner(&p.id, RawAnswer(v.to_json())),
                    None if !p.constraints.required => Ok(empty_answer(p.kind)),
                    None => Err(rejection(&p.id, "is required").into()),
                },
            };
            match checked {
                Ok(v) => {
                    let raw_value = raw_captured
                        .or_else(|| p.default.as_ref().map(|d| d.to_json()))
                        .unwrap_or_else(|| v.to_json());
                    raw_next.insert(p.id.clone(), RawAnswer(raw_value));
                    next.insert(p.id.clone(), v);
                }
                Err(CheckError::Rejected(r)) => rejections.push(r),
                Err(CheckError::Eval(e)) => return Err(AnswerError::Eval(e)),
            }
        }
        let rejected = |pending, rejections| {
            Err(AnswerError::Rejected {
                pending,
                rejections,
            })
        };
        if unless_skipped.is_empty() && !rejections.is_empty() {
            return rejected(self, rejections);
        }
        for id in next.keys() {
            held.shift_remove(id);
        }
        let mut answers = self.answers.clone();
        answers.extend(next);
        let mut accepted_raw = self.accepted_raw.clone();
        accepted_raw.extend(raw_next);
        let (probe_skipped, probe_ended) = probe_skips(Advance {
            template: self.template,
            seed: self.seed.clone(),
            answers: answers.clone(),
            accepted_raw: accepted_raw.clone(),
            held: held.clone(),
            skipped: self.skipped.clone(),
            step_start: self.messages.len(),
            messages: self.messages.clone(),
            hooks: self.hooks.clone(),
            visited: self.visited.clone(),
            batch: Batch::default(),
            blocked: None,
            disposition: Disposition::default(),
            ended: None,
            skip_rest: false,
        });
        // The error stands only when the step stops with the question active
        // or not reached. A complete interview reached and skipped it; a
        // template fault in the step is the error instead. A flow stop/abort
        // ends the step, so an early failure for a question the end prevents
        // reaching is dropped and the stop/abort stands.
        let stands = |id: &Id| !probe_ended && !probe_skipped.contains_key(id);
        let dropped: Vec<Id> = unless_skipped
            .into_iter()
            .filter(|id| !stands(id))
            .collect();
        rejections.retain(|r| !dropped.contains(&r.id));
        if !rejections.is_empty() {
            return rejected(self, rejections);
        }
        // The probe is never published. Commit one fresh walk so that its
        // messages, warnings, hooks, and template faults occur exactly once.
        advance(Advance {
            template: self.template,
            seed: self.seed,
            answers,
            accepted_raw,
            held,
            skipped: self.skipped,
            step_start: self.messages.len(),
            messages: self.messages,
            hooks: self.hooks,
            visited: self.visited,
            batch: Batch::default(),
            blocked: None,
            disposition: Disposition::default(),
            ended: None,
            skip_rest: false,
        })
        .map_err(AnswerError::Eval)
    }
}

#[cfg(test)]
mod skipped_input_tests {
    use super::*;

    /// `level` is never asked and defaults to `fresh`; `tags` is a skipped
    /// list with no default.
    const YAML: &str = "name: w\ninterview:\n  - { id: name, type: text, prompt: Name? }\n  - { id: level, type: text, prompt: Level?, default: fresh, when: \"false\" }\n  - { id: tags, type: multiselect, prompt: Tags?, options: [a, b], when: \"false\" }\n";

    fn template() -> (tempfile::TempDir, Template) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("template")).unwrap();
        std::fs::write(dir.path().join("template.yml"), YAML).unwrap();
        let template = Template::load(dir.path()).unwrap();
        (dir, template)
    }

    fn seed(dir: &std::path::Path, defaults: &[(&str, Value)]) -> Seed {
        Seed {
            now: "2026-01-01T00:00:00+00:00[UTC]".parse().unwrap(),
            defaults: defaults
                .iter()
                .map(|(id, value)| (Id::parse(id).unwrap(), RawAnswer(value.clone())))
                .collect(),
            context: InvocationContext::for_target(crate::staging::canonical_target(dir).unwrap()),
        }
    }

    fn complete(interview: Interview<'_>) -> Completed {
        let Interview::Asking(pending) = interview else {
            panic!("name is asked");
        };
        let answers = IndexMap::from([(
            Id::parse("name").unwrap(),
            RawAnswer(Value::String("x".into())),
        )]);
        match pending.answer(answers) {
            Ok(Interview::Complete(completed)) => completed,
            _ => panic!("the interview completes"),
        }
    }

    fn answer(completed: &Completed, id: &str) -> Answer {
        completed.answers[&Id::parse(id).unwrap()].clone()
    }

    #[test]
    fn a_banked_skip_keeps_its_raw_value_and_a_template_default_does_not() {
        let (dir, template) = template();
        let banked = complete(
            Interview::start(
                &template,
                seed(dir.path(), &[("level", Value::String("tracked".into()))]),
            )
            .unwrap(),
        );
        assert_eq!(answer(&banked, "level"), Answer::Text("tracked".into()));
        let skips: Vec<_> = banked
            .banked_skips()
            .map(|(id, raw)| (id.to_string(), raw.clone()))
            .collect();
        assert_eq!(
            skips,
            [("level".to_owned(), Value::String("tracked".into()))]
        );
        assert!(banked.accepted_raw().keys().all(|id| id.as_str() == "name"));
        let debug = format!("{:?}", banked.skipped);
        assert!(!debug.contains("tracked"), "{debug}");

        let fresh = complete(Interview::start(&template, seed(dir.path(), &[])).unwrap());
        assert_eq!(answer(&fresh, "level"), Answer::Text("fresh".into()));
        assert_eq!(fresh.banked_skips().count(), 0);
    }

    #[test]
    fn a_bank_value_that_does_not_fit_names_its_source_without_the_value() {
        let (dir, template) = template();
        let level = Id::parse("level").unwrap();
        let wrong = || seed(dir.path(), &[("level", Value::Bool(true))]);
        let message = |result: Result<Interview<'_>, EvalError>| match result {
            Err(error) => error.to_string(),
            Ok(_) => panic!("a boolean cannot answer a text question"),
        };
        assert_eq!(
            message(Interview::start(&template, wrong())),
            "configured default for question \"level\": must be a string",
            "a public seed keeps the generic attribution"
        );
        for (source, label) in [
            (BankSource::Recorded, "recorded answer"),
            (BankSource::Supplied, "supplied answer"),
        ] {
            assert_eq!(
                message(Interview::start_update(
                    &template,
                    wrong(),
                    IndexMap::from([(level.clone(), source)]),
                )),
                format!("{label} for question \"level\": must be a string for a text question")
            );
        }
        assert_eq!(
            message(Interview::start_historical(
                &template,
                seed(dir.path(), &[]),
                IndexMap::from([(level.clone(), Value::Bool(true))]),
            )),
            "recorded answer for question \"level\": must be a string for a text question",
            "a saved skipped answer is recorded data"
        );
    }

    #[test]
    fn a_historical_render_restores_saved_skips_only_at_the_skip_branch() {
        let (dir, template) = template();
        let start = |saved: &[(&str, Value)]| {
            complete(
                Interview::start_historical(
                    &template,
                    seed(dir.path(), &[]),
                    saved
                        .iter()
                        .map(|(id, value)| (Id::parse(id).unwrap(), value.clone()))
                        .collect(),
                )
                .unwrap(),
            )
        };
        let restored = start(&[
            ("level", Value::String("tracked".into())),
            ("tags", Value::Null),
        ]);
        assert_eq!(answer(&restored, "level"), Answer::Text("tracked".into()));
        assert_eq!(answer(&restored, "tags"), Answer::List(vec![]));
        assert_eq!(restored.banked_skips().count(), 0);
        let null = start(&[("level", Value::Null)]);
        assert_eq!(answer(&null, "level"), Answer::None, "an explicit null");
        let missing = start(&[]);
        assert_eq!(
            answer(&missing, "level"),
            Answer::Text("fresh".into()),
            "a missing key renders the template default"
        );
        // A saved value never answers an asked question.
        let Interview::Asking(pending) = Interview::start_historical(
            &template,
            seed(dir.path(), &[]),
            IndexMap::from([(Id::parse("name").unwrap(), Value::String("saved".into()))]),
        )
        .unwrap() else {
            panic!("name is still asked");
        };
        assert!(
            pending
                .batch()
                .items
                .iter()
                .any(|item| matches!(item, Item::Prompt(p) if p.id.as_str() == "name"))
        );
    }
}
