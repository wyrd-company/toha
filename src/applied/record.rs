// ---
// relationships:
//   implements: applied-record
// ---
//! The applied record read boundary and its application model.
use crate::plan::TargetPath;
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The line 1 schema identifier. A published line is immutable.
pub const SCHEMA_ID: &str = "https://wyrd.foo/toha/schemas/applied-record/1";
/// The line 1 schema source.
pub const SCHEMA: &str = include_str!("../../docs/specifications/applied-record.1.schema.yml");
/// The line 2 schema identifier. Line 2 adds the optional `template_version`
/// and `render_inputs` members to each application.
pub const SCHEMA_ID_2: &str = "https://wyrd.foo/toha/schemas/applied-record/2";
/// The line 2 schema source.
pub const SCHEMA_2: &str = include_str!("../../docs/specifications/applied-record.2.schema.yml");

/// A published schema line of the applied record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RecordLine {
    #[default]
    One,
    Two,
}

impl RecordLine {
    fn of(schema: &str) -> Option<Self> {
        match schema {
            SCHEMA_ID => Some(Self::One),
            SCHEMA_ID_2 => Some(Self::Two),
            _ => None,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::One => SCHEMA_ID,
            Self::Two => SCHEMA_ID_2,
        }
    }
}

/// A repository-relative path: the forward-slash form git reports, `.` for the
/// repository root. It is always relative, never enters `.git`, and never
/// escapes the repository with `..`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoPath(String);

impl RepoPath {
    /// The repository root.
    pub fn root() -> Self {
        Self(".".to_owned())
    }

    /// Parse a repository-relative path. `.` and the empty string both name the
    /// root. Any other value must be a clean relative path.
    pub fn parse(text: &str) -> Result<Self, RecordError> {
        if text.is_empty() || text == "." {
            return Ok(Self::root());
        }
        // A non-root repo path obeys the same rules a target path does.
        TargetPath::parse(text).map_err(|message| RecordError::Path {
            path: text.to_owned(),
            message,
        })?;
        Ok(Self(text.replace('\\', "/")))
    }

    /// Whether this path names the repository root.
    pub fn is_root(&self) -> bool {
        self.0 == "."
    }

    /// Returns the repository-relative path as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A resolved 40-hex git commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitId(String);

impl CommitId {
    /// Parse a lowercase 40-hex commit id.
    pub fn parse(text: &str) -> Result<Self, RecordError> {
        let ok = text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit());
        if ok {
            Ok(Self(text.to_ascii_lowercase()))
        } else {
            Err(RecordError::Commit(text.to_owned()))
        }
    }

    /// Returns the lowercase 40-hex commit id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A lowercase SHA-256 content identity, distinct from a Git object id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentDigest(String);

impl ContentDigest {
    /// Parses a lowercase 64-hex SHA-256 content digest.
    pub fn parse(text: &str) -> Result<Self, RecordError> {
        if text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            Ok(Self(text.to_owned()))
        } else {
            Err(RecordError::ContentDigest(text.to_owned()))
        }
    }

    /// Returns the lowercase SHA-256 digest as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The template revision a application was built at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revision {
    /// A git-addressed template resolved to this commit.
    Commit(CommitId),
    /// Content-addressed template bytes; never a Git object id.
    Content(ContentDigest),
    /// A folder template, which has no commit.
    Unversioned,
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Commit(id) => f.write_str(id.as_str()),
            Self::Content(digest) => f.write_str(digest.as_str()),
            Self::Unversioned => f.write_str("unversioned"),
        }
    }
}

/// The instant every render of a project uses, frozen at the first application so a
/// template that renders a date stays byte-stable across updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenNow(jiff::ZonedDateTime, String);

impl FrozenNow {
    /// Wrap a zoned instant.
    pub fn new(instant: jiff::ZonedDateTime) -> Self {
        let text = instant.to_string();
        Self(instant, text)
    }

    /// Parses a zoned date-time string into a frozen instant.
    pub fn parse(text: &str) -> Result<Self, RecordError> {
        text.parse::<jiff::ZonedDateTime>()
            .map(|instant| Self(instant, text.to_owned()))
            .map_err(|_| RecordError::Instant(text.to_owned()))
    }

    /// Returns the underlying zoned date-time value.
    pub fn get(&self) -> &jiff::ZonedDateTime {
        &self.0
    }
}

