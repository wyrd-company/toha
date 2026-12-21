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

/// Writes the notes template at `version` (none when empty) with `interview`
/// (YAML list items),
/// optional `messages` (YAML mapping body) and `notes.txt` rendering `body`.
/// A Git template commits the change when it is next applied.
fn write(dir: &Path, version: &str, interview: &str, messages: &str, body: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    let messages = if messages.is_empty() {
        String::new()
    } else {
        format!("messages:\n{messages}")
    };
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: notes\n{}interview:\n{interview}{messages}",
            if version.is_empty() {
                String::new()
            } else {
                format!("version: {version}\n")
            }
        ),
    )
    .unwrap();
    std::fs::write(dir.join("template/notes.txt"), body).unwrap();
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
    commit_all(target.path(), &format!("install {version}"));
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
            "omitted optional",
            format!("{NAME}{LEVEL}"),
            json!({ "name": "sample" }),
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
        .arg(support::refresh_template(&installed.formal))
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
        // A literal string key names its member like an attribute.
        (
            "{% if toha_previous['version'] | version_before('2.0.0') %}upgraded\n{% endif %}{{ name }}\n",
            json!({ "projection": 2, "previous": { "version": "1.0.0" } }),
        ),
        (
            "{% if toha_previous[\"exists\"] %}existing\n{% endif %}{{ name }}\n",
            json!({ "projection": 2, "previous": { "exists": true } }),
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

#[test]
fn literal_answer_and_dynamic_subscripts_keep_what_they_can_read() {
    let answers = json!({ "name": "sample", "level": "tracked" });
    // (body, previous inputs after the 1.0.0 to 2.0.0 update)
    let cases = [
        (
            "{{ toha_previous['answers']['level'] }} {{ name }}\n",
            json!({ "answers": answers }),
        ),
        (
            "{% set key = 'version' %}{{ toha_previous[key] }} {{ name }}\n",
            json!({ "exists": true, "version": "1.0.0", "answers": answers }),
        ),
    ];
    for (body, previous) in cases {
        let installed = install(
            "1.0.0",
            &format!("{NAME}{LEVEL}"),
            "",
            body,
            answers.clone(),
        );
        let document = installed.update("2.0.0", &format!("{NAME}{LEVEL}"), "", body);
        assert_eq!(document["status"], "applied", "{body}: {document}");
        assert_eq!(
            entry(installed.target.path())["render_inputs"],
            json!({ "projection": 2, "previous": previous }),
            "{body}"
        );
    }
}

/// `toha ARGS...` in the isolated environment.
fn toha(iso: &Path, args: &[&std::ffi::OsStr]) -> std::process::Output {
    support::isolated_command(iso).args(args).output().unwrap()
}

fn os<S: AsRef<std::ffi::OsStr> + ?Sized>(value: &S) -> &std::ffi::OsStr {
    value.as_ref()
}

/// Rust and its targets: the targets question is asked only with Rust and has
/// a distinct default, so an answer supplied from history is observable.
const RUST: &str = "  - { id: rust, type: confirm, prompt: Rust?, default: true }\n  - { id: targets, type: multiselect, prompt: Targets?, options: [linux, windows, macos], default: [macos], when: rust }\n";
/// 1.0.0 renders the Rust targets.
const RUST_1: &str =
    "{% if rust %}rust targets: {{ targets | join(',') }}\n{% endif %}Hello {{ name }}\n";
/// From 2.0.0 a note names the version an upgrade came from, and the cleanup
/// line names Windows when Rust is off and the targets still include it.
const RUST_2: &str = "{% if toha_previous.version | version_before('2.0.0') %}upgraded from {{ toha_previous.version }}\n{% endif %}{% if rust %}rust targets: {{ targets | join(',') }}\n{% elif 'windows' in targets %}remove the windows toolchain\n{% endif %}Hello {{ name }}\n";
const RUST_MESSAGE: &str = "  after-apply: \"{% if not rust and 'windows' in targets %}Uninstall the Windows Rust target.{% endif %}\"\n";

#[test]
fn a_skipped_answer_drives_one_update_and_its_merge_base_then_re_enabling_starts_fresh() {
    let interview = format!("{NAME}{RUST}");
    let installed = install(
        "1.0.0",
        &interview,
        "",
        RUST_1,
        json!({ "name": "sample", "rust": true, "targets": ["linux", "windows"] }),
    );
    let target = installed.target.path();
    assert_eq!(notes(target), "rust targets: linux,windows\nHello sample\n");

    // 2.0.0 with Rust disabled: targets is skipped, so the recorded answer
    // drives this update's cleanup line and message, and the new entry drops
    // the answer but saves the value its render read.
    write(
        installed.template.path(),
        "2.0.0",
        &interview,
        RUST_MESSAGE,
        RUST_2,
    );
    let disable = envelope(
        installed.iso.path(),
        "disable.json",
        &installed.formal,
        json!({ "rust": false }),
    );
    let document = apply(
        installed.iso.path(),
        &installed.formal,
        target,
        &disable,
        &["--update"],
    );
    assert_eq!(document["status"], "applied", "{document}");
    assert!(
        support::document_messages(&document)
            .contains(&"Uninstall the Windows Rust target.".to_owned()),
        "{document}"
    );
    assert_eq!(
        notes(target),
        "upgraded from 1.0.0\nremove the windows toolchain\nHello sample\n",
        "Rust is absent; the cleanup still names Windows"
    );
    let saved = entry(target);
    assert_eq!(saved["answers"], json!({ "name": "sample", "rust": false }));
    assert_eq!(
        saved["render_inputs"],
        json!({
            "projection": 2,
            "previous": { "version": "1.0.0" },
            "skipped": { "targets": ["linux", "windows"] }
        })
    );
    std::fs::write(
        target.join("notes.txt"),
        "upgraded from 1.0.0\nremove the windows toolchain\nHello sample\noperator line\n",
    )
    .unwrap();
    commit_all(target, "2.0.0 with an operator line");

    // 3.0.0 in a clone that lacks the recorded blob: the ancestor is the
    // 2.0.0 render rebuilt from the saved version and targets. The candidate
    // sees 2.0.0 and no recorded targets, so the note, the cleanup line and
    // the message go; the operator line stays.
    let (_clone, project) = clone_without_recorded_blob(target);
    write(
        installed.template.path(),
        "3.0.0",
        &interview,
        RUST_MESSAGE,
        RUST_2,
    );
    let document = installed.update_at(&project);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
    assert!(
        !support::document_messages(&document)
            .iter()
            .any(|m| m.contains("Windows")),
        "{document}"
    );
    assert_eq!(notes(&project), "Hello sample\noperator line\n");
    assert_eq!(
        entry(&project)["render_inputs"],
        json!({ "projection": 2, "previous": { "version": "2.0.0" } }),
        "the 3.0.0 entry keeps only its own single projection"
    );
    commit_all(&project, "3.0.0");

    // Re-enabling Rust asks for the targets afresh: history no longer
    // supplies Windows, so the template default applies.
    let enable = envelope(
        installed.iso.path(),
        "enable.json",
        &installed.formal,
        json!({ "rust": true }),
    );
    let document = apply(
        installed.iso.path(),
        &installed.formal,
        &project,
        &enable,
        &["--update"],
    );
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(
        notes(&project),
        "rust targets: macos\nHello sample\noperator line\n"
    );
    assert_eq!(
        entry(&project)["answers"],
        json!({ "name": "sample", "rust": true, "targets": ["macos"] })
    );
}

#[test]
fn a_missing_saved_skip_leaves_the_file_without_a_merge_base() {
    let interview = format!("{NAME}{RUST}");
    let installed = install(
        "1.0.0",
        &interview,
        "",
        RUST_1,
        json!({ "name": "sample", "rust": true, "targets": ["linux", "windows"] }),
    );
    let target = installed.target.path();
    write(installed.template.path(), "2.0.0", &interview, "", RUST_2);
    let disable = envelope(
        installed.iso.path(),
        "disable.json",
        &installed.formal,
        json!({ "rust": false }),
    );
    let document = apply(
        installed.iso.path(),
        &installed.formal,
        target,
        &disable,
        &["--update"],
    );
    assert_eq!(document["status"], "applied", "{document}");
    std::fs::write(
        target.join("notes.txt"),
        format!("{}operator line\n", notes(target)),
    )
    .unwrap();
    let mut saved = record(target);
    saved["applications"][0]["render_inputs"]
        .as_object_mut()
        .unwrap()
        .remove("skipped");
    std::fs::write(
        target.join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&saved).unwrap()),
    )
    .unwrap();
    commit_all(target, "2.0.0 without the saved targets");
    // Without the saved targets the clone cannot rebuild the 2.0.0 ancestor
    // of notes.txt: it fails its blob check, so the file has no base and the
    // update meets the operator's copy as add/add instead of merging cleanly.
    let (_clone, project) = clone_without_recorded_blob(target);
    write(installed.template.path(), "3.0.0", &interview, "", RUST_2);
    let document = installed.update_at(&project);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(
        document["merge"]["changes"],
        json!([{ "action": "conflicted", "conflict": "add-add", "path": "notes.txt" }]),
        "{document}"
    );
}

