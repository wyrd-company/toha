// ---
// relationships:
//   implements:
//     - applied-record
//     - template-upgrades
// ---
//! Prior answers through the binary: what `toha_previous.answers` shows a
//! template, which historical inputs an application saves, and how a later
//! update rebuilds its merge base from them.

#[allow(dead_code)]
mod support;

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use serde_json::{Value, json};

/// Run `git ARGS...` inside `dir`, asserting success.
fn git(dir: &Path, args: &[&str]) {
    let status = StdCommand::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// A fresh git target with one commit.
fn target_repo(dir: &Path) {
    git(dir, &["init", "--quiet"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    std::fs::write(dir.join("README.md"), "seed\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "seed"]);
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "--quiet", "-m", message]);
}

/// The required `name` question every fixture asks.
const NAME: &str = "  - { id: name, type: text, prompt: Name, required: true }\n";
/// An optional `level` question, asked.
const LEVEL: &str = "  - { id: level, type: text, prompt: Level }\n";

/// Writes the notes template at `version` with `interview` (YAML list items),
/// optional `messages` (YAML mapping body) and `notes.txt` rendering `body`,
/// then commits it when it is a Git template.
fn write(dir: &Path, version: &str, interview: &str, messages: &str, body: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    let messages = if messages.is_empty() {
        String::new()
    } else {
        format!("messages:\n{messages}")
    };
    std::fs::write(
        dir.join("template.yml"),
        format!("name: notes\nversion: {version}\ninterview:\n{interview}{messages}"),
    )
    .unwrap();
    std::fs::write(dir.join("template/notes.txt"), body).unwrap();
    support::refresh_template(&support::file_url(&dir.canonicalize().unwrap()));
}

fn envelope(dir: &Path, name: &str, formal: &str, answers: Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&json!({ "template": formal, "answers": answers })).unwrap(),
    )
    .unwrap();
    path
}

/// The committed applied record, validated through the library reader.
fn record(target: &Path) -> Value {
    let bytes = std::fs::read(target.join(".toha.json")).unwrap();
    toha::applied::AppliedRecord::parse(&bytes).expect("the record validates");
    serde_json::from_slice(&bytes).unwrap()
}

fn entry(target: &Path) -> Value {
    record(target)["applications"][0].clone()
}

fn notes(target: &Path) -> String {
    std::fs::read_to_string(target.join("notes.txt")).unwrap()
}

/// `toha apply SOURCE TARGET --answers FILE EXTRA...` in the isolated
/// environment.
fn apply(iso: &Path, source: &str, target: &Path, answers: &Path, extra: &[&str]) -> Value {
    let output = support::isolated_command(iso)
        .arg("apply")
        .arg(support::refresh_template(source))
        .arg(target)
        .arg("--answers")
        .arg(answers)
        .args(extra)
        .output()
        .unwrap();
    result_document(&output)
}

/// The result document on standard output. A run that wrote none fails with
/// its exit status and standard error.
fn result_document(output: &std::process::Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.trim_start().starts_with('{'),
        "no result document: status={:?}\nstdout={text}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    support::first_document(&output.stdout)
}

/// The files and Git state an update must leave unchanged when it refuses.
fn snapshot(target: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    let mut pending = vec![target.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(target)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if name == ".git" {
                continue;
            }
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    let head = StdCommand::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(target)
        .output()
        .unwrap();
    files.push(("HEAD".into(), head.stdout));
    files.sort();
    files
}

/// Clones `origin` through Git transport, which copies only reachable
/// objects, and checks that the clone is clean and lacks the recorded blob of
/// `notes.txt`, so an update there must rebuild its merge base from the saved
/// inputs rather than read that blob.
fn clone_without_recorded_blob(origin: &Path) -> (tempfile::TempDir, PathBuf) {
    let clone = tempfile::tempdir().unwrap();
    git(
        clone.path(),
        &[
            "clone",
            "--quiet",
            "--no-local",
            "--config",
            "core.autocrlf=false",
            &origin.to_string_lossy(),
            "project",
        ],
    );
    let project = clone.path().join("project");
    let porcelain = StdCommand::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(
        porcelain.status.success() && porcelain.stdout.is_empty(),
        "the clone is clean: {porcelain:?}"
    );
    let blob = record(origin)["applications"][0]["paths"]["notes.txt"]["blob"]
        .as_str()
        .expect("notes.txt has a recorded blob")
        .to_owned();
    let has = |dir: &Path| {
        StdCommand::new("git")
            .args(["cat-file", "-e", &blob])
            .current_dir(dir)
            .status()
            .unwrap()
            .success()
    };
    assert!(has(origin), "the origin retains the recorded blob");
    assert!(!has(&project), "the clone cannot reach the recorded blob");
    (clone, project)
}

/// A Git template and a committed target where `version` was applied with
/// `answers`.
struct Installed {
    iso: tempfile::TempDir,
    template: tempfile::TempDir,
    target: tempfile::TempDir,
    formal: String,
}

fn install(
    version: &str,
    interview: &str,
    messages: &str,
    body: &str,
    answers: Value,
) -> Installed {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write(template.path(), version, interview, messages, body);
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "fresh.json", &formal, answers);
    let document = apply(iso.path(), &formal, target.path(), &answers, &[]);
    assert_eq!(document["status"], "applied", "{document}");
    commit_all(target.path(), version);
    Installed {
        iso,
        template,
        target,
        formal,
    }
}