impl fmt::Display for FrozenNow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.1)
    }
}

/// What Toha owns at one captured path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A whole file Toha owns.
    Toha,
    /// A file Toha edits inside, owning the listed region keys and JSON paths.
    Edit {
        /// Region keys owned by Toha in this file.
        regions: Vec<String>,
        /// JSON paths owned by Toha in this file.
        values: Vec<String>,
    },
    /// A file a hook created or changed.
    Hook,
}

/// One entry in an application's `paths`: a captured file and what Toha owns there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathOwnership {
    path: TargetPath,
    origin: Origin,
    blob: Option<gix::ObjectId>,
    mode: Option<gix::objs::tree::EntryKind>,
}

impl PathOwnership {
    /// A captured path with its ownership.
    pub fn new(path: TargetPath, origin: Origin) -> Self {
        Self {
            path,
            origin,
            blob: None,
            mode: None,
        }
    }

    /// Attaches the captured git blob object id when the origin is not `Origin::Edit`.
    pub fn with_blob(mut self, blob: gix::ObjectId) -> Self {
        if !matches!(self.origin, Origin::Edit { .. }) {
            self.blob = Some(blob);
        }
        self
    }
    /// Attaches the captured git tree entry mode when the origin is not `Origin::Edit`.
    pub fn with_mode(mut self, mode: gix::objs::tree::EntryKind) -> Self {
        if !matches!(self.origin, Origin::Edit { .. }) {
            self.mode = Some(mode);
        }
        self
    }
    /// Returns the captured git tree entry mode, if recorded.
    pub fn mode(&self) -> Option<gix::objs::tree::EntryKind> {
        self.mode
    }
    /// Returns the captured git blob object id, if recorded.
    pub fn blob(&self) -> Option<gix::ObjectId> {
        self.blob
    }

    /// Returns the target-relative path of this entry.
    pub fn path(&self) -> &TargetPath {
        &self.path
    }

    /// Returns the ownership origin recorded for this path.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }
}

/// Inputs a historical render reads that the rest of the entry does not hold.
/// Recorded only for a reproducible revision (a Git commit or content digest).
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct RenderInputs {
    /// `projection: 2`: the entry rendered with the version built-ins
    /// projected. An entry without it is restored with its original namespace.
    pub(crate) projection: bool,
    /// The previous application as this render read it.
    pub(crate) previous: Option<PreviousInputs>,
    /// Skipped answers taken from the default bank that a compiled surface
    /// can read, keyed by question id. A missing key renders the template's
    /// own default; an explicit null is the empty answer.
    pub(crate) skipped: Option<BTreeMap<String, Value>>,
}

/// Answer values stay out of diagnostics: only their ids are shown.
impl std::fmt::Debug for RenderInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderInputs")
            .field("projection", &self.projection)
            .field("previous", &self.previous)
            .field(
                "skipped_ids",
                &self
                    .skipped
                    .as_ref()
                    .map(|skipped| skipped.keys().collect::<Vec<_>>()),
            )
            .finish()
    }
}

/// The `toha_previous` members a render read.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct PreviousInputs {
    /// Whether a previous application existed, when the render could read it.
    pub(crate) exists: Option<bool>,
    /// `Some(None)` records an explicit null: the previous application declared
    /// no version, or there was none.
    pub(crate) version: Option<Option<crate::TemplateVersion>>,
    /// The previous application's raw recorded answers, saved when a render
    /// could read the map.
    pub(crate) answers: Option<BTreeMap<String, Value>>,
}

impl std::fmt::Debug for PreviousInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviousInputs")
            .field("exists", &self.exists)
            .field("version", &self.version)
            .field(
                "answer_ids",
                &self
                    .answers
                    .as_ref()
                    .map(|answers| answers.keys().collect::<Vec<_>>()),
            )
            .finish()
    }
}