/// 1.0.0 asks `level`; 2.0.0 keeps it as a never-asked question and an
/// after-apply message gives the move steps while an update replays the
/// recorded answer, as the Intentional release chain did.
const LEVEL_SKIPPED: &str = "  - { id: level, type: text, prompt: Level, when: \"false\" }\n";
const LEVEL_MESSAGE: &str =
    "  after-apply: \"{% if level %}Move off the {{ level }} level.{% endif %}\"\n";

/// The level migration's repository: one Git template at 1.0.0 applied to
/// each of `tracked` with `level: tracked` and to `plain` without a level,
/// committed, then the template revised to 2.0.0.
struct LevelFixture {
    iso: tempfile::TempDir,
    _template: tempfile::TempDir,
    repo: tempfile::TempDir,
    formal: String,
    tracked: PathBuf,
}

const LEVEL_MOVE: &str = "Move off the tracked level.";

fn level_fixture(tracked: &[&str], plain: Option<&str>) -> LevelFixture {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write(
        template.path(),
        "1.0.0",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
    );
    target_repo(repo.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(
        iso.path(),
        "tracked.json",
        &formal,
        json!({ "name": "sample", "level": "tracked" }),
    );
    for name in tracked {
        let target = repo.path().join(name);
        assert_eq!(
            apply(iso.path(), &formal, &target, &answers, &[])["status"],
            "applied"
        );
    }
    if let Some(name) = plain {
        let unset = envelope(
            iso.path(),
            "unset.json",
            &formal,
            json!({ "name": "sample" }),
        );
        assert_eq!(
            apply(iso.path(), &formal, &repo.path().join(name), &unset, &[])["status"],
            "applied"
        );
        assert_eq!(
            entry_of(repo.path(), name)["answers"].get("level"),
            Some(&Value::Null),
            "an omitted optional level is recorded as null"
        );
    }
    commit_all(repo.path(), "1.0.0");
    write(
        template.path(),
        "2.0.0",
        &format!("{NAME}{LEVEL_SKIPPED}"),
        LEVEL_MESSAGE,
        "Hello {{ name }}\n",
    );
    LevelFixture {
        iso,
        _template: template,
        repo,
        formal,
        tracked: answers,
    }
}

/// The entry of the application at `name` below the repository root.
fn entry_of(repo: &Path, name: &str) -> Value {
    record(repo)["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["target"] == name)
        .unwrap_or_else(|| panic!("no entry for {name}"))
        .clone()
}

/// A replayed level is saved without a projection marker, and the new entry
/// records no level.
fn assert_replayed(repo: &Path, name: &str, level: Value) {
    let application = entry_of(repo, name);
    assert_eq!(
        application["answers"],
        json!({ "name": "sample" }),
        "{name}"
    );
    assert_eq!(
        application["render_inputs"],
        json!({ "skipped": { "level": level } }),
        "{name}: only the replayed level is saved"
    );
}

#[test]
fn the_level_migration_replays_once_on_scripted_and_staged_routes_and_keeps_targets_apart() {
    let fixture = level_fixture(&["scripted", "staged"], Some("plain"));
    let (iso, repo, formal) = (fixture.iso.path(), fixture.repo.path(), &fixture.formal);
    let [scripted, staged, plain] = ["scripted", "staged", "plain"].map(|name| repo.join(name));
    let message = LEVEL_MOVE.to_owned();
    let none = envelope(iso, "none.json", formal, json!({}));

    // Scripted.
    let document = apply(iso, formal, &scripted, &none, &["--update"]);
    assert_eq!(document["status"], "applied", "{document}");
    assert!(
        support::document_messages(&document).contains(&message),
        "{document}"
    );
    commit_all(repo, "scripted");

    // Staged re-answer: a full answers document that does not name `level`.
    let output = toha(
        iso,
        &[
            os("stage"),
            os(formal),
            staged.as_os_str(),
            os("--update"),
            os("--reanswer"),
            os("--async"),
        ],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let full = envelope(iso, "full.json", formal, json!({ "name": "sample" }));
    let output = toha(iso, &[os("continue"), staged.as_os_str(), full.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = toha(iso, &[os("apply"), staged.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(&message),
        "{output:?}"
    );
    commit_all(repo, "staged");

    // The target that recorded a null level gets no message and saves its
    // own null, distinct from a missing key.
    let document = apply(iso, formal, &plain, &none, &["--update"]);
    assert_eq!(document["status"], "applied", "{document}");
    assert!(
        !support::document_messages(&document)
            .iter()
            .any(|m| m.starts_with("Move off")),
        "{document}"
    );
    commit_all(repo, "plain");
    assert_replayed(repo, "scripted", json!("tracked"));
    assert_replayed(repo, "staged", json!("tracked"));
    assert_replayed(repo, "plain", Value::Null);

    // A second update finds no recorded level: silent and already current.
    for target in [&scripted, &staged, &plain] {
        let document = apply(iso, formal, target, &none, &["--update"]);
        assert_eq!(document["status"], "already-current", "{document}");
        assert!(
            !support::document_messages(&document)
                .iter()
                .any(|m| m.starts_with("Move off")),
            "{document}"
        );
    }

    // A fresh 2.0.0 apply warns that the supplied level is unused and saves
    // nothing for it.
    let fresh = repo.join("fresh");
    let document = apply(iso, formal, &fresh, &fixture.tracked, &[]);
    assert_eq!(document["status"], "applied", "{document}");
    let messages = support::document_messages(&document);
    assert!(
        messages.contains(
            &"warning: answer for \"level\" was not used: the question was skipped".to_owned()
        ) && !messages.contains(&message),
        "{document}"
    );
    assert!(
        entry_of(repo, "fresh").get("render_inputs").is_none(),
        "{}",
        entry_of(repo, "fresh")
    );
}

/// The person route over a terminal. Like the repository's other terminal
/// tests it runs on Unix only: on Windows, expectrl's ConPTY child receives
/// only the variables set on the command as its whole environment, and its
/// output did not reach the session on the hosted runner.
#[cfg(unix)]
#[test]
fn the_level_migration_replays_once_on_the_person_route() {
    use expectrl::{Expect, Session};
    let fixture = level_fixture(&["person"], None);
    let (iso, repo, formal) = (fixture.iso.path(), fixture.repo.path(), &fixture.formal);
    let person = repo.join("person");

    // The replay settles every batch and the message follows the merge.
    let mut command = support::isolated_command(iso);
    command
        .arg("apply")
        .arg(support::refresh_template(formal))
        .arg(&person)
        .arg("--update");
    let mut session = Session::spawn(command).unwrap();
    session.expect(LEVEL_MOVE).unwrap();
    session.expect(expectrl::Eof).unwrap();
    commit_all(repo, "person");
    assert_replayed(repo, "person", json!("tracked"));

    // The repeat finds no recorded level: silent and already current.
    let output = support::isolated_command(iso)
        .arg("apply")
        .arg(formal)
        .arg(&person)
        .arg("--update")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Already current.") && !stdout.contains("Move off"),
        "{stdout}"
    );
}

/// One indirect read: (case, interview after `name` and the skipped level,
/// extra files, notes body).
type IndirectRead = (
    &'static str,
    &'static str,
    Vec<(&'static str, &'static str)>,
    &'static str,
);

/// Ways a 2.0.0 surface reads the skipped `level` or the previous answers
/// indirectly.
fn indirect_reads() -> Vec<IndirectRead> {
    vec![
        (
            "computed node",
            "  - { id: label, computed: \"level ~ ' level'\" }\n",
            vec![],
            "{{ label }}\nHello {{ name }}\n",
        ),
        (
            "included partial",
            "",
            vec![("partials/level.txt", "{{ level }} level\n")],
            "{% include 'partials/level.txt' %}Hello {{ name }}\n",
        ),
        (
            "macro",
            "",
            vec![],
            "{% macro show() %}{{ level }} level\n{% endmacro %}{{ show() }}Hello {{ name }}\n",
        ),
        (
            "alias",
            "",
            vec![],
            "{% set shown = level %}{{ shown }} level\nHello {{ name }}\n",
        ),
        (
            "read after a conditional loop-else binding",
            "",
            vec![],
            "{% for m in migrations %}{% else %}{% set level = 'none' %}{% endfor %}{{ level }} level\nHello {{ name }}\n",
        ),
        (
            "previous answers through a macro",
            "",
            vec![],
            "{% macro show(p) %}{{ p.answers.level or 'fresh' }} level\n{% endmacro %}{{ show(toha_previous) }}Hello {{ name }}\n",
        ),
        (
            "previous answers through a literal subscript",
            "",
            vec![],
            "{{ toha_previous['answers']['level'] or 'fresh' }} level\nHello {{ name }}\n",
        ),
        (
            "previous answers through a dynamic key",
            "",
            vec![],
            "{% set key = 'answers' %}{{ toha_previous[key].level or 'fresh' }} level\nHello {{ name }}\n",
        ),
        (
            "read inside a call block",
            "",
            vec![],
            "{% macro section(caller) %}{{ caller() }}{% endmacro %}{% call section() %}{{ level }} level\n{% endcall %}Hello {{ name }}\n",
        ),
        (
            "previous answers through a partial",
            "",
            vec![(
                "partials/level.txt",
                "{{ toha_previous.answers.level or 'fresh' }} level\n",
            )],
            "{% include 'partials/level.txt' %}Hello {{ name }}\n",
        ),
    ]
}

#[test]
fn indirect_reads_rebuild_the_merge_base_in_a_clone() {
    let skipped = "  - { id: level, type: text, prompt: Level, default: fresh, when: \"false\" }\n";
    for (case, extra, files, body) in indirect_reads() {
        let installed = install(
            "1.0.0",
            &format!("{NAME}{LEVEL}"),
            "",
            "Hello {{ name }}\n",
            json!({ "name": "sample", "level": "tracked" }),
        );
        let target = installed.target.path();
        let dir = installed.template.path();
        write(dir, "2.0.0", &format!("{NAME}{skipped}{extra}"), "", body);
        let yaml = std::fs::read_to_string(dir.join("template.yml"))
            .unwrap()
            .replace(
                "name: notes\n",
                "name: notes\ndata: { migrations: [layout] }\n",
            );
        std::fs::write(dir.join("template.yml"), yaml).unwrap();
        for (path, text) in &files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let document = installed.update_at(target);
        assert_eq!(document["status"], "applied", "{case}: {document}");
        assert!(
            notes(target).starts_with("tracked level\n"),
            "{case}: {}",
            notes(target)
        );
        let inputs = &entry(target)["render_inputs"];
        assert!(
            inputs["skipped"]["level"] == "tracked"
                || inputs["previous"]["answers"]["level"] == "tracked",
            "{case}: {inputs}"
        );
        std::fs::write(
            target.join("notes.txt"),
            format!("{}operator line\n", notes(target)),
        )
        .unwrap();
        commit_all(target, "2.0.0 with an operator line");
        let (_clone, project) = clone_without_recorded_blob(target);
        let document = installed.update_at(&project);
        assert_eq!(document["status"], "applied", "{case}: {document}");
        assert_eq!(
            document["merge"]["conflicted"],
            json!([]),
            "{case}: {document}"
        );
        assert_eq!(
            notes(&project),
            "fresh level\nHello sample\noperator line\n",
            "{case}: the repeat no longer sees the recorded level"
        );
    }
}

#[test]
fn an_explicit_null_skip_is_saved_apart_from_a_missing_one() {
    let installed = install(
        "1.0.0",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "level": null }),
    );
    let target = installed.target.path();
    let skipped = "  - { id: level, type: text, prompt: Level, default: fresh, when: \"false\" }\n";
    let document = installed.update(
        "2.0.0",
        &format!("{NAME}{skipped}"),
        "",
        "[{{ level }}]\nHello {{ name }}\n",
    );
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(
        notes(target),
        "[]\nHello sample\n",
        "the recorded null, not the default"
    );
    assert_eq!(
        entry(target)["render_inputs"],
        json!({ "skipped": { "level": null } })
    );
    std::fs::write(
        target.join("notes.txt"),
        "[]\nHello sample\noperator line\n",
    )
    .unwrap();
    commit_all(target, "2.0.0 with an operator line");
    let (_clone, project) = clone_without_recorded_blob(target);
    let document = installed.update_at(&project);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
    assert_eq!(notes(&project), "[fresh]\nHello sample\noperator line\n");
}

/// A folder template has no reproducible revision: a replacement uses
/// `--baseline`, sees the replaced entry through `toha_previous`, replays no
/// answer and records no render inputs.
#[test]
fn a_folder_baseline_projects_previous_answers_without_replay_or_render_inputs() {
    let body = "previous={{ toha_previous.answers.level }} skipped=[{{ level }}] {{ name }}\n";
    for staged_route in [false, true] {
        let iso = tempfile::tempdir().unwrap();
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write(
            template.path(),
            "1.0.0",
            &format!("{NAME}{LEVEL}"),
            "",
            "Hello {{ name }}\n",
        );
        target_repo(target.path());
        let folder = support::formal_name(template.path());
        let tracked = envelope(
            iso.path(),
            "tracked.json",
            &folder,
            json!({ "name": "sample", "level": "tracked" }),
        );
        assert_eq!(
            apply(iso.path(), &folder, target.path(), &tracked, &[])["status"],
            "applied"
        );
        commit_all(target.path(), "1.0.0");
        write(
            template.path(),
            "2.0.0",
            &format!("{NAME}{LEVEL_SKIPPED}"),
            LEVEL_MESSAGE,
            "Hello {{ name }}\n",
        );
        std::fs::write(template.path().join("template/previous.txt"), body).unwrap();
        let output = if staged_route {
            let output = toha(
                iso.path(),
                &[
                    os("stage"),
                    os(&folder),
                    target.path().as_os_str(),
                    os("--baseline"),
                    os("--async"),
                ],
            );
            assert_eq!(output.status.code(), Some(4), "{output:?}");
            let full = envelope(
                iso.path(),
                "full.json",
                &folder,
                json!({ "name": "sample" }),
            );
            let output = toha(
                iso.path(),
                &[os("continue"), target.path().as_os_str(), full.as_os_str()],
            );
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            toha(iso.path(), &[os("apply"), target.path().as_os_str()])
        } else {
            let answers = envelope(iso.path(), "b.json", &folder, json!({ "name": "sample" }));
            support::isolated_command(iso.path())
                .args([
                    os("apply"),
                    os(&folder),
                    target.path().as_os_str(),
                    os("--baseline"),
                    os("--answers"),
                    answers.as_os_str(),
                ])
                .output()
                .unwrap()
        };
        assert_eq!(output.status.code(), Some(0), "{staged_route}: {output:?}");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains("Move off"),
            "{staged_route}: no answer is replayed: {output:?}"
        );
        assert_eq!(
            std::fs::read_to_string(target.path().join("previous.txt")).unwrap(),
            "previous=tracked skipped=[] sample\n",
            "{staged_route}: the replaced entry's answer is visible, none is replayed"
        );
        let replaced = entry(target.path());
        assert_eq!(replaced["template_version"], "2.0.0");
        assert_eq!(replaced["answers"], json!({ "name": "sample" }));
        assert!(
            replaced.get("render_inputs").is_none(),
            "{staged_route}: no projection marker, previous answers or skipped data: {replaced}"
        );
    }
}

#[test]
fn an_undeclared_git_template_saves_skipped_inputs_and_keeps_local_edits() {
    let skipped = "  - { id: level, type: text, prompt: Level, default: fresh, when: \"false\" }\n";
    let installed = install(
        "",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "level": "tracked" }),
    );
    let target = installed.target.path();
    assert_eq!(record(target)["$schema"], toha::applied::SCHEMA_ID);
    let document = installed.update(
        "",
        &format!("{NAME}{skipped}"),
        "",
        "{{ level }} level\nHello {{ name }}\n",
    );
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(notes(target), "tracked level\nHello sample\n");
    let saved = record(target);
    assert_eq!(
        saved["$schema"],
        toha::applied::SCHEMA_ID_2,
        "a saved skipped input selects line 2"
    );
    let application = &saved["applications"][0];
    assert!(
        application.get("template_version").is_none(),
        "{application}"
    );
    assert_eq!(
        application["render_inputs"],
        json!({ "skipped": { "level": "tracked" } }),
        "no projection marker without a built-in read"
    );
    std::fs::write(
        target.join("notes.txt"),
        "tracked level\nHello sample\noperator line\n",
    )
    .unwrap();
    commit_all(target, "local edit");
    let (_clone, project) = clone_without_recorded_blob(target);

    // The next revision updates both the target and a clone without the
    // recorded blob; each rebuilds the ancestor and keeps the local edit.
    write(
        installed.template.path(),
        "",
        &format!("{NAME}{skipped}"),
        "",
        "v3\n{{ level }} level\nHello {{ name }}\n",
    );
    for checkout in [target, project.as_path()] {
        let document = installed.update_at(checkout);
        assert_eq!(document["status"], "applied", "{document}");
        assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
        assert_eq!(
            notes(checkout),
            "v3\nfresh level\nHello sample\noperator line\n"
        );
        assert!(entry(checkout).get("render_inputs").is_none());
        assert_eq!(
            record(checkout)["$schema"],
            toha::applied::SCHEMA_ID_2,
            "line 2 is kept"
        );
    }
}