impl Installed {
    /// Revises the template to `version` and runs a scripted `--update` that
    /// supplies `answers` (none replays the recorded ones).
    fn update(&self, version: &str, interview: &str, messages: &str, body: &str) -> Value {
        write(self.template.path(), version, interview, messages, body);
        self.update_at(self.target.path())
    }

    /// A scripted `--update` of `target` to the current template revision.
    fn update_at(&self, target: &Path) -> Value {
        let answers = envelope(self.iso.path(), "update.json", &self.formal, json!({}));
        apply(
            self.iso.path(),
            &self.formal,
            target,
            &answers,
            &["--update"],
        )
    }
}

/// Reads a retired answer through `toha_previous.answers`: a note renders when
/// the previous application recorded `level`, and only then.
const RETIRED: &str = "{% if 'level' in toha_previous.answers %}move off {{ toha_previous.answers.level }}\n{% endif %}Hello {{ name }}\n";

#[test]
fn previous_answers_reach_the_template_and_rebuild_the_merge_base_in_a_clone() {
    let installed = install(
        "1.0.0",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "level": "tracked" }),
    );
    let target = installed.target.path();
    assert_eq!(
        entry(target)["answers"],
        json!({ "name": "sample", "level": "tracked" })
    );

    // 2.0.0 retires `level` and reads the answer the 1.0.0 entry recorded.
    let document = installed.update("2.0.0", NAME, "", RETIRED);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(notes(target), "move off tracked\nHello sample\n");
    let saved = record(target);
    assert_eq!(saved["$schema"], toha::applied::SCHEMA_ID_2);
    let application = &saved["applications"][0];
    assert_eq!(application["answers"], json!({ "name": "sample" }));
    assert_eq!(
        application["render_inputs"],
        json!({
            "projection": 2,
            "previous": { "answers": { "name": "sample", "level": "tracked" } }
        }),
        "only the answers member the render read is saved"
    );

    // The operator edits the file before committing, so the recorded blob
    // never enters history; a clone must rebuild the ancestor from the saved
    // answers.
    std::fs::write(
        target.join("notes.txt"),
        "move off tracked\nHello sample\noperator line\n",
    )
    .unwrap();
    commit_all(target, "2.0.0 with an operator line");
    let (_clone, project) = clone_without_recorded_blob(target);
    let document = installed.update_at(&project);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
    assert_eq!(
        notes(&project),
        "Hello sample\noperator line\n",
        "the immediately preceding entry has no level, so the note goes"
    );
    assert_eq!(
        entry(&project)["render_inputs"],
        json!({ "projection": 2, "previous": { "answers": { "name": "sample" } } }),
        "the replacement saves its own single projection"
    );
    commit_all(&project, "repeat");
    let before = std::fs::read(project.join(".toha.json")).unwrap();
    assert_eq!(installed.update_at(&project)["status"], "already-current");
    assert_eq!(std::fs::read(project.join(".toha.json")).unwrap(), before);
}

#[test]
fn a_fresh_apply_saves_an_empty_previous_answers_map() {
    let installed = install("2.0.0", NAME, "", RETIRED, json!({ "name": "sample" }));
    let target = installed.target.path();
    assert_eq!(notes(target), "Hello sample\n");
    assert_eq!(
        entry(target)["render_inputs"],
        json!({ "projection": 2, "previous": { "answers": {} } })
    );
}

/// The migration example of the author guide: an after-apply message names
/// the recorded level when the immediately preceding application recorded the
/// key.
const MIGRATION_MESSAGE: &str = "  after-apply: \"{% if 'level' in toha_previous.answers %}Move off the {{ toha_previous.answers.level or 'unset' }} level.{% endif %}\"\n";

