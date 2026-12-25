// ---
// relationships:
//   implements:
//     - template-format
//     - interview-protocol
//   references:
//     - error-attribution
// ---
//! Toha's immutable, typed invocation context.
//!
//! The command adapter resolves the selected identity, canonical target, host
//! facts, execution facts, and an environment snapshot once, before the first
//! interview evaluation. The pure interview engine carries the resulting
//! [`InvocationContext`] unchanged, staging stores and restores it, and planning
//! consumes it. The engine never reads the process, registry, terminal, host
//! files, privilege state, or trust state.
//!
//! This module owns the typed facts, their projection into the seventeen
//! reserved Jinja names, redaction of captured environment values, the
//! environment-admission matrix, and the versioned staged wire form. Template
//! reference analysis (which produces an [`EnvironmentNeed`]) lives in
//! `template`/`jinja`; the command adapter owns live host and process capture.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::staging::CanonicalTarget;

/// The seventeen reserved Toha Jinja names, in table order.
///
/// Every current-context template exposes each name as a variable. Only these
/// exact names are reserved against template data keys, question ids, computed
/// ids, and `each` bindings; neighbouring `toha_` names remain legal.
pub const RESERVED_NAMES: [&str; 17] = [
    "toha_target_name",
    "toha_template_name",
    "toha_template_formal_name",
    "toha_template_aliases",
    "toha_template_source",
    "toha_host_os",
    "toha_host_arch",
    "toha_host_os_name",
    "toha_host_os_id",
    "toha_host_os_id_like",
    "toha_is_admin",
    "toha_is_interactive",
    "toha_env_user",
    "toha_env_hostname",
    "toha_env_editor",
    "toha_env_shell",
    "toha_env_visual",
];

/// The two version built-ins: the incoming template's declared version and the
/// application it replaces.
///
/// A current-context template reads both names on every render surface. An
/// unversioned template that declares either name as a `data` key, question id,
/// computed id, `each` binding or hook result keeps its own binding, and the
/// built-in is suppressed throughout that template. A versioned template that
/// declares either name fails to load at its `version` declaration.
pub const VERSION_NAMES: [&str; 2] = ["toha_template_version", "toha_previous"];

/// The five fixed environment names, the closed vocabulary the trust gate
/// governs. Every value is captured together or not at all.
pub const ENVIRONMENT_NAMES: [&str; 5] = [
    "toha_env_user",
    "toha_env_hostname",
    "toha_env_editor",
    "toha_env_shell",
    "toha_env_visual",
];

/// The immutable per-invocation context carried through the interview engine.
///
/// A current context projects the seventeen reserved names; a legacy context
/// (restored from a pre-context staged record) projects none of them and keeps
/// the pre-context Jinja contract.
#[derive(Clone)]
pub struct InvocationContext {
    target: CanonicalTarget,
    contract: ContextContract,
    recorded: BTreeMap<String, Value>,
}

impl std::fmt::Debug for InvocationContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InvocationContext")
            .field("target", &self.target)
            .field("contract", &self.contract)
            .field("recorded", &self.recorded.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
enum ContextContract {
    Legacy,
    Current(CurrentContext),
}

#[derive(Clone, Debug)]
struct CurrentContext {
    selected: SelectedTemplate,
    host: HostFacts,
    execution: ExecutionFacts,
    environment: EnvironmentSnapshot,
    versions: VersionProjection,
}

/// Whether a current context projects the two version built-ins.
#[derive(Clone, Debug)]
enum VersionProjection {
    /// The namespace an entry was rendered with before it read a version
    /// built-in: neither name is projected. Only a historical merge-base render
    /// of such an entry uses it.
    Original,
    /// Project `toha_template_version` from the template and `toha_previous`
    /// from this previous application.
    Current(PreviousApplication),
}

/// The application an update or baseline replaces, as the template reads it
/// through `toha_previous`. A fresh apply, a new target seeded by `--like` and
/// a first adoption have none: `toha_previous.exists` is false,
/// `toha_previous.version` is `none` and `toha_previous.answers` is empty.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct PreviousApplication {
    exists: bool,
    version: Option<crate::TemplateVersion>,
    /// The raw answers the entry recorded, before overrides, formatting,
    /// configuration or re-answering. A missing key stays absent and an
    /// explicit null stays present.
    answers: BTreeMap<String, Value>,
}