#[test]
fn a_skipped_answer_no_surface_reads_is_not_saved() {
    let installed = install(
        "",
        &format!("{NAME}{LEVEL}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "level": "tracked" }),
    );
    let target = installed.target.path();
    let document = installed.update("", &format!("{NAME}{LEVEL_SKIPPED}"), "", "Hi {{ name }}\n");
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(notes(target), "Hi sample\n");
    let saved = record(target);
    assert_eq!(
        saved["$schema"],
        toha::applied::SCHEMA_ID,
        "nothing needs line 2"
    );
    let application = &saved["applications"][0];
    assert_eq!(application["answers"], json!({ "name": "sample" }));
    assert!(application.get("render_inputs").is_none(), "{application}");
}

/// `apply SOURCE TARGET --update --answers FILE` with `answers`, unparsed.
fn update_output(installed: &Installed, target: &Path, answers: Value) -> std::process::Output {
    let answers = envelope(installed.iso.path(), "u.json", &installed.formal, answers);
    support::isolated_command(installed.iso.path())
        .arg("apply")
        .arg(support::refresh_template(&installed.formal))
        .arg(target)
        .arg("--update")
        .arg("--answers")
        .arg(&answers)
        .output()
        .unwrap()
}

#[test]
fn a_recorded_answer_that_no_longer_fits_a_skipped_question_names_its_source() {
    let mode_text = "  - { id: mode, type: text, prompt: Mode }\n";
    let gone = "  - { id: gone, type: text, prompt: Gone }\n";
    let installed = install(
        "1.0.0",
        &format!("{NAME}{mode_text}{LEVEL}{gone}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "mode": "recorded-secret", "level": "tracked", "gone": "bye" }),
    );
    let target = installed.target.path();
    // 2.0.0 skips `mode` as a confirm, keeps `level` as a compatible skip and
    // removes `gone`.
    let mode_confirm = "  - { id: mode, type: confirm, prompt: Mode?, when: \"false\" }\n";
    write(
        installed.template.path(),
        "2.0.0",
        &format!("{NAME}{mode_confirm}{LEVEL_SKIPPED}"),
        "",
        "{{ level }} {{ mode }}\nHello {{ name }}\n",
    );
    let before = snapshot(target);
    let refused = |answers: Value, expected: &str, secret: &str| {
        let output = update_output(&installed, target, answers);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(stderr.trim_end(), expected);
        assert!(!stderr.contains(secret), "the value stays out: {stderr}");
        assert_eq!(snapshot(target), before, "{expected}");
    };
    refused(
        json!({}),
        "recorded answer for question \"mode\": must be true or false for a confirm question",
        "recorded-secret",
    );
    refused(
        json!({ "mode": "supplied-secret" }),
        "supplied answer for question \"mode\": must be true or false for a confirm question",
        "supplied-secret",
    );

    // A configured default is still refused where it is configured.
    let config = installed.iso.path().join("config/toha/config.yml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        format!(
            "template-defaults:\n  {:?}:\n    mode: configured-secret\n",
            installed.formal
        ),
    )
    .unwrap();
    let output = update_output(&installed, target, json!({}));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr.contains("template-defaults.")
            && stderr.contains(".mode: must be true or false")
            && !stderr.contains("recorded answer")
            && !stderr.contains("configured-secret"),
        "{stderr}"
    );
    assert_eq!(snapshot(target), before);
    std::fs::remove_file(&config).unwrap();

    // A value that fits settles the skipped question, and the compatible skip
    // and the removed question update normally.
    let output = update_output(&installed, target, json!({ "mode": true }));
    let document = result_document(&output);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(notes(target), "tracked True\nHello sample\n");
    let application = entry(target);
    assert_eq!(application["answers"], json!({ "name": "sample" }));
    assert_eq!(
        application["render_inputs"],
        json!({ "skipped": { "level": "tracked", "mode": true } })
    );
}

