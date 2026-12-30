// ---
// relationships:
//   implements: project-updates
// ---
//! `apply --update --unanswered-only` through the binary: a batch holds only the
//! questions still open, and every supplied answer is used, asked again or
//! refused, on a dry run and on a write alike. `UpdateSession` keeps the same
//! promise over several submissions.

#[allow(dead_code)]
mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;
use toha::{
    Id, RawAnswer, RawAnswers,
    context::{FixedEnvironment, FixedEnvironmentSource, HostFacts},
    operations::{OperationError, SessionState},
    resolve::Paths,
    staging::{CanonicalTarget, StagedRecord, canonical_target},
    updates::{self, PrepareMode, SessionError, UpdateBase, UpdateSession},
};

/// The first revision: `detail` is asked only in `full` mode.
const RECORDED: &str = r#"
  - id: name
    type: text
    prompt: Name
    required: true
  - id: mode
    type: select
    prompt: Mode
    options: [full, brief]
    required: true
  - id: detail
    type: text
    prompt: Detail
    default: none
    when: "mode == 'full'"
"#;

struct Project {
    root: TempDir,
    formal: String,
}

impl Project {
    /// A committed project recorded from the [`RECORDED`] questions.
    fn new(answers: Value) -> Self {
        Self::in_root(tempfile::tempdir().unwrap(), RECORDED, answers)
    }

    /// The same in `root`, which can already hold project and template files.
    fn in_root(root: TempDir, questions: &str, answers: Value) -> Self {
        let template = root.path().join("template-source");
        std::fs::create_dir_all(template.join("template")).unwrap();
        std::fs::write(
            template.join("template/out.txt"),
            "{{ name }} {{ mode }} {{ detail }}\n",
        )
        .unwrap();
        write_questions(&template, questions);
        let target = root.path().join("project");
        std::fs::create_dir_all(&target).unwrap();
        git(&target, &["init", "--quiet"]);
        git(&target, &["config", "core.autocrlf", "false"]);
        git(&target, &["add", "."]);
        git(
            &target,
            &["commit", "--quiet", "--allow-empty", "-m", "seed"],
        );
        let formal = support::versioned_template(&template);
        let project = Self { root, formal };
        let (code, document) = project.run(&["--baseline"], answers);
        assert_eq!((code, &document["status"]), (0, &json!("applied")));
        git(&project.target(), &["add", "."]);
        git(&project.target(), &["commit", "--quiet", "-m", "baseline"]);
        project
    }

    fn target(&self) -> PathBuf {
        self.root.path().join("project")
    }

    /// Commit a new template revision with these questions.
    fn revise(&self, questions: &str) {
        write_questions(&self.root.path().join("template-source"), questions);
    }

    fn command(&self, options: &[&str], answers: Value) -> Command {
        let file = self.root.path().join("answers.json");
        let envelope = json!({ "template": self.formal, "answers": answers });
        std::fs::write(&file, envelope.to_string()).unwrap();
        let mut command = support::isolated_command(self.root.path());
        command
            .arg("apply")
            .arg(support::refresh_template(&self.formal))
            .arg(self.target())
            .args(options)
            .arg("--answers")
            .arg(&file);
        command
    }

    fn run(&self, options: &[&str], answers: Value) -> (i32, Value) {
        let output = self.command(options, answers).output().unwrap();
        // Exactly one conforming document, whatever the outcome.
        let document: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("one JSON document: {error}: {output:?}"));
        let schema = jsonschema::validator_for(toha::protocol::protocol_schema()).unwrap();
        if let Err(error) = schema.validate(&document) {
            panic!("{error}: {document}");
        }
        (output.status.code().unwrap(), document)
    }

    fn probe(&self, answers: Value) -> (i32, Value) {
        self.run(&["--update", "--unanswered-only", "--dry-run"], answers)
    }

    fn write(&self, answers: Value) -> (i32, Value) {
        self.run(&["--update", "--unanswered-only"], answers)
    }

    /// The probe and the write both report this document and change nothing.
    fn refused(&self, answers: Value) -> (i32, Value) {
        self.refused_with(&[], answers)
    }

    fn refused_with(&self, options: &[&str], answers: Value) -> (i32, Value) {
        let write = [&["--update", "--unanswered-only"], options].concat();
        let probe = [&write[..], &["--dry-run"]].concat();
        let before = self.state();
        let probed = self.run(&probe, answers.clone());
        assert_eq!(self.state(), before);
        let written = self.run(&write, answers);
        assert_eq!(self.state(), before);
        assert_eq!(probed, written);
        written
    }

    fn state(&self) -> (String, String, Vec<u8>) {
        (
            git(&self.target(), &["status", "--porcelain", "--ignored"]),
            git(&self.target(), &["rev-parse", "HEAD"]),
            std::fs::read(self.target().join(".git/index")).unwrap(),
        )
    }

    fn record(&self) -> String {
        std::fs::read_to_string(self.target().join(".toha.json")).unwrap()
    }

    fn output(&self) -> String {
        std::fs::read_to_string(self.target().join("out.txt")).unwrap()
    }
}