/// Answer values stay out of diagnostics: only their ids are shown.
impl std::fmt::Debug for PreviousApplication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviousApplication")
            .field("exists", &self.exists)
            .field("version", &self.version)
            .field("answer_ids", &self.answers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl PreviousApplication {
    pub(crate) fn new(
        exists: bool,
        version: Option<crate::TemplateVersion>,
        answers: BTreeMap<String, Value>,
    ) -> Self {
        Self {
            exists,
            version,
            answers,
        }
    }

    /// The previous application recorded by `application`: it exists, even
    /// when it declared no version and recorded no answers. Its answers are
    /// the entry's recorded map, document values and retired ids included;
    /// parts, context and the entry's own render inputs stay outside.
    pub(crate) fn of(application: &crate::applied::Application) -> Self {
        Self::new(
            true,
            application.template_version().cloned(),
            application.answers.clone(),
        )
    }

    /// Whether a previous application exists for this source and target.
    pub(crate) fn exists(&self) -> bool {
        self.exists
    }

    /// The previous application's recorded template version, `None` when it
    /// declared none or there is no previous application.
    pub(crate) fn version(&self) -> Option<&crate::TemplateVersion> {
        self.version.as_ref()
    }

    /// The previous application's raw recorded answers, empty when there is
    /// no previous application.
    pub(crate) fn answers(&self) -> &BTreeMap<String, Value> {
        &self.answers
    }

    fn project(&self) -> Value {
        serde_json::json!({
            "exists": self.exists,
            "version": self.version.as_ref().map(ToString::to_string),
            "answers": self.answers,
        })
    }
}

/// A failure to assemble an [`InvocationContext`] from supplied facts.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ContextError {
    /// Selected template had an empty formal name.
    #[error("selected template has an empty formal name")]
    EmptyFormalName,
    /// Selected template had an empty short name.
    #[error("selected template has an empty short name")]
    EmptyShortName,
}

impl InvocationContext {
    /// Assembles a current context from resolved facts.
    pub fn new(
        target: CanonicalTarget,
        selected: SelectedTemplate,
        host: HostFacts,
        execution: ExecutionFacts,
        environment: EnvironmentSnapshot,
    ) -> Result<Self, ContextError> {
        if selected.formal_name.is_empty() {
            return Err(ContextError::EmptyFormalName);
        }
        if selected.short_name.is_empty() {
            return Err(ContextError::EmptyShortName);
        }
        Ok(Self {
            target,
            recorded: BTreeMap::new(),
            contract: ContextContract::Current(CurrentContext {
                selected,
                host,
                execution,
                environment,
                versions: VersionProjection::Current(PreviousApplication::default()),
            }),
        })
    }

    /// A legacy context carries only the target; it projects none of the
    /// seventeen names. Restored by staging for a pre-context record and used
    /// by direct callers that opt out of the current contract.
    pub(crate) fn legacy(target: CanonicalTarget) -> Self {
        Self {
            target,
            recorded: BTreeMap::new(),
            contract: ContextContract::Legacy,
        }
    }

    /// Return the canonical target path for this invocation.
    pub fn target(&self) -> &CanonicalTarget {
        &self.target
    }

    /// A direct-caller convenience: a current context bound to `target` with a
    /// generic identity, captured host facts, no administrative or interactive
    /// status, and no environment snapshot. For callers and tests that carry a
    /// context through the engine without exercising the seventeen values.
    pub fn for_target(target: CanonicalTarget) -> Self {
        Self {
            target,
            recorded: BTreeMap::new(),
            contract: ContextContract::Current(CurrentContext {
                selected: SelectedTemplate::new(
                    "template".to_owned(),
                    "template".to_owned(),
                    Vec::new(),
                    None,
                ),
                host: HostFacts::capture(),
                execution: ExecutionFacts::new(false, false),
                environment: EnvironmentSnapshot::Unavailable,
                versions: VersionProjection::Current(PreviousApplication::default()),
            }),
        }
    }

    /// The selected template's stable formal name, or `None` for a legacy
    /// context. Used by staging to serialize the record's formal name.
    pub(crate) fn formal_name(&self) -> Option<&str> {
        match &self.contract {
            ContextContract::Legacy => None,
            ContextContract::Current(current) => Some(&current.selected.formal_name),
        }
    }

    /// The target, formal name, and versioned wire for staging. A legacy
    /// context has no formal name of its own; staging keeps the record's
    /// existing formal name in that case.
    pub(crate) fn staged_parts(&self) -> (CanonicalTarget, Option<String>, InvocationContextWire) {
        (
            self.target.clone(),
            self.formal_name().map(str::to_owned),
            self.wire(),
        )
    }

    fn wire(&self) -> InvocationContextWire {
        match &self.contract {
            ContextContract::Legacy => InvocationContextWire::Legacy,
            ContextContract::Current(current) => InvocationContextWire::Current {
                short_name: current.selected.short_name.clone(),
                aliases: current.selected.aliases.clone(),
                source: current.selected.source.clone(),
                host: current.host.wire(),
                execution: current.execution.wire(),
                environment: current.environment.wire(),
            },
        }
    }