#[test]
fn an_omitted_optional_answer_is_recorded_so_its_key_is_present() {
    // Asked optional questions without a default, all omitted.
    let interview = format!(
        "{NAME}{LEVEL}  - {{ id: tags, type: multiselect, prompt: Tags, options: [a, b] }}\n  - {{ id: notes, type: text, prompt: Notes, loop: {{ min: 0 }} }}\n"
    );
    let installed = install(
        "1.0.0",
        &interview,
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample" }),
    );
    let target = installed.target.path();
    assert_eq!(
        entry(target)["answers"],
        json!({ "name": "sample", "level": null, "tags": [], "notes": [] }),
        "null for text, [] for lists"
    );
    let message = "  after-apply: \"{% for id in ['level', 'tags', 'notes', 'missing'] %}{{ id }}={{ id in toha_previous.answers }} {% endfor %}\"\n";
    let document = installed.update("2.0.0", NAME, message, "Hello {{ name }}\n");
    assert_eq!(document["status"], "applied", "{document}");
    assert!(
        support::document_messages(&document)
            .contains(&"level=True tags=True notes=True missing=False ".to_owned()),
        "{document}"
    );
}

/// The review's call-block case: the synthetic `caller` of a call block must
/// not hide a later read of a skipped question named `caller`.
#[test]
fn a_call_block_does_not_hide_a_later_read_of_a_skipped_caller() {
    let body = "{% macro section(caller) %}{{ caller() }}{% endmacro %}{% call section() %}heading{% endcall %}\ncaller={{ caller }}\nstable\n";
    let asked = "  - { id: caller, type: text, prompt: Caller }\n";
    let skipped =
        "  - { id: caller, type: text, prompt: Caller, default: fresh, when: \"false\" }\n";
    let installed = install(
        "1.0.0",
        &format!("{NAME}{asked}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "caller": "tracked" }),
    );
    let target = installed.target.path();
    let document = installed.update("2.0.0", &format!("{NAME}{skipped}"), "", body);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(notes(target), "heading\ncaller=tracked\nstable\n");
    assert_eq!(
        entry(target)["render_inputs"],
        json!({ "skipped": { "caller": "tracked" } })
    );
    // Commit only the edited file and the record, so the recorded blob never
    // enters history.
    std::fs::write(
        target.join("notes.txt"),
        "heading\ncaller=tracked\nstable\noperator line\n",
    )
    .unwrap();
    git(target, &["add", "notes.txt", ".toha.json"]);
    git(
        target,
        &["commit", "--quiet", "-m", "2.0.0 with an operator line"],
    );
    let (_clone, project) = clone_without_recorded_blob(target);
    write(
        installed.template.path(),
        "3.0.0",
        &format!("{NAME}{skipped}"),
        "",
        body,
    );
    for checkout in [project.as_path(), target] {
        let document = installed.update_at(checkout);
        assert_eq!(document["status"], "applied", "{document}");
        assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
        assert_eq!(
            notes(checkout),
            "heading\ncaller=fresh\nstable\noperator line\n",
            "the 3.0.0 candidate takes the default and keeps the operator line"
        );
    }
}

/// `git` answers kept exactly through render, record and replay, and whether
/// each draws the user-name warning: SSH logins and a plain URL do not, an
/// HTTPS user name, which can be a token, does.
const GIT_URLS: [(&str, bool); 4] = [
    ("git@example.invalid:demo/repo.git", false),
    ("ssh://deploy@example.invalid/demo/repo.git", false),
    ("https://token-value@example.invalid/demo/repo.git", true),
    ("https://example.invalid/demo/repo.git", false),
];
const GIT_ASKED: &str = "  - { id: remote, type: git, prompt: Remote }\n";
const GIT_SKIPPED: &str = "  - { id: remote, type: git, prompt: Remote, default: \"https://example.invalid/default.git\", when: \"false\" }\n";
const GIT_BODY: &str = "remote={{ remote }}\nstable\n";

/// Appends an operator line to `notes.txt` and commits only it and the
/// record, so the recorded blob never enters history.
fn edit_and_commit(target: &Path) {
    std::fs::write(
        target.join("notes.txt"),
        format!("{}operator line\n", notes(target)),
    )
    .unwrap();
    git(target, &["add", "notes.txt", ".toha.json"]);
    git(target, &["commit", "--quiet", "-m", "operator line"]);
}

/// The user-name warning appears exactly when expected and never shows the
/// URL or its user name.
fn assert_user_name_warning(text: &str, url: &str, warns: bool) {
    let warning = "warning: the git URL for \"remote\" includes a user name";
    assert_eq!(text.contains(warning), warns, "{url}: {text}");
    assert!(
        !text.contains("token-value"),
        "{url}: no user name is shown: {text}"
    );
    if warns {
        assert!(
            text.contains("storing a token there is insecure")
                && text.contains("Git credential helper")
                && text.contains(".toha.json"),
            "{url}: {text}"
        );
    }
}

#[test]
fn an_asked_git_answer_keeps_its_exact_spelling_through_record_and_replay() {
    for (url, warns) in GIT_URLS {
        let iso = tempfile::tempdir().unwrap();
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write(
            template.path(),
            "1.0.0",
            &format!("{NAME}{GIT_ASKED}"),
            "",
            GIT_BODY,
        );
        target_repo(target.path());
        let formal = support::versioned_template(template.path());
        let answers = envelope(
            iso.path(),
            "a.json",
            &formal,
            json!({ "name": "sample", "remote": url }),
        );
        let document = apply(iso.path(), &formal, target.path(), &answers, &[]);
        assert_eq!(document["status"], "applied", "{url}: {document}");
        assert_user_name_warning(
            &support::document_messages(&document).join("\n"),
            url,
            warns,
        );
        assert_eq!(notes(target.path()), format!("remote={url}\nstable\n"));
        assert_eq!(
            entry(target.path())["answers"]["remote"],
            json!(url),
            "{url}: the record keeps the accepted answer"
        );
        edit_and_commit(target.path());
        let (_clone, project) = clone_without_recorded_blob(target.path());
        write(
            template.path(),
            "1.1.0",
            &format!("{NAME}{GIT_ASKED}"),
            "",
            GIT_BODY,
        );
        let none = envelope(iso.path(), "none.json", &formal, json!({}));
        let document = apply(iso.path(), &formal, &project, &none, &["--update"]);
        assert_eq!(document["status"], "applied", "{url}: {document}");
        assert_eq!(
            document["merge"]["conflicted"],
            json!([]),
            "{url}: {document}"
        );
        assert_user_name_warning(
            &support::document_messages(&document).join("\n"),
            url,
            warns,
        );
        assert_eq!(
            notes(&project),
            format!("remote={url}\nstable\noperator line\n"),
            "{url}: the replayed answer renders the same bytes and the edit stays"
        );
        assert_eq!(entry(&project)["answers"]["remote"], json!(url));
    }
}

#[test]
fn a_skipped_git_answer_keeps_its_exact_spelling_through_the_merge_base() {
    for (url, warns) in GIT_URLS {
        let installed = install(
            "1.0.0",
            &format!("{NAME}{GIT_ASKED}"),
            "",
            "Hello {{ name }}\n",
            json!({ "name": "sample", "remote": "https://example.invalid/demo/old.git" }),
        );
        let target = installed.target.path();
        write(
            installed.template.path(),
            "2.0.0",
            &format!("{NAME}{GIT_SKIPPED}"),
            "",
            GIT_BODY,
        );
        let output = update_output(&installed, target, json!({ "remote": url }));
        let document = result_document(&output);
        assert_eq!(document["status"], "applied", "{url}: {document}");
        assert_user_name_warning(
            &support::document_messages(&document).join("\n"),
            url,
            warns,
        );
        assert_eq!(notes(target), format!("remote={url}\nstable\n"));
        assert_eq!(
            entry(target)["render_inputs"],
            json!({ "skipped": { "remote": url } }),
            "{url}: the saved input is the supplied URL"
        );
        edit_and_commit(target);
        let (_clone, project) = clone_without_recorded_blob(target);
        write(
            installed.template.path(),
            "3.0.0",
            &format!("{NAME}{GIT_SKIPPED}"),
            "",
            GIT_BODY,
        );
        let document = installed.update_at(&project);
        assert_eq!(document["status"], "applied", "{url}: {document}");
        assert_eq!(
            document["merge"]["conflicted"],
            json!([]),
            "{url}: {document}"
        );
        assert_user_name_warning(
            &support::document_messages(&document).join("\n"),
            url,
            false,
        );
        assert_eq!(
            notes(&project),
            "remote=https://example.invalid/default.git\nstable\noperator line\n",
            "{url}: the next update takes the default and keeps the edit"
        );
    }
}

#[test]
fn a_staged_apply_warns_about_a_user_name_before_writing() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write(
        template.path(),
        "1.0.0",
        &format!("{NAME}{GIT_ASKED}"),
        "",
        GIT_BODY,
    );
    target_repo(repo.path());
    let formal = support::versioned_template(template.path());
    let target = repo.path().join("staged");
    let output = toha(
        iso.path(),
        &[os("stage"), os(&formal), target.as_os_str(), os("--async")],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let url = "https://token-value@example.invalid/demo/repo.git";
    let answers = envelope(
        iso.path(),
        "a.json",
        &formal,
        json!({ "name": "sample", "remote": url }),
    );
    let output = toha(
        iso.path(),
        &[os("continue"), target.as_os_str(), answers.as_os_str()],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        !target.join("notes.txt").exists(),
        "continue writes nothing"
    );
    let output = toha(iso.path(), &[os("apply"), target.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let applied = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_user_name_warning(&applied, url, true);
    let warning = applied.find("warning: the git URL").unwrap();
    assert!(
        warning < applied.find("notes.txt").unwrap()
            && warning < applied.find("saved applied record").unwrap(),
        "the warning comes before the written files: {applied}"
    );
    assert_eq!(
        entry_of(repo.path(), "staged")["answers"]["remote"],
        json!(url)
    );
}

#[test]
fn a_git_password_is_refused_on_the_asked_and_skipped_paths() {
    let secrets = [
        "https://deploy:secret-value@example.invalid/demo/repo.git",
        "ssh://deploy:secret-value@example.invalid/demo/repo.git",
    ];
    let installed = install(
        "1.0.0",
        &format!("{NAME}{GIT_ASKED}"),
        "",
        "Hello {{ name }}\n",
        json!({ "name": "sample", "remote": "https://example.invalid/demo/old.git" }),
    );
    let target = installed.target.path();
    write(
        installed.template.path(),
        "2.0.0",
        &format!("{NAME}{GIT_SKIPPED}"),
        "",
        GIT_BODY,
    );
    let before = snapshot(target);
    let shown = |output: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    for secret_url in secrets {
        // Skipped: an override with a password is refused before anything runs.
        let output = update_output(&installed, target, json!({ "remote": secret_url }));
        let text = shown(&output);
        assert_ne!(output.status.code(), Some(0), "{secret_url}: {text}");
        assert!(
            text.contains("with a password is not accepted") && !text.contains("secret-value"),
            "{secret_url}: {text}"
        );
        assert_eq!(snapshot(target), before, "{secret_url}");
    }
    // Asked: a fresh apply refuses it before writing.
    write(
        installed.template.path(),
        "4.0.0",
        &format!("{NAME}{GIT_ASKED}"),
        "",
        GIT_BODY,
    );
    let fresh = tempfile::tempdir().unwrap();
    target_repo(fresh.path());
    let fresh_before = snapshot(fresh.path());
    for secret_url in secrets {
        let answers = envelope(
            installed.iso.path(),
            "p.json",
            &installed.formal,
            json!({ "name": "sample", "remote": secret_url }),
        );
        let output = support::isolated_command(installed.iso.path())
            .arg("apply")
            .arg(support::refresh_template(&installed.formal))
            .arg(fresh.path())
            .arg("--answers")
            .arg(&answers)
            .output()
            .unwrap();
        let text = shown(&output);
        assert_ne!(output.status.code(), Some(0), "{secret_url}: {text}");
        assert!(
            text.contains("with a password is not accepted") && !text.contains("secret-value"),
            "{secret_url}: {text}"
        );
        assert_eq!(snapshot(fresh.path()), fresh_before, "{secret_url}");
    }
}

/// The person route prints the user-name warning before the written files.
#[cfg(unix)]
#[test]
fn a_person_apply_warns_about_a_user_name_before_writing() {
    use expectrl::{Expect, Session};
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write(
        template.path(),
        "1.0.0",
        &format!("{NAME}{GIT_ASKED}"),
        "",
        GIT_BODY,
    );
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let mut command = support::isolated_command(iso.path());
    command.arg("apply").arg(&formal).arg(target.path());
    let mut session = Session::spawn(command).unwrap();
    session.expect("Name").unwrap();
    session.send_line("sample").unwrap();
    session.expect("Remote").unwrap();
    session
        .send_line("https://token-value@example.invalid/demo/repo.git")
        .unwrap();
    let before = session
        .expect("warning: the git URL for \"remote\" includes a user name")
        .unwrap();
    assert!(
        !String::from_utf8_lossy(before.before()).contains("notes.txt"),
        "nothing is listed as written before the warning"
    );
    session.expect("notes.txt").unwrap();
    session.expect(expectrl::Eof).unwrap();
    assert_eq!(
        entry(target.path())["answers"]["remote"],
        json!("https://token-value@example.invalid/demo/repo.git")
    );
}

const USER_URL: &str = "https://token-value@example.invalid/demo/repo.git";
const USER_WARNING: &str = "warning: the git URL for \"remote\" includes a user name";

/// Standard output and standard error of a run, for assertions on both.
fn streams(output: &std::process::Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A scripted result: standard output is one JSON document whose `messages`
/// hold the warning once, and standard error shows it once.
fn assert_scripted_warning(output: &std::process::Output) -> Value {
    let (stdout, stderr) = streams(output);
    let document: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is one JSON document ({e}): {stdout}"));
    let messages = support::document_messages(&document);
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.starts_with(USER_WARNING))
            .count(),
        1,
        "{document}"
    );
    assert_eq!(stderr.matches(USER_WARNING).count(), 1, "{stderr}");
    assert!(
        !document["messages"].to_string().contains("token-value"),
        "the warning never shows the URL: {document}"
    );
    assert!(!stderr.contains("token-value"), "{stderr}");
    document
}

/// The git interview of the warning tests at `version`, with a `format`
/// expression when given, rendering the answer in `notes.txt`.
fn write_git(dir: &Path, version: &str, format: Option<&str>) {
    let format = format
        .map(|f| format!(", format: \"{f}\""))
        .unwrap_or_default();
    write(
        dir,
        version,
        &format!("{NAME}  - {{ id: remote, type: git, prompt: Remote{format} }}\n"),
        "",
        &format!("remote={{{{ remote }}}}\nrelease {version}\n"),
    );
}

#[test]
fn the_user_name_warning_comes_before_writes_once_on_scripted_and_staged_routes() {
    // Scripted fresh apply.
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_git(template.path(), "1.0.0", None);
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(
        iso.path(),
        "user.json",
        &formal,
        json!({ "name": "sample", "remote": USER_URL }),
    );
    let output = support::isolated_command(iso.path())
        .args([
            os("apply"),
            os(&formal),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ])
        .output()
        .unwrap();
    assert_eq!(assert_scripted_warning(&output)["status"], "applied");
    assert_eq!(entry(target.path())["answers"]["remote"], json!(USER_URL));
    commit_all(target.path(), "1.0.0");

    // Scripted update: the replayed answer warns again.
    write_git(template.path(), "1.1.0", None);
    let none = envelope(iso.path(), "none.json", &formal, json!({}));
    let output = support::isolated_command(iso.path())
        .arg("apply")
        .arg(support::refresh_template(&formal))
        .arg(target.path())
        .args([os("--update"), os("--answers"), none.as_os_str()])
        .output()
        .unwrap();
    assert_eq!(assert_scripted_warning(&output)["status"], "applied");
    commit_all(target.path(), "1.1.0");

    // Staged update completed by continue, then applied.
    write_git(template.path(), "1.2.0", None);
    support::refresh_template(&formal);
    let output = toha(
        iso.path(),
        &[
            os("stage"),
            os(&formal),
            target.path().as_os_str(),
            os("--update"),
            os("--reanswer"),
            os("--async"),
        ],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let output = toha(
        iso.path(),
        &[
            os("continue"),
            target.path().as_os_str(),
            answers.as_os_str(),
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = toha(iso.path(), &[os("apply"), target.path().as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let (stdout, stderr) = streams(&output);
    let shown = format!("{stderr}{stdout}");
    assert_eq!(
        shown.matches(USER_WARNING).count(),
        1,
        "shown once: {shown}"
    );
    assert!(!shown.contains("token-value"), "{shown}");
    assert_eq!(
        notes(target.path()),
        format!("remote={USER_URL}\nrelease 1.2.0\n")
    );
}

/// Makes a directory unwritable for the rest of a test and writable again
/// when dropped, so a run that reaches a project write fails there.
#[cfg(unix)]
struct ReadOnly(PathBuf);
#[cfg(unix)]
impl ReadOnly {
    fn new(dir: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        Self(dir.to_path_buf())
    }
}
#[cfg(unix)]
impl Drop for ReadOnly {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// The warning is shown before the first project write: with the project
/// unwritable each route fails at that write, and the warning, which the
/// earlier code showed only with a written result, has already appeared.
#[cfg(unix)]
#[test]
fn the_user_name_warning_is_shown_before_the_first_project_write() {
    use expectrl::{Expect, Session};
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    write_git(template.path(), "1.0.0", None);
    let formal = support::versioned_template(template.path());
    let user = envelope(
        iso.path(),
        "user.json",
        &formal,
        json!({ "name": "sample", "remote": USER_URL }),
    );
    let none = envelope(iso.path(), "none.json", &formal, json!({}));
    let installed = |name: &str| {
        let target = iso.path().join(name);
        std::fs::create_dir_all(&target).unwrap();
        target_repo(&target);
        write_git(template.path(), "1.0.0", None);
        let output = support::isolated_command(iso.path())
            .arg("apply")
            .arg(support::refresh_template(&formal))
            .arg(&target)
            .arg("--answers")
            .arg(&user)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        commit_all(&target, "1.0.0");
        target
    };
    let unchanged = |target: &Path, before: &[(String, Vec<u8>)]| {
        assert_eq!(snapshot(target), before, "nothing was written");
    };

    // Scripted fresh apply.
    let fresh = iso.path().join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    target_repo(&fresh);
    let before = snapshot(&fresh);
    {
        let _lock = ReadOnly::new(&fresh);
        let output = support::isolated_command(iso.path())
            .arg("apply")
            .arg(support::refresh_template(&formal))
            .arg(&fresh)
            .arg("--answers")
            .arg(&user)
            .output()
            .unwrap();
        let (stdout, stderr) = streams(&output);
        assert!(!output.status.success(), "the write fails: {output:?}");
        assert_eq!(stderr.matches(USER_WARNING).count(), 1, "{stderr}");
        assert!(!format!("{stdout}{stderr}").contains("token-value"));
    }
    unchanged(&fresh, &before);

    // Scripted update.
    let scripted = installed("scripted");
    write_git(template.path(), "1.1.0", None);
    support::refresh_template(&formal);
    let before = snapshot(&scripted);
    {
        let _lock = ReadOnly::new(&scripted);
        let output = support::isolated_command(iso.path())
            .args([
                os("apply"),
                os(&formal),
                scripted.as_os_str(),
                os("--update"),
                os("--answers"),
                none.as_os_str(),
            ])
            .output()
            .unwrap();
        let (_, stderr) = streams(&output);
        assert!(!output.status.success(), "the write fails: {output:?}");
        assert_eq!(stderr.matches(USER_WARNING).count(), 1, "{stderr}");
    }
    unchanged(&scripted, &before);

    // Interactive update over a terminal.
    let person = installed("person");
    write_git(template.path(), "1.1.0", None);
    support::refresh_template(&formal);
    let before = snapshot(&person);
    {
        let _lock = ReadOnly::new(&person);
        let mut command = support::isolated_command(iso.path());
        command
            .arg("apply")
            .arg(&formal)
            .arg(&person)
            .arg("--update");
        let mut session = Session::spawn(command).unwrap();
        session.expect(USER_WARNING).unwrap();
        session.expect(expectrl::Eof).unwrap();
    }
    unchanged(&person, &before);

    // Staged update completed by continue, then applied.
    let staged = installed("staged");
    write_git(template.path(), "1.1.0", None);
    support::refresh_template(&formal);
    let output = toha(
        iso.path(),
        &[
            os("stage"),
            os(&formal),
            staged.as_os_str(),
            os("--update"),
            os("--reanswer"),
            os("--async"),
        ],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let output = toha(
        iso.path(),
        &[os("continue"), staged.as_os_str(), user.as_os_str()],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let before = snapshot(&staged);
    {
        let _lock = ReadOnly::new(&staged);
        let output = toha(iso.path(), &[os("apply"), staged.as_os_str()]);
        let (stdout, stderr) = streams(&output);
        assert!(!output.status.success(), "the write fails: {output:?}");
        assert_eq!(
            format!("{stderr}{stdout}").matches(USER_WARNING).count(),
            1,
            "{stderr}{stdout}"
        );
    }
    unchanged(&staged, &before);
}

#[test]
fn a_formatted_git_answer_warns_once_when_the_recorded_or_rendered_url_has_a_user_name() {
    // (case, format, answer, rendered remote, warns)
    let cases = [
        (
            "the format drops the recorded user name",
            "value | replace('token-value@', '')",
            USER_URL,
            "https://example.invalid/demo/repo.git",
            true,
        ),
        (
            "the format adds a user name to what renders",
            "value | replace('https://', 'https://added-name@')",
            "https://example.invalid/demo/repo.git",
            "https://added-name@example.invalid/demo/repo.git",
            true,
        ),
        (
            "neither has one",
            "value | lower",
            "https://example.invalid/demo/Repo.git",
            "https://example.invalid/demo/repo.git",
            false,
        ),
    ];
    for (case, format, answer, rendered, warns) in cases {
        let iso = tempfile::tempdir().unwrap();
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write_git(template.path(), "1.0.0", Some(format));
        target_repo(target.path());
        let formal = support::versioned_template(template.path());
        let answers = envelope(
            iso.path(),
            "a.json",
            &formal,
            json!({ "name": "sample", "remote": answer }),
        );
        let output = support::isolated_command(iso.path())
            .args([
                os("apply"),
                os(&formal),
                target.path().as_os_str(),
                os("--answers"),
                answers.as_os_str(),
            ])
            .output()
            .unwrap();
        let (stdout, stderr) = streams(&output);
        let document: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(document["status"], "applied", "{case}: {document}");
        let in_messages = support::document_messages(&document)
            .iter()
            .filter(|m| m.starts_with(USER_WARNING))
            .count();
        assert_eq!(in_messages, usize::from(warns), "{case}: {document}");
        assert_eq!(
            stderr.matches(USER_WARNING).count(),
            usize::from(warns),
            "{case}: {stderr}"
        );
        let warnings = format!("{}{stderr}", document["messages"]);
        assert!(
            !warnings.contains("token-value") && !warnings.contains("added-name"),
            "{case}: no value is shown: {warnings}"
        );
        assert_eq!(
            notes(target.path()),
            format!("remote={rendered}\nrelease 1.0.0\n"),
            "{case}: the format still shapes what renders"
        );
        assert_eq!(
            entry(target.path())["answers"]["remote"],
            json!(answer),
            "{case}: the record keeps the accepted answer"
        );
    }
}