impl RenderInputs {
    fn to_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        if self.projection {
            value.insert("projection".into(), json!(2));
        }
        if let Some(previous) = &self.previous {
            let mut member = serde_json::Map::new();
            if let Some(exists) = previous.exists {
                member.insert("exists".into(), json!(exists));
            }
            if let Some(version) = &previous.version {
                member.insert(
                    "version".into(),
                    json!(version.as_ref().map(ToString::to_string)),
                );
            }
            if let Some(answers) = &previous.answers {
                member.insert("answers".into(), json!(answers));
            }
            value.insert("previous".into(), Value::Object(member));
        }
        if let Some(skipped) = &self.skipped {
            value.insert("skipped".into(), json!(skipped));
        }
        Value::Object(value)
    }

    fn from_wire(wire: RenderInputsWire) -> Result<Self, RecordError> {
        let previous = match wire.previous {
            None => None,
            Some(previous) => Some(PreviousInputs {
                exists: previous.exists,
                version: match previous.version {
                    None => None,
                    Some(None) => Some(None),
                    Some(Some(text)) => Some(Some(parse_version(
                        &text,
                        "/render_inputs/previous/version",
                    )?)),
                },
                answers: previous.answers,
            }),
        };
        Ok(Self {
            projection: wire.projection.is_some(),
            previous,
            skipped: wire.skipped,
        })
    }
}

/// A recorded version the schema pattern admitted but SemVer refuses, such as
/// a component beyond 64 bits, fails at its JSON pointer within the entry.
fn parse_version(text: &str, pointer: &str) -> Result<crate::TemplateVersion, RecordError> {
    crate::TemplateVersion::parse(text).map_err(|_| RecordError::Schema(pointer.to_owned()))
}

/// One application in the committed record. Rendered file entries are transient;
/// only the recorded ownership and object ids cross the JSON boundary.
#[derive(Clone, PartialEq, Eq)]
pub struct Application {
    template: String,
    source: String,
    revision: Revision,
    target: RepoPath,
    generated: FrozenNow,
    /// Part names selected for this application.
    pub parts: Vec<String>,
    /// Recorded interview answers keyed by question id.
    pub answers: BTreeMap<String, Value>,
    /// Recorded context values keyed by variable name.
    pub context: BTreeMap<String, Value>,
    paths: Vec<PathOwnership>,
    pub(crate) files: BTreeMap<String, (gix::ObjectId, gix::objs::tree::EntryKind)>,
    /// Marker syntax reconstructed from the recorded revision; never serialized.
    pub(crate) region_markers: BTreeMap<(String, String), crate::inject::MarkerStyle>,
    /// The template's declared version, absent when it declared none.
    template_version: Option<crate::TemplateVersion>,
    /// Historical render inputs; absent for an unversioned revision and for an
    /// entry whose render read no version built-in or skipped input.
    pub(crate) render_inputs: Option<RenderInputs>,
    /// Whether this captured render read a version built-in, which selects line
    /// 2 even when no line 2 member is written. Never serialized: a record read
    /// at line 2 keeps its line.
    pub(crate) reads_builtins: bool,
}

impl fmt::Debug for Application {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Application")
            .field("template", &self.template)
            .field("target", &self.target)
            .field("revision", &self.revision)
            .field("template_version", &self.template_version)
            .field("answer_ids", &self.answers.keys().collect::<Vec<_>>())
            .field("context_names", &self.context.keys().collect::<Vec<_>>())
            .field("render_inputs", &self.render_inputs.is_some())
            .field("paths", &self.paths)
            .finish()
    }
}