    /// Rebuilds a context from a producer-created target carrier, the record's
    /// formal name, and the restored wire. Used only by staging replay.
    pub(crate) fn from_wire(
        target: CanonicalTarget,
        formal_name: &str,
        wire: InvocationContextWire,
    ) -> Self {
        match wire {
            InvocationContextWire::Legacy => Self::legacy(target),
            InvocationContextWire::Current {
                short_name,
                aliases,
                source,
                host,
                execution,
                environment,
            } => Self {
                target,
                recorded: BTreeMap::new(),
                contract: ContextContract::Current(CurrentContext {
                    selected: SelectedTemplate {
                        formal_name: formal_name.to_owned(),
                        short_name,
                        aliases,
                        source,
                    },
                    host: HostFacts::from_wire(host),
                    execution: ExecutionFacts::from_wire(execution),
                    environment: EnvironmentSnapshot::from_wire(environment),
                    versions: VersionProjection::Current(PreviousApplication::default()),
                }),
            },
        }
    }

    /// Restore the inputs that the recorded template read for a merge-base render.
    pub fn with_recorded(mut self, values: BTreeMap<String, Value>) -> Self {
        self.recorded = values;
        self
    }

    /// Project `toha_previous` from `previous`. Update preparation derives it
    /// from the selected entry and staged resume from the pinned entry; a fresh
    /// context projects an empty previous application. A legacy context
    /// projects no built-in.
    pub(crate) fn with_previous(mut self, previous: PreviousApplication) -> Self {
        if let ContextContract::Current(current) = &mut self.contract {
            current.versions = VersionProjection::Current(previous);
        }
        self
    }

    /// Render with the namespace of an entry recorded before it read a version
    /// built-in: neither version built-in is projected.
    pub(crate) fn with_original_namespace(mut self) -> Self {
        if let ContextContract::Current(current) = &mut self.contract {
            current.versions = VersionProjection::Original;
        }
        self
    }

    /// The previous application this context projects, or `None` for a legacy
    /// context or the original namespace.
    pub(crate) fn previous(&self) -> Option<&PreviousApplication> {
        match &self.contract {
            ContextContract::Current(CurrentContext {
                versions: VersionProjection::Current(previous),
                ..
            }) => Some(previous),
            _ => None,
        }
    }

    /// Inserts the version built-ins the template does not own into a Jinja
    /// evaluation context: `toha_template_version` from the template's
    /// declaration and `toha_previous` from the previous application.
    pub(crate) fn project_versions(
        &self,
        template: &crate::Template,
        out: &mut BTreeMap<String, Value>,
    ) {
        let Some(previous) = self.previous() else {
            return;
        };
        if template.provides("toha_template_version") {
            out.insert(
                "toha_template_version".to_owned(),
                optional(template.version().map(ToString::to_string)),
            );
        }
        if template.provides("toha_previous") {
            out.insert("toha_previous".to_owned(), previous.project());
        }
    }

    /// Inserts the seventeen reserved names into a Jinja evaluation context. A
    /// legacy context inserts none of them.
    pub(crate) fn project(&self, out: &mut BTreeMap<String, Value>) {
        let ContextContract::Current(current) = &self.contract else {
            return;
        };
        let mut set = |name: &str, value: Value| {
            out.insert(name.to_owned(), value);
        };
        set(
            "toha_target_name",
            optional(target_name(self.target.as_path())),
        );
        set(
            "toha_template_name",
            Value::String(current.selected.short_name.clone()),
        );
        set(
            "toha_template_formal_name",
            Value::String(current.selected.formal_name.clone()),
        );
        set(
            "toha_template_aliases",
            Value::Array(
                current
                    .selected
                    .aliases
                    .iter()
                    .map(|a| Value::String(a.clone()))
                    .collect(),
            ),
        );
        set(
            "toha_template_source",
            optional(current.selected.source.clone()),
        );
        set("toha_host_os", Value::String(current.host.os.clone()));
        set("toha_host_arch", Value::String(current.host.arch.clone()));
        set("toha_host_os_name", optional(current.host.os_name.clone()));
        set("toha_host_os_id", optional(current.host.os_id.clone()));
        set(
            "toha_host_os_id_like",
            Value::Array(
                current
                    .host
                    .os_id_like
                    .iter()
                    .map(|s| Value::String(s.clone()))
                    .collect(),
            ),
        );
        set("toha_is_admin", Value::Bool(current.execution.is_admin));
        set(
            "toha_is_interactive",
            Value::Bool(current.execution.is_interactive),
        );
        let env = &current.environment;
        set("toha_env_user", optional(env.field(EnvField::User)));
        set("toha_env_hostname", optional(env.field(EnvField::Hostname)));
        set("toha_env_editor", optional(env.field(EnvField::Editor)));
        set("toha_env_shell", optional(env.field(EnvField::Shell)));
        set("toha_env_visual", optional(env.field(EnvField::Visual)));
        out.extend(self.recorded.clone());
    }
}