fn write_questions(template: &Path, questions: &str) {
    let schemas = match template.join("schemas").exists() {
        true => "schemas: schemas\n",
        false => "",
    };
    std::fs::write(
        template.join("template.yml"),
        format!("name: sample\ndescription: Sample\n{schemas}interview:{questions}"),
    )
    .unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn property_ids(document: &Value) -> Vec<&str> {
    let mut ids: Vec<_> = document["schema"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    ids.sort_unstable();
    ids
}

/// The recorded questions and `question`, which joins the batch of `name` and
/// `mode`: `detail` waits for the answer to `mode`.
fn added(question: &str) -> String {
    let at = RECORDED.find("  - id: detail").unwrap();
    let (first, rest) = RECORDED.split_at(at);
    format!("{first}{}\n{rest}", question.trim_matches('\n'))
}

const OWNER: &str = r#"
  - id: owner
    type: text
    prompt: Owner
    required: true
    validate:
      regex: '^[^\x{2028}\x{2029}!]+$'
  - id: team
    type: text
    prompt: Team
"#;

#[test]
fn a_mixed_batch_holds_only_the_open_questions_in_a_closed_schema() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(OWNER));

    // Without the flag the batch still repeats the recorded questions.
    let (code, open) = project.run(&["--update", "--dry-run"], json!({}));
    assert_eq!(code, 4);
    assert_eq!(property_ids(&open), ["mode", "name", "owner", "team"]);
    assert!(open["schema"].get("additionalProperties").is_none());

    let (code, document) = project.refused(json!({}));
    assert_eq!((code, &document["status"]), (4, &json!("questions")));
    assert_eq!(property_ids(&document), ["owner", "team"]);
    assert_eq!(document["schema"]["required"], json!(["owner"]));
    assert_eq!(document["schema"]["additionalProperties"], json!(false));
    assert!(document.get("errors").is_none(), "{document}");

    // A validly supplied answer leaves the batch too.
    project.revise(&added(&format!(
        "{OWNER}  - id: extra\n    type: confirm\n    prompt: Extra\n    required: true\n"
    )));
    let (code, document) = project.refused(json!({ "owner": "ann" }));
    assert_eq!(code, 4);
    assert_eq!(property_ids(&document), ["extra", "team"]);

    // The delta alone completes the update over the recorded answers.
    let answers = json!({ "owner": "ann", "extra": true });
    let (code, document) = project.probe(answers.clone());
    assert_eq!((code, &document["status"]), (0, &json!("planned")));
    let (code, document) = project.write(answers);
    assert_eq!((code, &document["status"]), (0, &json!("applied")));
    assert!(project.record().contains("\"owner\": \"ann\""));
    assert!(project.record().contains("\"name\": \"one\""));
}

#[test]
fn a_rust_scalar_escape_is_exported_as_an_ecma_pattern() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(OWNER));

    let (_, document) = project.probe(json!({}));
    assert_eq!(
        document["schema"]["properties"]["owner"]["pattern"],
        r"^[^\u{2028}\u{2029}!]+$"
    );

    // The template's own expression still checks the answer.
    let (code, document) = project.refused(json!({ "owner": "a\u{2028}b" }));
    assert_eq!(code, 4);
    assert_eq!(document["errors"]["owner"].as_array().unwrap().len(), 1);
}