impl Application {
    /// Creates a new application entry from its template identity, inputs, and owned paths.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        template: String,
        revision: Revision,
        target: RepoPath,
        generated: FrozenNow,
        answers: BTreeMap<String, Value>,
        context: BTreeMap<String, Value>,
        parts: Vec<String>,
        paths: Vec<PathOwnership>,
    ) -> Self {
        Self {
            source: source_identity(&template).to_owned(),
            template,
            revision,
            target,
            generated,
            answers,
            context,
            parts,
            paths,
            files: BTreeMap::new(),
            region_markers: BTreeMap::new(),
            template_version: None,
            render_inputs: None,
            reads_builtins: false,
        }
    }

    /// The template version this application declared, or `None` when its
    /// template declared none.
    pub fn template_version(&self) -> Option<&crate::TemplateVersion> {
        self.template_version.as_ref()
    }

    pub(crate) fn with_template_version(mut self, version: Option<crate::TemplateVersion>) -> Self {
        self.template_version = version;
        self
    }

    /// Whether this entry needs applied-record line 2.
    pub(crate) fn needs_line_2(&self) -> bool {
        self.template_version.is_some() || self.render_inputs.is_some() || self.reads_builtins
    }
    pub(crate) fn region_marker(&self, path: &TargetPath, key: &str) -> crate::inject::MarkerStyle {
        self.region_markers
            .get(&(path.to_string(), key.to_owned()))
            .cloned()
            .unwrap_or_else(|| {
                crate::inject::MarkerStyle::infer(path)
                    .unwrap_or(crate::inject::MarkerStyle::line("#"))
            })
    }
    /// Returns the formal template reference string.
    pub fn template(&self) -> &str {
        &self.template
    }
    /// Returns the normalized template source identity.
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Returns the template revision recorded for this application.
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    /// Returns the target directory path relative to the repository root.
    pub fn target(&self) -> &RepoPath {
        &self.target
    }
    /// Returns the frozen render timestamp for this application.
    pub fn generated(&self) -> &FrozenNow {
        &self.generated
    }
    /// Returns the captured path ownership entries for this application.
    pub fn paths(&self) -> &[PathOwnership] {
        &self.paths
    }
    /// Returns the recorded answers wrapped as a single submission map.
    pub fn submissions(&self) -> Vec<IndexMap<String, Value>> {
        vec![
            self.answers
                .iter()
                .map(|(id, v)| (id.clone(), v.clone()))
                .collect(),
        ]
    }
    /// Serializes this application entry to its JSON value representation.
    pub fn to_value(&self) -> Value {
        let mut paths = serde_json::Map::new();
        for entry in &self.paths {
            let value = match entry.origin() {
                Origin::Toha => {
                    json!({"origin":"toha", "blob":entry.blob.map(|b| b.to_string()), "mode":entry.mode.map(mode_string)})
                }
                Origin::Hook => {
                    json!({"origin":"hook", "blob":entry.blob.map(|b| b.to_string()), "mode":entry.mode.map(mode_string)})
                }
                Origin::Edit { regions, values } => {
                    json!({"origin":"edit", "regions":regions,"values":values})
                }
            };
            paths.insert(entry.path.to_string(), value);
        }
        let mut value = json!({
            "target":self.target.as_str(), "template":self.template, "source":self.source,
            "commit":match &self.revision { Revision::Commit(c)=>Some(c.as_str()), _=>None },
            "generated":self.generated.to_string(), "parts":self.parts,
            "answers":self.answers, "context":self.context, "paths":paths
        });
        if let Revision::Content(digest) = &self.revision {
            value["content_digest"] = json!(digest.as_str());
        }
        if let Some(version) = &self.template_version {
            value["template_version"] = json!(version.to_string());
        }
        if let Some(inputs) = &self.render_inputs {
            value["render_inputs"] = inputs.to_value();
        }
        value
    }
    fn from_value(value: &Value) -> Result<Self, RecordError> {
        let wire: ApplicationWire =
            serde_json::from_value(value.clone()).map_err(RecordError::Json)?;
        if source_identity(&wire.template) != wire.source {
            return Err(RecordError::Source {
                template: wire.template,
                declared: wire.source,
            });
        }
        let revision = match (wire.commit, wire.content_digest) {
            (Some(commit), None) => Revision::Commit(CommitId::parse(&commit)?),
            (None, Some(digest)) => Revision::Content(ContentDigest::parse(&digest)?),
            (None, None) => Revision::Unversioned,
            _ => return Err(RecordError::ConflictingRevision),
        };
        let mut paths = Vec::new();
        for (raw, entry) in wire.paths {
            let path = TargetPath::parse(&raw).map_err(|message| RecordError::Path {
                path: raw.clone(),
                message,
            })?;
            let origin = match entry.origin.as_str() {
                "toha" => Origin::Toha,
                "hook" => Origin::Hook,
                _ => Origin::Edit {
                    regions: entry.regions,
                    values: entry.values,
                },
            };
            let mut owned = PathOwnership::new(path, origin);
            if let Some(blob) = entry.blob {
                owned =
                    owned.with_blob(gix::ObjectId::from_hex(blob.as_bytes()).map_err(git_error)?);
            }
            if let Some(mode) = entry.mode {
                owned = owned.with_mode(match mode.as_str() {
                    "100644" => gix::objs::tree::EntryKind::Blob,
                    "100755" => gix::objs::tree::EntryKind::BlobExecutable,
                    "120000" => gix::objs::tree::EntryKind::Link,
                    _ => unreachable!("schema checked"),
                });
            }
            paths.push(owned);
        }
        let template_version = wire
            .template_version
            .as_deref()
            .map(|text| parse_version(text, "/template_version"))
            .transpose()?;
        let render_inputs = wire
            .render_inputs
            .map(RenderInputs::from_wire)
            .transpose()?;
        let mut application = Self::new(
            wire.template,
            revision,
            RepoPath::parse(&wire.target)?,
            FrozenNow::parse(&wire.generated)?,
            wire.answers,
            wire.context,
            wire.parts,
            paths,
        )
        .with_template_version(template_version);
        application.render_inputs = render_inputs;
        Ok(application)
    }
}
#[derive(Deserialize)]
struct ApplicationWire {
    template: String,
    source: String,
    commit: Option<String>,
    content_digest: Option<String>,
    target: String,
    generated: String,
    parts: Vec<String>,
    answers: BTreeMap<String, Value>,
    context: BTreeMap<String, Value>,
    paths: BTreeMap<String, PathWire>,
    template_version: Option<String>,
    render_inputs: Option<RenderInputsWire>,
}
#[derive(Deserialize)]
struct RenderInputsWire {
    projection: Option<u8>,
    previous: Option<PreviousWire>,
    skipped: Option<BTreeMap<String, Value>>,
}
#[derive(Deserialize)]
struct PreviousWire {
    exists: Option<bool>,
    /// Absent, an explicit null, or a version string.
    #[serde(default, deserialize_with = "present")]
    version: Option<Option<String>>,
    answers: Option<BTreeMap<String, Value>>,
}
/// Distinguishes a present null from an absent member.
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}
#[derive(Deserialize)]
struct PathWire {
    origin: String,
    blob: Option<String>,
    mode: Option<String>,
    #[serde(default)]
    regions: Vec<String>,
    #[serde(default)]
    values: Vec<String>,
}