fn optional(value: Option<String>) -> Value {
    value.map(Value::String).unwrap_or(Value::Null)
}

/// The final Unicode component of a canonical target, or `None` for a
/// filesystem root, prefix, or non-Unicode final component.
fn target_name(path: &Path) -> Option<String> {
    match path.components().next_back() {
        Some(Component::Normal(name)) => name.to_str().map(str::to_owned),
        _ => None,
    }
}

/// The selected template's identity, assembled at the resolution boundary. A
/// name/alias/short-name selection carries the registry entry's effective alias
/// list and source; a folder, direct Git, or bundled selection carries `[]` and
/// `None`.
#[derive(Clone, Debug)]
pub struct SelectedTemplate {
    formal_name: String,
    short_name: String,
    aliases: Vec<String>,
    source: Option<String>,
}

impl SelectedTemplate {
    /// Construct a `SelectedTemplate` from its resolved names, aliases, and source.
    pub fn new(
        formal_name: String,
        short_name: String,
        aliases: Vec<String>,
        source: Option<String>,
    ) -> Self {
        Self {
            formal_name,
            short_name,
            aliases,
            source,
        }
    }
}

/// Host facts captured by the command adapter. Never fails template load,
/// interview, or planning.
#[derive(Clone, Debug)]
pub struct HostFacts {
    os: String,
    arch: String,
    os_name: Option<String>,
    os_id: Option<String>,
    os_id_like: Vec<String>,
}

impl HostFacts {
    /// Construct `HostFacts` from explicit OS, architecture, and distribution values.
    pub fn new(
        os: String,
        arch: String,
        os_name: Option<String>,
        os_id: Option<String>,
        os_id_like: Vec<String>,
    ) -> Self {
        Self {
            os,
            arch,
            os_name,
            os_id,
            os_id_like,
        }
    }

    /// Captures the Rust target OS/arch vocabulary and, on Linux, the
    /// `/etc/os-release` fallbacks. No file is executed and no subprocess runs.
    pub fn capture() -> Self {
        let (os_name, os_id, os_id_like) = if std::env::consts::OS == "linux" {
            match std::fs::read("/etc/os-release") {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => parse_os_release(&text),
                    Err(_) => (None, None, Vec::new()),
                },
                Err(_) => (None, None, Vec::new()),
            }
        } else {
            (None, None, Vec::new())
        };
        Self {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            os_name,
            os_id,
            os_id_like,
        }
    }

    fn wire(&self) -> HostFactsWire {
        HostFactsWire {
            os: self.os.clone(),
            arch: self.arch.clone(),
            os_name: self.os_name.clone(),
            os_id: self.os_id.clone(),
            os_id_like: self.os_id_like.clone(),
        }
    }

    fn from_wire(wire: HostFactsWire) -> Self {
        Self {
            os: wire.os,
            arch: wire.arch,
            os_name: wire.os_name,
            os_id: wire.os_id,
            os_id_like: wire.os_id_like,
        }
    }
}

/// Parses `/etc/os-release` content, returning `NAME`, `ID`, and `ID_LIKE`.
///
/// Accepts standard quoted and unquoted assignments, unescapes double-quoted
/// values without executing the file, and uses the last valid assignment for a
/// duplicate key. Empty `NAME`/`ID` become `None`; empty `ID_LIKE` becomes
/// `[]`. `ID_LIKE` is split on ASCII whitespace in source order.
pub(crate) fn parse_os_release(text: &str) -> (Option<String>, Option<String>, Vec<String>) {
    let mut name = None;
    let mut id = None;
    let mut id_like: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = unquote(raw.trim());
        match key {
            "NAME" => name = Some(value),
            "ID" => id = Some(value),
            "ID_LIKE" => {
                id_like = value.split_ascii_whitespace().map(str::to_owned).collect();
            }
            _ => {}
        }
    }
    (
        name.filter(|v| !v.is_empty()),
        id.filter(|v| !v.is_empty()),
        id_like,
    )
}

/// Unquotes an os-release value: double quotes honour `\\`, `\"`, `\$`, and
/// `` \` `` escapes; single quotes are literal; unquoted text is taken as is.
fn unquote(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if raw.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some(next @ ('\\' | '"' | '$' | '`')) => out.push(next),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else if raw.len() >= 2 && bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'' {
        raw[1..raw.len() - 1].to_owned()
    } else {
        raw.to_owned()
    }
}