#[test]
fn a_rejected_supplied_answer_is_asked_again_with_its_error() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(
        r#"
  - id: owner
    type: text
    prompt: Owner
    required: true
    validate:
      regex: '^[a-z]+$'
  - id: team
    type: text
    prompt: Team
    default: core
    validate:
      regex: '^[a-z]+$'
"#,
    ));
    // `team` is optional and would otherwise fall back to its default, and a
    // value of the wrong JSON type is a rejection like any other.
    for (answers, asked) in [
        (json!({ "owner": "ann!" }), vec!["owner", "team"]),
        (json!({ "owner": 7 }), vec!["owner", "team"]),
        (json!({ "owner": null }), vec!["owner", "team"]),
        (json!({ "owner": "ann", "team": "co re" }), vec!["team"]),
        (json!({ "owner": "ann", "team": true }), vec!["team"]),
    ] {
        let (code, document) = project.refused(answers.clone());
        assert_eq!((code, &document["status"]), (4, &json!("questions")));
        assert_eq!(property_ids(&document), asked, "{answers}");
        let errors = document["errors"].as_object().unwrap();
        assert_eq!(
            errors.keys().collect::<Vec<_>>(),
            [asked[0]],
            "{answers}: {document}"
        );
    }

    let (code, document) = project.write(json!({ "owner": "ann", "team": null }));
    assert_eq!((code, &document["status"]), (0, &json!("applied")));
}

#[test]
fn a_rejected_override_of_a_recorded_answer_is_asked_again() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(OWNER));
    let (code, document) = project.refused(json!({ "mode": "other", "owner": "ann" }));
    assert_eq!(code, 4);
    // `name` is recorded and `owner` is supplied; `team` was never answered.
    assert_eq!(property_ids(&document), ["mode", "team"]);
    assert!(document["errors"]["mode"].is_array());
    // The form offers the recorded answer, not the rejected one.
    assert_eq!(document["schema"]["properties"]["mode"]["default"], "brief");
}

#[test]
fn a_recorded_answer_the_new_revision_rejects_is_asked_again() {
    let project = Project::new(json!({ "name": "one", "mode": "full", "detail": "long text" }));
    // `detail` is optional; it now accepts one word. `mode` changes its type.
    project.revise(
        r#"
  - id: name
    type: text
    prompt: Name
    required: true
  - id: mode
    type: confirm
    prompt: Mode
  - id: detail
    type: text
    prompt: Detail
    validate:
      regex: '^[a-z]+$'
"#,
    );
    let (code, document) = project.refused(json!({}));
    assert_eq!(code, 4);
    assert_eq!(property_ids(&document), ["detail", "mode"]);
    assert!(document["errors"]["mode"].is_array(), "{document}");
    assert!(document["errors"]["detail"].is_array(), "{document}");

    let (code, _) = project.write(json!({ "mode": true, "detail": "short" }));
    assert_eq!(code, 0);
    assert_eq!(project.output(), "one True short\n");
}

#[test]
fn an_unknown_supplied_answer_is_refused_before_any_question() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(OWNER));
    for answers in [
        json!({ "ownr": "secret-value" }),
        json!({ "owner": "ann", "ownr": "secret-value" }),
    ] {
        let (code, document) = project.refused(answers);
        assert_eq!(code, 1);
        assert_eq!(document["status"], "error");
        assert_eq!(document["kind"], "input");
        assert_eq!(document["context"]["template"], project.formal);
        let message = document["message"].as_str().unwrap();
        assert!(message.contains("does not define: \"ownr\""), "{message}");
        assert!(!message.contains("secret-value"), "{message}");
    }
}

#[test]
fn a_skipped_supplied_answer_is_refused_and_never_recorded() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    // The value is refused whatever its type, on a complete update and on one
    // that still has questions, also when nothing else would change.
    for detail in [json!("secret-value"), json!(7), json!(null)] {
        let (code, document) = project.refused(json!({ "detail": detail }));
        assert_eq!(code, 1);
        assert_eq!(document["status"], "error");
        assert_eq!(document["kind"], "input");
        let message = document["message"].as_str().unwrap();
        assert!(message.contains("skips: \"detail\""), "{message}");
        assert!(!message.contains("secret-value"), "{message}");
    }

    project.revise(&format!(
        "{RECORDED}  - id: later\n    type: text\n    prompt: \"After {{{{ detail }}}}\"\n    required: true\n"
    ));
    let (code, document) = project.refused(json!({ "detail": "x" }));
    assert_eq!((code, &document["kind"]), (1, &json!("input")));

    // An override can also cause the skip.
    let full = Project::new(json!({ "name": "one", "mode": "full", "detail": "kept" }));
    let (code, document) = full.refused(json!({ "mode": "brief", "detail": "x" }));
    assert_eq!((code, &document["kind"]), (1, &json!("input")));

    // Without the flag the unchecked value is still accepted, as before.
    let (code, _) = project.run(
        &["--update", "--dry-run"],
        json!({ "detail": "x", "later": "y" }),
    );
    assert_eq!(code, 0);
}