fn mode_string(mode: gix::objs::tree::EntryKind) -> &'static str {
    match mode {
        gix::objs::tree::EntryKind::Blob => "100644",
        gix::objs::tree::EntryKind::BlobExecutable => "100755",
        gix::objs::tree::EntryKind::Link => "120000",
        gix::objs::tree::EntryKind::Tree => "040000",
        gix::objs::tree::EntryKind::Commit => "160000",
    }
}

/// A validated record. Unknown members follow the published line's schema.
#[derive(Debug, Clone, Default)]
pub struct AppliedRecord {
    applications: Vec<Application>,
    /// The line the file declared when read. A write never lowers it.
    line: RecordLine,
}
impl AppliedRecord {
    /// Parses a record and validates it against the schema line its `$schema`
    /// declares. An unsupported `$schema` fails at `/$schema`.
    pub fn parse(bytes: &[u8]) -> Result<Self, RecordError> {
        let value: Value = serde_json::from_slice(bytes).map_err(RecordError::Json)?;
        let line = value
            .get("$schema")
            .and_then(Value::as_str)
            .and_then(RecordLine::of)
            .ok_or_else(|| RecordError::Schema("/$schema".to_owned()))?;
        validate_schema(&value, line)?;
        let mut applications = Vec::new();
        let mut pairs = BTreeSet::new();
        for (index, app) in value["applications"]
            .as_array()
            .expect("schema checked")
            .iter()
            .enumerate()
        {
            let app = Application::from_value(app).map_err(|error| match error {
                RecordError::Schema(pointer) => {
                    RecordError::Schema(format!("/applications/{index}{pointer}"))
                }
                error => error,
            })?;
            if !pairs.insert((app.target.clone(), app.source.clone())) {
                return Err(RecordError::Duplicate);
            }
            applications.push(app);
        }
        Ok(Self { applications, line })
    }
    /// Returns the application entries recorded in this file.
    pub fn applications(&self) -> &[Application] {
        &self.applications
    }
    /// Inserts or replaces the application matching the same target and source, keeping entries sorted.
    pub fn replace(&mut self, app: Application) {
        self.applications
            .retain(|a| a.target != app.target || a.source != app.source);
        self.applications.push(app);
        self.applications
            .sort_by(|a, b| (&a.target, &a.source).cmp(&(&b.target, &b.source)));
    }
    /// The schema line a write uses: line 2 once any entry declares a version,
    /// read a version built-in or saved render inputs, or when the record was
    /// already read at line 2; otherwise line 1.
    pub(crate) fn line(&self) -> RecordLine {
        if self.applications.iter().any(Application::needs_line_2) {
            RecordLine::Two
        } else {
            self.line
        }
    }
    /// Validates and serializes the applied record to pretty-printed JSON bytes with a trailing newline.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, RecordError> {
        let mut applications: Vec<_> = self.applications.iter().collect();
        applications.sort_by(|a, b| (&a.target, &a.source).cmp(&(&b.target, &b.source)));
        let line = self.line();
        let value = json!({"$schema":line.id(),"applications":applications.into_iter().map(Application::to_value).collect::<Vec<_>>()});
        validate_schema(&value, line)?;
        let mut bytes = serde_json::to_vec_pretty(&value).map_err(RecordError::Json)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}