/// Execution facts captured by the command adapter, frozen on resume.
#[derive(Clone, Copy, Debug)]
pub struct ExecutionFacts {
    is_admin: bool,
    is_interactive: bool,
}

impl ExecutionFacts {
    /// Construct `ExecutionFacts` from admin and interactivity flags.
    pub fn new(is_admin: bool, is_interactive: bool) -> Self {
        Self {
            is_admin,
            is_interactive,
        }
    }

    fn wire(&self) -> ExecutionFactsWire {
        ExecutionFactsWire {
            is_admin: self.is_admin,
            is_interactive: self.is_interactive,
        }
    }

    fn from_wire(wire: ExecutionFactsWire) -> Self {
        Self {
            is_admin: wire.is_admin,
            is_interactive: wire.is_interactive,
        }
    }
}

/// The five fixed environment names, used to read a captured snapshot field
/// without exposing the underlying struct.
#[derive(Clone, Copy)]
enum EnvField {
    User,
    Hostname,
    Editor,
    Shell,
    Visual,
}

/// The environment snapshot: either no captured values, or the closed set of
/// five optional plaintext values. Its `Debug` is redacted.
#[derive(Clone)]
pub enum EnvironmentSnapshot {
    /// No environment values were captured or admitted.
    Unavailable,
    /// The five fixed environment values were captured.
    Captured(FixedEnvironment),
}

impl EnvironmentSnapshot {
    fn field(&self, field: EnvField) -> Option<String> {
        match self {
            Self::Unavailable => None,
            Self::Captured(env) => env.field(field),
        }
    }

    fn wire(&self) -> EnvironmentWire {
        match self {
            Self::Unavailable => EnvironmentWire::Unavailable,
            Self::Captured(env) => EnvironmentWire::Captured {
                user: env.user.clone(),
                hostname: env.hostname.clone(),
                editor: env.editor.clone(),
                shell: env.shell.clone(),
                visual: env.visual.clone(),
            },
        }
    }

    fn from_wire(wire: EnvironmentWire) -> Self {
        match wire {
            EnvironmentWire::Unavailable => Self::Unavailable,
            EnvironmentWire::Captured {
                user,
                hostname,
                editor,
                shell,
                visual,
            } => Self::Captured(FixedEnvironment {
                user,
                hostname,
                editor,
                shell,
                visual,
            }),
        }
    }
}

impl std::fmt::Debug for EnvironmentSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Captured(_) => f.write_str("Captured(<redacted>)"),
        }
    }
}

/// The closed set of five optional fixed environment values. Absent, empty, or
/// non-Unicode input is `None`. Its `Debug` is redacted so captured values
/// never enter diagnostics, protocol output, logs, or evidence.
#[derive(Clone)]
pub struct FixedEnvironment {
    user: Option<String>,
    hostname: Option<String>,
    editor: Option<String>,
    shell: Option<String>,
    visual: Option<String>,
}

impl FixedEnvironment {
    /// Construct a `FixedEnvironment` from optional values for the five environment fields.
    pub fn new(
        user: Option<String>,
        hostname: Option<String>,
        editor: Option<String>,
        shell: Option<String>,
        visual: Option<String>,
    ) -> Self {
        Self {
            user,
            hostname,
            editor,
            shell,
            visual,
        }
    }

    fn field(&self, field: EnvField) -> Option<String> {
        match field {
            EnvField::User => self.user.clone(),
            EnvField::Hostname => self.hostname.clone(),
            EnvField::Editor => self.editor.clone(),
            EnvField::Shell => self.shell.clone(),
            EnvField::Visual => self.visual.clone(),
        }
    }
}

impl std::fmt::Debug for FixedEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FixedEnvironment(<redacted>)")
    }
}

/// A source of the five fixed environment values. The command adapter's
/// implementation reads the process environment and native hostname; tests and
/// direct callers supply their own.
pub trait FixedEnvironmentSource {
    /// Capture the five fixed environment values from the underlying source.
    fn capture(&mut self) -> FixedEnvironment;
}

/// One caller decision about environment access, combined with the immutable
/// analysis need by `admit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvironmentDecision {
    /// No access; project five nulls.
    Deny,
    /// Capture only when the loaded program references a fixed value.
    GrantIfNeeded,
    /// Stage without the flag: refuse if a need exists, else record unavailable.
    RequireStageGrant,
    /// Stage with the flag: capture all five once even without an initial need.
    CarryStageGrant,
}