#[test]
fn a_recorded_answer_can_be_skipped() {
    let project = Project::new(json!({ "name": "one", "mode": "full", "detail": "kept" }));
    let answers = json!({ "mode": "brief" });
    let (code, document) = project.probe(answers.clone());
    assert_eq!((code, &document["status"]), (0, &json!("planned")));
    let (code, document) = project.write(answers);
    assert_eq!((code, &document["status"]), (0, &json!("applied")));
    // The recorded answer settles the skipped question once, as without the flag.
    assert_eq!(project.output(), "one brief kept\n");
    assert!(project.record().contains("\"skipped\""));

    // The template can also start to skip the question.
    let project = Project::new(json!({ "name": "one", "mode": "full", "detail": "kept" }));
    project.revise(&RECORDED.replace("mode == 'full'", "false"));
    let (code, document) = project.write(json!({}));
    assert_eq!((code, &document["status"]), (0, &json!("applied")));
}

#[test]
fn answers_accumulate_over_conditional_rounds() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(
        r#"
  - id: publish
    type: confirm
    prompt: Publish
    required: true
  - id: registry
    type: text
    prompt: Registry
    required: true
    when: publish
"#,
    ));
    let (_, document) = project.refused(json!({}));
    assert_eq!(property_ids(&document), ["publish"]);
    let (code, document) = project.refused(json!({ "publish": true }));
    assert_eq!(code, 4);
    assert_eq!(property_ids(&document), ["registry"]);
    // An answer for a question not reached yet is neither refused nor lost.
    let (code, document) = project.refused(json!({ "registry": "main" }));
    assert_eq!(code, 4);
    assert_eq!(property_ids(&document), ["publish"]);
    let (code, _) = project.write(json!({ "publish": true, "registry": "main" }));
    assert_eq!(code, 0);
}

#[test]
fn an_unchanged_project_is_already_current() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    let (code, document) = project.refused(json!({}));
    assert_eq!((code, &document["status"]), (0, &json!("already-current")));
}

#[test]
fn every_failure_is_one_error_document() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    let dirty = project.target().join("out.txt");
    let kept = std::fs::read(&dirty).unwrap();
    std::fs::write(&dirty, "edited\n").unwrap();
    let (code, document) = project.probe(json!({}));
    assert_eq!((code, &document["kind"]), (1, &json!("conflict")));
    std::fs::write(&dirty, kept).unwrap();

    let (code, document) = project.run(
        &["--update", "--unanswered-only", "--with", "part"],
        json!({}),
    );
    assert_eq!((code, &document["kind"]), (2, &json!("input")));

    project.revise("\n  - flow: stop\n    label: closed\n");
    let (code, document) = project.refused(json!({}));
    assert_eq!((code, &document["kind"]), (1, &json!("replay")));
    assert!(document["message"].as_str().unwrap().contains("closed"));

    let mut other = project;
    other.formal = support::versioned_template(&{
        let folder = other.root.path().join("other-source");
        std::fs::create_dir_all(folder.join("template")).unwrap();
        write_questions(&folder, RECORDED);
        folder
    });
    let (code, document) = other.probe(json!({}));
    assert_eq!((code, &document["kind"]), (1, &json!("record")));
}