fn validate_schema(value: &Value, line: RecordLine) -> Result<(), RecordError> {
    type Lock = std::sync::OnceLock<jsonschema::Validator>;
    static LINE_1: Lock = Lock::new();
    static LINE_2: Lock = Lock::new();
    let (lock, source) = match line {
        RecordLine::One => (&LINE_1, SCHEMA),
        RecordLine::Two => (&LINE_2, SCHEMA_2),
    };
    let validator = lock.get_or_init(|| {
        let schema: Value =
            serde_norway::from_str(source).expect("bundled applied record schema parses");
        jsonschema::validator_for(&schema).expect("bundled applied record schema compiles")
    });
    validator
        .validate(value)
        .map_err(|error| RecordError::Schema(error.instance_path().to_string()))
}

pub(crate) struct CapturedBlob {
    pub path: TargetPath,
    pub kind: gix::objs::tree::EntryKind,
    pub oid: gix::ObjectId,
}
fn git_error(err: impl fmt::Display) -> RecordError {
    RecordError::Git(err.to_string())
}
/// Extracts the versionless source identity from a formal template reference.
pub fn source_identity(formal: &str) -> String {
    if formal.starts_with('/')
        || formal.starts_with('\\')
        || (formal.as_bytes().get(1) == Some(&b':') && formal.as_bytes()[0].is_ascii_alphabetic())
    {
        return formal.to_owned();
    }
    let (address, path) = formal
        .split_once('#')
        .map_or((formal, None), |(a, p)| (a, Some(p)));
    let source = address.rsplit_once('@').map_or(address, |(s, _)| s);
    match path {
        Some(path) => format!("{source}#{path}"),
        None => source.to_owned(),
    }
}

/// Errors returned when parsing, validating, or reading an applied record.
#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    /// The record bytes are not valid JSON.
    #[error("applied record is not valid JSON (line {line}, column {column})", line=.0.line(), column=.0.column())]
    Json(#[source] serde_json::Error),
    /// The record fails JSON Schema validation at the given JSON pointer.
    #[error("applied record fails its schema at {0}")]
    Schema(String),
    /// The record contains more than one entry for the same target and source.
    #[error("applied record repeats a source and target pair")]
    Duplicate,
    /// The declared `source` field does not match the formal `template` reference.
    #[error("record source {declared} does not match template {template}")]
    Source {
        /// The formal template reference.
        template: String,
        /// The declared source identity.
        declared: String,
    },
    /// A recorded git commit id is not a valid 40-hex SHA-1.
    #[error("invalid template commit: {0}")]
    Commit(String),
    /// A recorded content digest is not a valid lowercase 64-hex SHA-256.
    #[error("invalid content digest: {0}")]
    ContentDigest(String),
    /// An application entry specifies both `commit` and `content_digest`.
    #[error("application cannot carry both a commit and content digest")]
    ConflictingRevision,
    /// A recorded render timestamp cannot be parsed.
    #[error("invalid render instant: {0}")]
    Instant(String),
    /// A recorded target or repository path is invalid.
    #[error("invalid record path {path}: {message}")]
    Path {
        /// The invalid path string.
        path: String,
        /// The validation error message.
        message: String,
    },
    /// No application entry was found for the requested template source.
    #[error("no application of {0}; use apply TEMPLATE PATH --baseline to re-baseline")]
    Unknown(String),
    /// Reading git state or files for the applied record failed.
    #[error("cannot read applied record: {0}")]
    Git(String),
}