impl EnvironmentDecision {
    /// The new-apply decision: capture when granted and the program needs a
    /// value; deny outright when the effective-trust gate does not hold.
    pub fn grant_if_needed(granted: bool) -> Self {
        if granted {
            Self::GrantIfNeeded
        } else {
            Self::Deny
        }
    }
}

/// The first deterministic location that references a fixed environment value,
/// carried by a refusal without any captured value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderOrigin {
    location: String,
}

impl RenderOrigin {
    /// Create a `RenderOrigin` from a template location description.
    pub fn new(location: impl Into<String>) -> Self {
        Self {
            location: location.into(),
        }
    }

    /// Return the template location string.
    pub fn location(&self) -> &str {
        &self.location
    }
}

impl std::fmt::Display for RenderOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.location)
    }
}

/// The immutable analysis result: whether the loaded render program can observe
/// any fixed environment value, and the first location that does. This is the
/// private analysis mask; it is not exposed to callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvironmentNeed {
    /// The template does not reference any fixed environment value.
    None,
    /// The template references a fixed environment value at the given origin.
    Needed(RenderOrigin),
}

/// A failure to admit environment access. Only [`Self::TrustRequired`] maps to a
/// stage trust refusal; any other fault retains its typed detail.
#[derive(Debug, thiserror::Error)]
pub enum EnvironmentAdmissionError {
    /// Template references a fixed environment value without stage trust.
    #[error("environment access at {reference} requires stage trust")]
    TrustRequired {
        /// First template location that requires stage trust.
        reference: RenderOrigin,
    },
}

/// Combines the immutable analysis need with one caller decision, capturing the
/// closed five-value snapshot exactly once when granted and never otherwise.
pub(crate) fn admit(
    need: &EnvironmentNeed,
    decision: EnvironmentDecision,
    source: &mut impl FixedEnvironmentSource,
) -> Result<EnvironmentSnapshot, EnvironmentAdmissionError> {
    let has_need = matches!(need, EnvironmentNeed::Needed(_));
    match decision {
        EnvironmentDecision::Deny => Ok(EnvironmentSnapshot::Unavailable),
        EnvironmentDecision::CarryStageGrant => Ok(EnvironmentSnapshot::Captured(source.capture())),
        EnvironmentDecision::GrantIfNeeded if has_need => {
            Ok(EnvironmentSnapshot::Captured(source.capture()))
        }
        EnvironmentDecision::GrantIfNeeded => Ok(EnvironmentSnapshot::Unavailable),
        EnvironmentDecision::RequireStageGrant => match need {
            EnvironmentNeed::Needed(origin) => Err(EnvironmentAdmissionError::TrustRequired {
                reference: origin.clone(),
            }),
            EnvironmentNeed::None => Ok(EnvironmentSnapshot::Unavailable),
        },
    }
}

/// The versioned staged wire for the invocation context. Separate from the live
/// domain carrier; it duplicates neither the target nor the formal name.
#[derive(Serialize, Deserialize, Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum InvocationContextWire {
    Legacy,
    Current {
        short_name: String,
        aliases: Vec<String>,
        source: Option<String>,
        host: HostFactsWire,
        execution: ExecutionFactsWire,
        environment: EnvironmentWire,
    },
}

impl std::fmt::Debug for InvocationContextWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Legacy => f.write_str("Legacy"),
            Self::Current { .. } => f.write_str("Current { <redacted> }"),
        }
    }
}

impl Default for InvocationContextWire {
    /// A staged record with no context field deserializes as legacy.
    fn default() -> Self {
        Self::Legacy
    }
}