#[test]
fn the_flag_needs_a_scripted_update() {
    let root = tempfile::tempdir().unwrap();
    for options in [
        &["--unanswered-only"][..],
        &["--unanswered-only", "--update"],
        &["--unanswered-only", "--answers", "a.json"],
        &["--unanswered-only", "--baseline", "--answers", "a.json"],
        &[
            "--unanswered-only",
            "--update",
            "--reanswer",
            "--answers",
            "a.json",
        ],
    ] {
        let output = support::isolated_command(root.path())
            .args(["apply", "sample", "project"])
            .args(options)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{options:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }
}

const URI: &str = "https://schemas.example.test/catalog/1";

/// A project recorded with the document question `catalog`, whose default file
/// is valid, and the path of another valid file. `when` ends the question.
fn with_document(when: &str) -> (Project, String) {
    let root = tempfile::tempdir().unwrap();
    let schemas = root.path().join("template-source/schemas");
    std::fs::create_dir_all(&schemas).unwrap();
    let schema = json!({
        "$id": URI, "type": "object", "required": ["title"],
        "properties": { "title": { "type": "string" } },
    });
    std::fs::write(schemas.join("catalog.json"), schema.to_string()).unwrap();
    let document = |title: &str| json!({ "$schema": URI, "title": title }).to_string();
    let routed = root.path().join("routed.json");
    std::fs::write(&routed, document("routed")).unwrap();
    std::fs::create_dir(root.path().join("project")).unwrap();
    std::fs::write(
        root.path().join("project/catalog.json"),
        document("default"),
    )
    .unwrap();
    let questions = format!(
        "{RECORDED}  - id: catalog\n    type: document\n    prompt: Catalog\n    schema: {URI}\n    input: catalog.json\n{when}"
    );
    let answers = json!({ "name": "one", "mode": "brief" });
    let project = Project::in_root(root, &questions, answers);
    (project, routed.to_str().unwrap().to_owned())
}

#[test]
fn an_invalid_document_answer_is_asked_again_whatever_else_supplies_it() {
    let (project, routed) = with_document("");
    for value in [json!(7), json!(null), json!({ "$schema": URI, "title": 7 })] {
        for options in [&[][..], &["--input", &routed]] {
            let answers = json!({ "catalog": value });
            let (code, document) = project.refused_with(options, answers);
            assert_eq!((code, &document["status"]), (4, &json!("questions")));
            assert_eq!(property_ids(&document), ["catalog"]);
            assert_eq!(document["schema"]["additionalProperties"], json!(false));
            // The valid files are not blamed for the answer.
            let errors = document["errors"]["catalog"].to_string();
            assert!(errors.len() > 4 && !errors.contains(".json"), "{errors}");
        }
    }
    // A malformed file keeps its own error.
    let broken = project.root.path().join("broken.json");
    std::fs::write(&broken, json!({ "$schema": URI }).to_string()).unwrap();
    let options = ["--input", broken.to_str().unwrap()];
    let (code, document) = project.refused_with(&options, json!({}));
    assert_eq!((code, &document["kind"]), (1, &json!("input")));
}

#[test]
fn a_valid_document_answer_keeps_the_ordinary_precedence() {
    for (route, title) in [(false, "supplied"), (true, "routed")] {
        let (project, routed) = with_document("");
        let mut options = vec!["--update", "--unanswered-only"];
        if route {
            options.extend(["--input", &routed]);
        }
        let answers = json!({ "catalog": { "$schema": URI, "title": "supplied" } });
        let (code, document) = project.run(&options, answers);
        assert_eq!((code, &document["status"]), (0, &json!("applied")));
        let record: Value = serde_json::from_str(&project.record()).unwrap();
        let recorded = &record["applications"][0]["answers"]["catalog"]["title"];
        assert_eq!(recorded, title);
    }
}

#[test]
fn a_skipped_document_answer_is_refused() {
    let (project, routed) = with_document("    when: \"mode == 'full'\"\n");
    for value in [json!(7), json!({ "$schema": URI, "title": "x" })] {
        for options in [&[][..], &["--input", &routed]] {
            let answers = json!({ "catalog": value });
            let (code, document) = project.refused_with(options, answers);
            assert_eq!((code, &document["kind"]), (1, &json!("input")));
            let message = document["message"].as_str().unwrap();
            assert!(message.contains("skips: \"catalog\""), "{message}");
        }
    }
}

#[test]
fn a_flow_end_takes_precedence_over_a_skipped_answer() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&format!("{RECORDED}  - flow: stop\n    label: closed\n"));
    let (code, document) = project.refused(json!({ "detail": "x" }));
    assert_eq!((code, &document["kind"]), (1, &json!("replay")));
    assert!(document["message"].as_str().unwrap().contains("closed"));
}

struct NoEnvironment;
impl FixedEnvironmentSource for NoEnvironment {
    fn capture(&mut self) -> FixedEnvironment {
        FixedEnvironment::new(None, None, None, None, None)
    }
}

