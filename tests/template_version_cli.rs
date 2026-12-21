// ---
// relationships:
//   implements:
//     - applied-record
//     - template-upgrades
// ---
//! Declared template versions through the binary: what a fresh apply, an
//! update and a baseline record, how `toha_previous` reaches the template, and
//! the downgrade consent on every route.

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

/// The notes template: one text question and one rendered file. `version` is
/// the declaration, if any; `body` renders `notes.txt`.
fn write_template(dir: &Path, version: Option<&str>, body: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    let declaration = version
        .map(|v| format!("version: {v}\n"))
        .unwrap_or_default();
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: notes\n{declaration}interview:\n  - id: name\n    type: text\n    prompt: Name\n    required: true\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("template/notes.txt"), body).unwrap();
}

/// The migration body: a note shown only when upgrading from below 2.0.0.
const MIGRATION: &str = "{% if toha_previous.version | version_before('2.0.0') %}upgraded from {{ toha_previous.version }}\n{% endif %}Hello {{ name }}\n";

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

/// `toha apply ARGS...` in the isolated environment.
fn apply(iso: &Path, args: &[&std::ffi::OsStr]) -> std::process::Output {
    let mut command = support::isolated_command(iso);
    command.arg("apply").args(args);
    command.output().unwrap()
}

fn os<S: AsRef<std::ffi::OsStr> + ?Sized>(value: &S) -> &std::ffi::OsStr {
    value.as_ref()
}

#[test]
fn a_fresh_apply_records_the_declared_version_and_what_its_render_read() {
    let iso = tempfile::tempdir().unwrap();
    // (declaration, body, expected template_version, expected render_inputs, line)
    let cases = [
        (
            Some("2.0.0"),
            MIGRATION,
            json!("2.0.0"),
            json!({ "projection": 2, "previous": { "version": null } }),
            toha::applied::SCHEMA_ID_2,
        ),
        (
            Some("2.0.0+build.7"),
            "Hello {{ name }}\n",
            json!("2.0.0+build.7"),
            Value::Null,
            toha::applied::SCHEMA_ID_2,
        ),
        (
            None,
            "{{ toha_template_version }}\n",
            Value::Null,
            json!({ "projection": 2 }),
            toha::applied::SCHEMA_ID_2,
        ),
        (
            None,
            "Hello {{ name }}\n",
            Value::Null,
            Value::Null,
            toha::applied::SCHEMA_ID,
        ),
    ];
    for (version, body, recorded_version, render_inputs, line) in cases {
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write_template(template.path(), version, body);
        target_repo(target.path());
        let formal = support::versioned_template(template.path());
        let answers = envelope(iso.path(), "a.json", &formal, json!({ "name": "sample" }));
        let output = apply(
            iso.path(),
            &[
                os(&formal),
                target.path().as_os_str(),
                os("--answers"),
                answers.as_os_str(),
            ],
        );
        assert!(output.status.success(), "{version:?}: {output:?}");
        let saved = record(target.path());
        assert_eq!(saved["$schema"], line, "{version:?} {body}");
        let entry = &saved["applications"][0];
        assert_eq!(entry["template_version"], recorded_version, "{version:?}");
        assert_eq!(entry["render_inputs"], render_inputs, "{version:?} {body}");
    }
}

#[test]
fn a_folder_apply_keeps_its_version_but_records_no_render_inputs() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("2.0.0"), MIGRATION);
    target_repo(target.path());
    let formal = support::formal_name(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({ "name": "sample" }));
    let output = apply(
        iso.path(),
        &[
            os(&formal),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let saved = record(target.path());
    assert_eq!(saved["$schema"], toha::applied::SCHEMA_ID_2);
    let entry = &saved["applications"][0];
    assert_eq!(entry["commit"], Value::Null);
    assert_eq!(entry["template_version"], "2.0.0");
    assert!(entry.get("render_inputs").is_none(), "{entry}");
    assert_eq!(
        std::fs::read_to_string(target.path().join("notes.txt")).unwrap(),
        "Hello sample\n",
        "a fresh apply has no previous version"
    );

    // An unversioned folder template that reads a built-in still selects
    // line 2, with no line 2 member to write.
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), None, "{{ toha_previous.version }}\n");
    target_repo(target.path());
    let formal = support::formal_name(template.path());
    let answers = envelope(iso.path(), "b.json", &formal, json!({ "name": "sample" }));
    let output = apply(
        iso.path(),
        &[
            os(&formal),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let saved = record(target.path());
    assert_eq!(saved["$schema"], toha::applied::SCHEMA_ID_2);
    let entry = &saved["applications"][0];
    assert!(entry.get("template_version").is_none() && entry.get("render_inputs").is_none());
}