impl InvocationContextWire {
    /// Whether this is the legacy projection. A legacy context is not
    /// serialized, so a record written by [`super::staging::StagedRecord::new`]
    /// stays byte-compatible with a pre-context record.
    pub(crate) fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct HostFactsWire {
    os: String,
    arch: String,
    os_name: Option<String>,
    os_id: Option<String>,
    os_id_like: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub(crate) struct ExecutionFactsWire {
    is_admin: bool,
    is_interactive: bool,
}

/// The staged environment wire. Its `Debug` is redacted.
#[derive(Serialize, Deserialize, Clone)]
pub(crate) enum EnvironmentWire {
    Unavailable,
    Captured {
        user: Option<String>,
        hostname: Option<String>,
        editor: Option<String>,
        shell: Option<String>,
        visual: Option<String>,
    },
}

impl std::fmt::Debug for EnvironmentWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Captured { .. } => f.write_str("Captured { <redacted> }"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A fixed-value source that counts captures and returns generic values, so
    /// tests can assert the exact number of reads.
    #[derive(Default)]
    struct SpySource {
        captures: Cell<u32>,
    }
    impl FixedEnvironmentSource for &SpySource {
        fn capture(&mut self) -> FixedEnvironment {
            self.captures.set(self.captures.get() + 1);
            FixedEnvironment::new(
                Some("sample-user".into()),
                Some("sample-host".into()),
                Some("sample-editor".into()),
                None,
                None,
            )
        }
    }

    fn origin() -> RenderOrigin {
        RenderOrigin::new("interview[0].prompt")
    }

    #[test]
    fn admit_matrix_captures_exactly_once_when_granted() {
        // none + Deny/GrantIfNeeded/RequireStageGrant -> Unavailable, zero reads.
        for decision in [
            EnvironmentDecision::Deny,
            EnvironmentDecision::GrantIfNeeded,
            EnvironmentDecision::RequireStageGrant,
        ] {
            let spy = SpySource::default();
            let snapshot = admit(&EnvironmentNeed::None, decision, &mut &spy).unwrap();
            assert!(matches!(snapshot, EnvironmentSnapshot::Unavailable));
            assert_eq!(spy.captures.get(), 0, "{decision:?} read a value");
        }
        // none + CarryStageGrant -> Captured, exactly one read.
        let spy = SpySource::default();
        let snapshot = admit(
            &EnvironmentNeed::None,
            EnvironmentDecision::CarryStageGrant,
            &mut &spy,
        )
        .unwrap();
        assert!(matches!(snapshot, EnvironmentSnapshot::Captured(_)));
        assert_eq!(spy.captures.get(), 1);
        // present + Deny -> Unavailable, zero reads.
        let spy = SpySource::default();
        let snapshot = admit(
            &EnvironmentNeed::Needed(origin()),
            EnvironmentDecision::Deny,
            &mut &spy,
        )
        .unwrap();
        assert!(matches!(snapshot, EnvironmentSnapshot::Unavailable));
        assert_eq!(spy.captures.get(), 0);
        // present + GrantIfNeeded/CarryStageGrant -> Captured, one read.
        for decision in [
            EnvironmentDecision::GrantIfNeeded,
            EnvironmentDecision::CarryStageGrant,
        ] {
            let spy = SpySource::default();
            let snapshot = admit(&EnvironmentNeed::Needed(origin()), decision, &mut &spy).unwrap();
            assert!(matches!(snapshot, EnvironmentSnapshot::Captured(_)));
            assert_eq!(spy.captures.get(), 1, "{decision:?}");
        }
        // present + RequireStageGrant -> TrustRequired, zero reads, carries origin.
        let spy = SpySource::default();
        let error = admit(
            &EnvironmentNeed::Needed(origin()),
            EnvironmentDecision::RequireStageGrant,
            &mut &spy,
        )
        .unwrap_err();
        let EnvironmentAdmissionError::TrustRequired { reference } = error;
        assert_eq!(reference, origin());
        assert_eq!(spy.captures.get(), 0);
    }

    #[test]
    fn parse_os_release_reads_name_id_and_id_like() {
        let text = "\
# a comment
NAME=\"Sample Linux\"
ID=sample
ID_LIKE=\"debian ubuntu\"
";
        let (name, id, id_like) = parse_os_release(text);
        assert_eq!(name.as_deref(), Some("Sample Linux"));
        assert_eq!(id.as_deref(), Some("sample"));
        assert_eq!(id_like, vec!["debian".to_owned(), "ubuntu".to_owned()]);
    }

    #[test]
    fn parse_os_release_last_assignment_wins_and_empties_are_none() {
        let (name, id, id_like) =
            parse_os_release("NAME=first\nNAME=second\nID=\"\"\nID_LIKE=\"\"");
        assert_eq!(name.as_deref(), Some("second"));
        assert_eq!(id, None);
        assert!(id_like.is_empty());
    }

    #[test]
    fn parse_os_release_unescapes_double_quotes_without_executing() {
        let (name, _, _) = parse_os_release(r#"NAME="a \"b\" \\ \$c""#);
        assert_eq!(name.as_deref(), Some(r#"a "b" \ $c"#));
    }

    #[test]
    fn absent_or_malformed_os_release_yields_all_unavailable() {
        let (name, id, id_like) = parse_os_release("garbage-with-no-assignments\n\n");
        assert_eq!(name, None);
        assert_eq!(id, None);
        assert!(id_like.is_empty());
    }

    fn current_context() -> InvocationContext {
        let target = crate::staging::canonical_target(std::path::Path::new(".")).unwrap();
        InvocationContext::new(
            target,
            SelectedTemplate::new(
                "github.com/acme/widget".into(),
                "widget".into(),
                vec!["w".into()],
                Some("https://example.invalid/widget".into()),
            ),
            HostFacts::new(
                "linux".into(),
                "x86_64".into(),
                Some("Sample Linux".into()),
                Some("sample".into()),
                vec!["debian".into()],
            ),
            ExecutionFacts::new(true, false),
            EnvironmentSnapshot::Captured(FixedEnvironment::new(
                Some("sample-user".into()),
                None,
                Some("hx".into()),
                None,
                None,
            )),
        )
        .unwrap()
    }

    #[test]
    fn current_context_projects_all_seventeen_names() {
        let mut out = BTreeMap::new();
        current_context().project(&mut out);
        for name in RESERVED_NAMES {
            assert!(out.contains_key(name), "missing {name}");
        }
        assert_eq!(out.len(), 17);
        assert_eq!(out["toha_template_name"], Value::String("widget".into()));
        assert_eq!(out["toha_is_admin"], Value::Bool(true));
        assert_eq!(out["toha_is_interactive"], Value::Bool(false));
        assert_eq!(out["toha_env_user"], Value::String("sample-user".into()));
        // Unavailable fixed values and an absent host field project null.
        assert_eq!(out["toha_env_hostname"], Value::Null);
        assert_eq!(out["toha_env_shell"], Value::Null);
        assert_eq!(
            out["toha_template_aliases"],
            Value::Array(vec![Value::String("w".into())])
        );
    }

    #[test]
    fn version_projection_follows_the_namespace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("template")).unwrap();
        std::fs::write(dir.path().join("template.yml"), "name: w\nversion: 2.0.0\n").unwrap();
        let template = crate::Template::load(dir.path()).unwrap();
        let project = |context: &InvocationContext| {
            let mut out = BTreeMap::new();
            context.project_versions(&template, &mut out);
            out
        };
        let previous = PreviousApplication::new(
            true,
            Some(crate::TemplateVersion::parse("1.0.0").unwrap()),
            BTreeMap::from([
                ("level".to_owned(), Value::String("tracked".into())),
                ("retired".to_owned(), Value::Null),
            ]),
        );
        let current = project(&current_context().with_previous(previous.clone()));
        assert_eq!(
            current["toha_template_version"],
            Value::String("2.0.0".into())
        );
        assert_eq!(
            current["toha_previous"],
            serde_json::json!({
                "exists": true,
                "version": "1.0.0",
                "answers": { "level": "tracked", "retired": null }
            })
        );
        let debug = format!("{previous:?}");
        assert!(
            debug.contains("level") && !debug.contains("tracked"),
            "answer values stay out of Debug: {debug}"
        );
        let fresh = project(&current_context());
        assert_eq!(
            fresh["toha_previous"],
            serde_json::json!({ "exists": false, "version": null, "answers": {} })
        );
        assert!(
            project(&current_context().with_original_namespace()).is_empty(),
            "an entry recorded before the built-ins renders without them"
        );
        let target = crate::staging::canonical_target(std::path::Path::new(".")).unwrap();
        assert!(project(&InvocationContext::legacy(target)).is_empty());
    }

    #[test]
    fn legacy_context_projects_no_reserved_names() {
        let target = crate::staging::canonical_target(std::path::Path::new(".")).unwrap();
        let mut out = BTreeMap::new();
        InvocationContext::legacy(target).project(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn environment_and_wire_debug_are_redacted() {
        let env = EnvironmentSnapshot::Captured(FixedEnvironment::new(
            Some("secret-user".into()),
            Some("secret-host".into()),
            None,
            None,
            None,
        ));
        let rendered = format!("{env:?}");
        assert!(!rendered.contains("secret-user"));
        assert!(!rendered.contains("secret-host"));
        let wire = env.wire();
        assert!(!format!("{wire:?}").contains("secret"));
    }

    #[test]
    fn context_round_trips_through_wire() {
        let context = current_context();
        let (target, formal, wire) = context.staged_parts();
        assert_eq!(formal.as_deref(), Some("github.com/acme/widget"));
        let restored = InvocationContext::from_wire(target, &formal.unwrap(), wire);
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        context.project(&mut before);
        restored.project(&mut after);
        assert_eq!(before, after);
    }

    #[test]
    fn empty_identity_is_rejected() {
        let target = crate::staging::canonical_target(std::path::Path::new(".")).unwrap();
        let result = InvocationContext::new(
            target,
            SelectedTemplate::new(String::new(), "x".into(), vec![], None),
            HostFacts::new("linux".into(), "x86_64".into(), None, None, vec![]),
            ExecutionFacts::new(false, true),
            EnvironmentSnapshot::Unavailable,
        );
        assert!(matches!(result, Err(ContextError::EmptyFormalName)));
    }
}