impl Project {
    /// Run `operation` with library inputs that match the command's.
    fn library<T>(
        &self,
        operation: impl FnOnce(&Paths, &mut updates::Environment<'_, NoEnvironment>) -> T,
    ) -> T {
        let base = self.root.path();
        let paths = Paths {
            system_config: base.join("system/config.yml"),
            user_config: base.join("config/toha/config.yml"),
            local_config_override: Some(base.join("config/local.yml")),
            system_data: base.join("system/toha"),
            user_data: base.join("data/toha"),
            cache: base.join("cache/toha"),
            state: base.join("toha/staged"),
            home: base.join("home"),
        };
        let (config, registry, _) = toha::resolve::load_context(&paths, base).unwrap();
        let mut environment = updates::Environment {
            config: &config,
            registry: &registry,
            cwd: base,
            now: "2026-01-02T03:04:05+00:00[UTC]".parse().unwrap(),
            host: HostFacts::capture(),
            is_admin: false,
            source: &mut NoEnvironment,
        };
        operation(&paths, &mut environment)
    }

    fn session(&self, overrides: Value) -> UpdateSession {
        let (prepared, target) = self.prepared();
        UpdateSession::start_unanswered_only(
            prepared,
            target,
            UpdateBase::Update,
            Default::default(),
            &[],
            &raw(overrides),
        )
        .unwrap()
    }

    fn ordinary_session(&self, overrides: Value) -> UpdateSession {
        let (prepared, target) = self.prepared();
        UpdateSession::start(
            prepared,
            target,
            UpdateBase::Update,
            false,
            Default::default(),
            &[],
            &raw(overrides),
        )
        .unwrap()
    }

    fn prepared(&self) -> (updates::Prepared, CanonicalTarget) {
        let template = support::refresh_template(&self.formal);
        let target = canonical_target(&self.target()).unwrap();
        let prepared = self
            .library(|paths, environment| {
                updates::prepare(
                    &UpdateBase::Update,
                    &template,
                    &target,
                    paths,
                    false,
                    PrepareMode::Stage,
                    false,
                    environment,
                )
            })
            .unwrap();
        (prepared, target)
    }

    /// The session that another request rebuilds from the serialized record.
    fn resumed(&self, session: UpdateSession) -> UpdateSession {
        let record = serde_json::to_value(&session.record).unwrap();
        let record: StagedRecord = serde_json::from_value(record).unwrap();
        let target = canonical_target(&self.target()).unwrap();
        self.library(|paths, environment| {
            UpdateSession::resume(record, target, paths, false, environment)
        })
        .unwrap()
    }
}

fn raw(answers: Value) -> RawAnswers {
    answers
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, value)| (Id::parse(id).unwrap(), RawAnswer(value.clone())))
        .collect()
}

#[track_caller]
fn asked(state: SessionState) -> Value {
    match state {
        SessionState::Asking { document, .. } => document,
        other => panic!("expected questions: {other:?}"),
    }
}

#[track_caller]
fn completed(state: SessionState) -> toha::Completed {
    match state {
        SessionState::Completed(completed) => completed,
        other => panic!("expected completion: {other:?}"),
    }
}

#[track_caller]
fn refusal(result: Result<SessionState, SessionError>) -> String {
    match result {
        Err(SessionError::Operation(OperationError::Input(message))) => message,
        other => panic!("expected an input error: {other:?}"),
    }
}

#[test]
fn a_session_refuses_an_answer_that_a_later_submission_skips() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(
        r#"
  - id: signing
    type: select
    prompt: Signing
    options: [none, cloud]
    required: true
  - id: account
    type: text
    prompt: Account
    when: "signing == 'cloud'"
"#,
    ));
    for resume in [false, true] {
        let mut session = project.session(json!({ "account": "unexpected" }));
        if resume {
            session = project.resumed(session);
        }
        let document = asked(session.state().unwrap());
        assert_eq!(property_ids(&document), ["signing"]);
        assert_eq!(document["schema"]["additionalProperties"], json!(false));

        let message = refusal(session.answer(raw(json!({ "signing": "none" }))));
        assert!(message.contains("skips: \"account\""), "{message}");
        assert!(!message.contains("unexpected"), "{message}");
        // The refused submission leaves the question open for another answer.
        assert_eq!(property_ids(&asked(session.state().unwrap())), ["signing"]);
        let done = completed(session.answer(raw(json!({ "signing": "cloud" }))).unwrap());
        let account = &done.accepted_raw()[&Id::parse("account").unwrap()];
        assert_eq!(account.0, "unexpected");
    }

    // An answer submitted ahead of its question counts like an override.
    let mut session = project.session(json!({}));
    let early = json!({ "signing": "none", "account": "unexpected" });
    refusal(session.answer(raw(early)));
    completed(session.answer(raw(json!({ "signing": "none" }))).unwrap());
}