#[test]
fn the_migration_example_sees_only_keys_the_preceding_entry_recorded() {
    let message = |document: &Value| -> Vec<String> {
        support::document_messages(document)
            .into_iter()
            .filter(|m| m.starts_with("Move off"))
            .collect()
    };
    // (case, 1.0.0 interview, 1.0.0 answers, message after the 2.0.0 update)
    let skipped_level = "  - { id: level, type: text, prompt: Level, when: \"false\" }\n";
    let cases = [
        (
            "recorded",
            format!("{NAME}{LEVEL}"),
            json!({ "name": "sample", "level": "tracked" }),
            vec!["Move off the tracked level.".to_owned()],
        ),
        (
            "explicit null",
            format!("{NAME}{LEVEL}"),
            json!({ "name": "sample", "level": null }),
            vec!["Move off the unset level.".to_owned()],
        ),
        (
            "skipped",
            format!("{NAME}{skipped_level}"),
            json!({ "name": "sample" }),
            vec![],
        ),
    ];
    for (case, interview, answers, expected) in cases {
        let installed = install("1.0.0", &interview, "", "Hello {{ name }}\n", answers);
        let document = installed.update("2.0.0", NAME, MIGRATION_MESSAGE, "Hello {{ name }}\n");
        assert_eq!(document["status"], "applied", "{case}: {document}");
        assert_eq!(message(&document), expected, "{case}");
        commit_all(installed.target.path(), "2.0.0");
        // A repeat sees the 2.0.0 entry, which recorded no level.
        let repeat = installed.update_at(installed.target.path());
        assert_eq!(message(&repeat), Vec::<String>::new(), "{case}: repeat");
    }

    // Fresh: no previous application, no key.
    let fresh = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write(
        template.path(),
        "2.0.0",
        NAME,
        MIGRATION_MESSAGE,
        "Hello {{ name }}\n",
    );
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(fresh.path(), "a.json", &formal, json!({ "name": "sample" }));
    let document = apply(fresh.path(), &formal, target.path(), &answers, &[]);
    assert_eq!(message(&document), Vec::<String>::new(), "fresh");

    // Previously retired: 1.5.0 dropped the question, so its entry has no
    // level and 2.0.0 cannot see the 1.0.0 answer.
    let installed = install(
        "1.0.0",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "level": "tracked" }),
    );
    let document = installed.update("1.5.0", NAME, "", "Hello {{ name }}\n");
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(
        entry(installed.target.path())["answers"],
        json!({ "name": "sample" })
    );
    commit_all(installed.target.path(), "1.5.0");
    let document = installed.update("2.0.0", NAME, MIGRATION_MESSAGE, "Hello {{ name }}\n");
    assert_eq!(
        message(&document),
        Vec::<String>::new(),
        "previously retired"
    );
}

#[test]
fn a_projected_entry_missing_its_previous_answers_has_no_reproducible_base() {
    let installed = install("1.0.0", NAME, "", RETIRED, json!({ "name": "sample" }));
    let target = installed.target.path();
    let mut saved = record(target);
    saved["applications"][0]["render_inputs"] = json!({ "projection": 2 });
    std::fs::write(
        target.join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&saved).unwrap()),
    )
    .unwrap();
    commit_all(target, "drop the saved answers");
    write(installed.template.path(), "1.1.0", NAME, "", RETIRED);
    let before = snapshot(target);
    let answers = envelope(installed.iso.path(), "u.json", &installed.formal, json!({}));
    let output = support::isolated_command(installed.iso.path())
        .arg("apply")
        .arg(&installed.formal)
        .arg(target)
        .arg("--update")
        .arg("--answers")
        .arg(&answers)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("referenced previous answers are missing from the record")
            && stderr.contains("--baseline"),
        "{stderr}"
    );
    assert_eq!(snapshot(target), before);
}

#[test]
fn version_and_presence_reads_save_no_previous_answers() {
    // (body, render inputs after the 1.0.0 to 2.0.0 update)
    let cases = [
        (
            "{% if toha_previous.version | version_before('2.0.0') %}upgraded\n{% endif %}{{ name }}\n",
            json!({ "projection": 2, "previous": { "version": "1.0.0" } }),
        ),
        (
            "{% if toha_previous.exists %}existing\n{% endif %}{{ name }}\n",
            json!({ "projection": 2, "previous": { "exists": true } }),
        ),
        (
            "{% set p = toha_previous.version %}{% if p %}upgraded from {{ p }}\n{% endif %}{{ name }}\n",
            json!({ "projection": 2, "previous": { "version": "1.0.0" } }),
        ),
    ];
    for (body, inputs) in cases {
        let installed = install(
            "1.0.0",
            &format!("{NAME}{LEVEL}"),
            "",
            body,
            json!({ "name": "sample", "level": "tracked" }),
        );
        let document = installed.update("2.0.0", &format!("{NAME}{LEVEL}"), "", body);
        assert_eq!(document["status"], "applied", "{body}: {document}");
        assert_eq!(
            entry(installed.target.path())["render_inputs"],
            inputs,
            "{body}"
        );
    }
}