#[test]
fn a_session_keeps_a_rejected_answer_open_until_it_is_replaced() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&added(
        r#"
  - id: owner
    type: text
    prompt: Owner
    required: true
  - id: team
    type: text
    prompt: Team
    validate:
      regex: '^[a-z]+$'
"#,
    ));
    let mut session = project.session(json!({ "team": "co re" }));
    // The valid answer is kept, as in an accumulated answers document.
    for (owner, open) in [
        (json!(7), vec!["owner", "team"]),
        (json!("ann"), vec!["team"]),
    ] {
        let document = asked(session.answer(raw(json!({ "owner": owner }))).unwrap());
        assert!(document["errors"]["team"].is_array(), "{document}");
        assert_eq!(property_ids(&document), open);
    }
    completed(session.answer(raw(json!({ "team": null }))).unwrap());

    // The same for a value that a submission supplies first, also after a resume.
    for resume in [false, true] {
        let mut session = project.session(json!({}));
        asked(
            session
                .answer(raw(json!({ "owner": 7, "team": 7 })))
                .unwrap(),
        );
        if resume {
            session = project.resumed(session);
        }
        for state in [
            session.state().unwrap(),
            session.answer(raw(json!({ "owner": "ann" }))).unwrap(),
            session.answer(raw(json!({}))).unwrap(),
        ] {
            assert!(asked(state)["errors"]["team"].is_array());
        }
        let done = completed(session.answer(raw(json!({ "team": "core" }))).unwrap());
        assert_eq!(done.accepted_raw()[&Id::parse("team").unwrap()].0, "core");
    }
}

#[test]
fn a_session_keeps_the_batches_a_replay_accepts_between_submissions() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&format!(
        "{RECORDED}{}",
        r#"
  - id: first
    type: text
    prompt: First
    required: true
  - id: second
    type: text
    prompt: Second
    required: true
    when: "first == 'yes'"
  - id: third
    type: text
    prompt: Third
    required: true
    when: "second == 'new'"
"#
        .trim_start_matches('\n')
    ));
    let overrides = json!({ "second": "new" });
    for mut session in [
        project.session(overrides.clone()),
        project.ordinary_session(overrides),
    ] {
        let document = asked(session.answer(raw(json!({ "first": "yes" }))).unwrap());
        assert_eq!(property_ids(&document), ["third"]);
        // Without a save in between.
        let done = completed(session.answer(raw(json!({ "third": "last" }))).unwrap());
        for (id, value) in [("first", "yes"), ("second", "new"), ("third", "last")] {
            assert_eq!(done.accepted_raw()[&Id::parse(id).unwrap()].0, value);
        }
        completed(project.resumed(session).state().unwrap());
    }
}

#[test]
fn a_session_keeps_a_rejected_document_open_when_files_are_read_again() {
    let (project, routed) = with_document("");
    let routed = PathBuf::from(routed);
    let title = |title: &str| json!({ "$schema": URI, "title": title });
    for files in [vec![], vec![routed]] {
        for resume in [false, true] {
            let mut session = project.session(json!({ "catalog": 7 }));
            if resume {
                session = project.resumed(session);
            }
            session.admit_documents(&files, &raw(json!({}))).unwrap();
            let document = asked(session.state().unwrap());
            assert!(document["errors"]["catalog"].is_array(), "{document}");

            // The caller's correction decides, not the files.
            let fixed = raw(json!({ "catalog": title("fixed") }));
            session.admit_documents(&[], &fixed).unwrap();
            let done = completed(session.answer(fixed).unwrap());
            let catalog = &done.accepted_raw()[&Id::parse("catalog").unwrap()];
            assert_eq!(catalog.0, title("fixed"));
            let resumed = completed(project.resumed(session).state().unwrap());
            let catalog = &resumed.accepted_raw()[&Id::parse("catalog").unwrap()];
            assert_eq!(catalog.0, title("fixed"));
        }
    }
}

#[test]
fn a_session_keeps_accepted_answers_fixed() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&format!(
        "{RECORDED}{}",
        r#"
  - id: first
    type: text
    prompt: First
    required: true
    format: "value | lower"
  - id: second
    type: text
    prompt: Second
    required: true
    when: "first != 'no'"
  - id: third
    type: text
    prompt: Third
    required: true
    when: "second == 'new'"
"#
        .trim_start_matches('\n')
    ));
    for resume in [false, true] {
        let mut session = project.session(json!({ "second": "new" }));
        asked(session.answer(raw(json!({ "first": "Yes" }))).unwrap());
        if resume {
            session = project.resumed(session);
        }
        let before = serde_json::to_value(&session.record).unwrap();
        // Submitted, supplied at the start, and recorded by the project.
        for (id, value) in [("first", "later"), ("second", "old"), ("name", "two")] {
            let answers = json!({ id: value, "third": "last" });
            let document = asked(session.answer(raw(answers)).unwrap());
            let error = document["errors"][id][0].as_str().unwrap();
            assert!(error.starts_with("is already answered with"), "{error}");
            assert_eq!(property_ids(&document), ["third"]);
            assert_eq!(serde_json::to_value(&session.record).unwrap(), before);
        }
        // An answer that is equal after `format` is ignored.
        let answers = json!({ "first": "YES", "second": "new", "third": "last" });
        let done = completed(session.answer(raw(answers)).unwrap());
        assert_eq!(done.accepted_raw()[&Id::parse("first").unwrap()].0, "Yes");
        assert_eq!(done.accepted_raw()[&Id::parse("third").unwrap()].0, "last");
    }
}

#[test]
fn a_session_keeps_an_admitted_document_fixed() {
    let (project, _) = with_document("");
    let questions = format!(
        "{RECORDED}  - id: catalog\n    type: document\n    prompt: Catalog\n    schema: {URI}\n    input: catalog.json\n  - id: owner\n    type: text\n    prompt: Owner\n    required: true\n"
    );
    project.revise(&questions);
    let answers =
        |title: &str| raw(json!({ "owner": "ann", "catalog": { "$schema": URI, "title": title } }));
    for resume in [false, true] {
        let mut session = project.session(json!({}));
        if resume {
            session = project.resumed(session);
        }
        let before = serde_json::to_value(&session.record).unwrap();
        let other = answers("other");
        session.admit_documents(&[], &other).unwrap();
        let document = asked(session.answer(other).unwrap());
        let error = document["errors"]["catalog"][0].as_str().unwrap();
        assert!(error.starts_with("is already answered with"), "{error}");
        assert_eq!(serde_json::to_value(&session.record).unwrap(), before);

        let done = completed(session.answer(answers("default")).unwrap());
        let catalog = &done.accepted_raw()[&Id::parse("catalog").unwrap()];
        assert_eq!(catalog.0["title"], "default");
    }
}

#[test]
fn a_session_refusal_changes_nothing() {
    let (project, _) = with_document("");
    project.revise(&added(&format!(
        r#"
  - id: origin
    type: git
    prompt: Origin
  - id: catalog
    type: document
    prompt: Catalog
    schema: {URI}
    input: catalog.json
  - id: publish
    type: confirm
    prompt: Publish
    required: true
  - id: registry
    type: text
    prompt: Registry
    when: publish
"#
    )));
    let mut session = project.session(json!({}));
    let before = serde_json::to_value(&session.record).unwrap();
    // An equal document is no conflict, so the refusals are the ones below.
    let catalog = json!({ "$schema": URI, "title": "default" });
    for answers in [
        json!({ "unknown": "x", "catalog": catalog }),
        json!({ "publish": false, "registry": "x", "catalog": catalog }),
        json!({ "origin": "https://user:secret@example.test/a.git", "catalog": catalog }),
    ] {
        let message = refusal(session.answer(raw(answers)));
        assert!(!message.contains("secret"), "{message}");
        assert_eq!(serde_json::to_value(&session.record).unwrap(), before);
    }
    let done = completed(session.answer(raw(json!({ "publish": false }))).unwrap());
    let catalog = &done.accepted_raw()[&Id::parse("catalog").unwrap()];
    assert_eq!(catalog.0["title"], "default");
}

#[test]
fn a_failure_before_the_update_starts_is_one_error_document() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    let schema = jsonschema::validator_for(toha::protocol::protocol_schema()).unwrap();
    for mode in [
        &["--update", "--unanswered-only", "--dry-run"][..],
        &["--update", "--unanswered-only"],
    ] {
        let mut record = project.command(mode, json!({}));
        record.env("TOHA_RECORD", "../bad");
        let mut home = project.command(mode, json!({}));
        for name in ["HOME", "USERPROFILE"] {
            home.env_remove(name);
        }
        for (mut command, code) in [(record, 2), (home, 1)] {
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            let document: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(schema.is_valid(&document), "{document}");
            assert_eq!(document["kind"], "input");
        }
    }
    // Ordinary commands keep their text.
    let mut ordinary = project.command(&["--update"], json!({}));
    let output = ordinary.env("TOHA_RECORD", "../bad").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty() && !output.stderr.is_empty());
}

#[test]
fn an_untrusted_update_is_planned_and_says_so() {
    let project = Project::new(json!({ "name": "one", "mode": "brief" }));
    project.revise(&format!("{RECORDED}hooks:\n  - run: [git, --version]\n"));
    let (code, document) = project.refused(json!({}));
    assert_eq!((code, &document["status"]), (0, &json!("planned")));
    assert_eq!(document["trusted"], json!(false));
}
