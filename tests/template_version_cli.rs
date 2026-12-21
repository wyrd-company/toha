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

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "--quiet", "-m", message]);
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

fn entry(target: &Path) -> Value {
    record(target)["applications"][0].clone()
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

/// `apply SOURCE TARGET --update|--baseline --answers FILE EXTRA...`.
fn replace(
    iso: &Path,
    source: &str,
    target: &Path,
    mode: &str,
    answers: &Path,
    extra: &[&str],
) -> std::process::Output {
    let mut command = support::isolated_command(iso);
    command
        .arg("apply")
        .arg(support::refresh_template(source))
        .arg(target)
        .arg(mode)
        .arg("--answers")
        .arg(answers)
        .args(extra);
    command.output().unwrap()
}

/// Rewrites the template's version and body and commits a Git template.
fn revise(template: &Path, source: &str, version: Option<&str>, body: &str) {
    write_template(template, version, body);
    support::refresh_template(source);
}

fn notes(target: &Path) -> String {
    std::fs::read_to_string(target.join("notes.txt")).unwrap()
}

/// The result document on standard output. A run that wrote none fails with
/// its exit status and standard error, so a refusal is not reported as a
/// parse failure.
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

fn status(output: &std::process::Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    support::first_document(&output.stdout)["status"].clone()
}

/// A fresh Git application of the notes template at `version`, committed.
fn installed(
    iso: &Path,
    version: Option<&str>,
    body: &str,
) -> (tempfile::TempDir, tempfile::TempDir, String, PathBuf) {
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), version, body);
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso, "answers.json", &formal, json!({ "name": "sample" }));
    let output = apply(
        iso,
        &[
            os(&formal),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    commit_all(target.path(), "fresh");
    (template, target, formal, answers)
}

#[test]
fn successive_updates_see_the_previous_version_and_reproduce_their_render() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), MIGRATION);
    assert_eq!(
        notes(target.path()),
        "Hello sample\n",
        "fresh: no previous version"
    );

    // 1.0.0 -> 2.0.0: the migration note renders from the installed version.
    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(status(&output), "applied");
    assert_eq!(notes(target.path()), "upgraded from 1.0.0\nHello sample\n");
    let saved = entry(target.path());
    assert_eq!(saved["template_version"], "2.0.0");
    assert_eq!(
        saved["render_inputs"],
        json!({ "projection": 2, "previous": { "version": "1.0.0" } })
    );
    assert_eq!(record(target.path())["$schema"], toha::applied::SCHEMA_ID_2);
    commit_all(target.path(), "2.0.0");

    // A repeat at 2.0.0 sees 2.0.0 as previous, so the note goes. Its merge
    // base renders the 2.0.0 template with the saved 1.0.0 input, so the
    // ancestor verifies against the committed blob and the note is removed
    // as an unchanged template line.
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(status(&output), "applied", "{output:?}");
    assert_eq!(notes(target.path()), "Hello sample\n");
    assert_eq!(
        entry(target.path())["render_inputs"],
        json!({ "projection": 2, "previous": { "version": "2.0.0" } }),
        "the replacement keeps only its own single projection"
    );
    commit_all(target.path(), "repeat");

    // The next repeat changes nothing: already-current, record untouched.
    let before = std::fs::read(target.path().join(".toha.json")).unwrap();
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(status(&output), "already-current");
    assert_eq!(
        std::fs::read(target.path().join(".toha.json")).unwrap(),
        before
    );
}

#[test]
fn an_operator_edit_to_a_migration_line_conflicts_when_the_repeat_drops_it() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), MIGRATION);
    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    assert_eq!(
        status(&replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[]
        )),
        "applied"
    );
    commit_all(target.path(), "2.0.0");
    std::fs::write(
        target.path().join("notes.txt"),
        "upgraded from 1.0.0, then edited\nHello sample\n",
    )
    .unwrap();
    commit_all(target.path(), "operator edit");
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    let document = result_document(&output);
    assert_eq!(
        document["merge"]["conflicted"],
        json!(["notes.txt"]),
        "{document}"
    );
}

#[test]
fn a_message_only_migration_is_silent_and_already_current_on_repeat() {
    let iso = tempfile::tempdir().unwrap();
    let message = |version: &str| {
        format!(
            "name: notes\nversion: {version}\ninterview:\n  - id: name\n    type: text\n    prompt: Name\n    required: true\nmessages:\n  after-apply: \"{{% if toha_previous.version | version_before('2.0.0') %}}Migrated from {{{{ toha_previous.version }}}}.{{% endif %}}\"\n"
        )
    };
    let (template, target, formal, answers) =
        installed(iso.path(), Some("1.0.0"), "Hello {{ name }}\n");
    std::fs::write(template.path().join("template.yml"), message("2.0.0")).unwrap();
    support::refresh_template(&formal);
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(status(&output), "applied");
    assert_eq!(
        support::document_messages(&result_document(&output)),
        vec!["Migrated from 1.0.0.".to_owned()],
        "the scripted result carries the one-time instruction"
    );
    assert_eq!(entry(target.path())["template_version"], "2.0.0");
    commit_all(target.path(), "2.0.0");
    let before = std::fs::read(target.path().join(".toha.json")).unwrap();
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    let document = result_document(&output);
    assert_eq!(document["status"], "already-current", "{document}");
    assert!(
        support::document_messages(&document).is_empty(),
        "{document}"
    );
    assert_eq!(
        std::fs::read(target.path().join(".toha.json")).unwrap(),
        before,
        "a difference confined to render inputs writes nothing"
    );
}

/// Every byte under the target, including the record and the Git index.
fn snapshot(target: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for item in std::fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                if name != ".git" {
                    walk(root, &path, out);
                }
            } else {
                out.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = vec![(
        ".git/index".into(),
        std::fs::read(target.join(".git/index")).unwrap(),
    )];
    walk(target, target, &mut out);
    out.sort();
    out
}

#[test]
fn a_scripted_downgrade_is_refused_without_allow_downgrade() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) =
        installed(iso.path(), Some("2.0.0"), "v2 Hello {{ name }}\n");
    revise(
        template.path(),
        &formal,
        Some("1.4.0"),
        "v1 Hello {{ name }}\n",
    );
    let before = snapshot(target.path());
    for extra in [&[][..], &["--dry-run"][..], &["--force", "--trust"][..]] {
        let output = replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            extra,
        );
        assert_eq!(output.status.code(), Some(1), "{extra:?}: {output:?}");
        let document = result_document(&output);
        assert_eq!(document["status"], "error");
        assert_eq!(document["kind"], "input", "{document}");
        let message = document["message"].as_str().unwrap();
        assert!(
            message.contains("2.0.0") && message.contains("1.4.0"),
            "{message}"
        );
        let retry = document["commands"][0].as_str().unwrap();
        assert!(
            retry.contains("--update") && retry.contains("--allow-downgrade"),
            "{retry}"
        );
        assert_eq!(
            snapshot(target.path()),
            before,
            "{extra:?}: refusal changes nothing"
        );
        assert!(
            !support::staged_dir(iso.path()).exists()
                || std::fs::read_dir(support::staged_dir(iso.path()))
                    .unwrap()
                    .next()
                    .is_none(),
            "refusal stages nothing"
        );
    }
    // With consent the downgrade applies and records the lower version.
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &["--allow-downgrade"],
    );
    assert_eq!(status(&output), "applied");
    assert_eq!(notes(target.path()), "v1 Hello sample\n");
    assert_eq!(entry(target.path())["template_version"], "1.4.0");
}

#[test]
fn consent_keeps_the_ordinary_merge_protections() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) =
        installed(iso.path(), Some("2.0.0"), "v2 Hello {{ name }}\n");
    std::fs::write(target.path().join("notes.txt"), "operator Hello sample\n").unwrap();
    commit_all(target.path(), "operator edit");
    revise(
        template.path(),
        &formal,
        Some("1.4.0"),
        "v1 Hello {{ name }}\n",
    );
    let consented = |extra: &[&str]| {
        let mut args = vec!["--allow-downgrade"];
        args.extend_from_slice(extra);
        replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &args,
        )
    };
    // A dirty target is still refused.
    std::fs::write(target.path().join("README.md"), "dirty\n").unwrap();
    let output = consented(&[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("uncommitted changes"),
        "{output:?}"
    );
    git(target.path(), &["checkout", "--", "README.md"]);
    // An operator edit to the changed line still conflicts.
    let document = result_document(&consented(&[]));
    assert_eq!(
        document["merge"]["conflicted"],
        json!(["notes.txt"]),
        "{document}"
    );
}

#[test]
fn a_nonterminal_downgrade_names_the_flag_on_standard_error() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, _answers) =
        installed(iso.path(), Some("2.0.0"), "v2 Hello {{ name }}\n");
    revise(
        template.path(),
        &formal,
        Some("1.4.0"),
        "v1 Hello {{ name }}\n",
    );
    let before = snapshot(target.path());
    let mut command = support::isolated_command(iso.path());
    command
        .arg("apply")
        .arg(&formal)
        .arg(target.path())
        .arg("--update")
        .stdin(std::process::Stdio::null());
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("2.0.0")
            && stderr.contains("1.4.0")
            && stderr.contains("--allow-downgrade"),
        "{stderr}"
    );
    assert_eq!(snapshot(target.path()), before);
}

#[test]
fn other_modes_reject_allow_downgrade_as_a_usage_error() {
    let iso = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    for args in [
        vec!["apply", "template", "target", "--allow-downgrade"],
        vec!["apply", "target", "--allow-downgrade"],
        vec!["stage", "template", "target", "--allow-downgrade"],
    ] {
        let mut command = support::isolated_command(iso.path());
        command.args(&args).current_dir(target.path());
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--update") && stderr.contains("--baseline"),
            "{stderr}"
        );
    }
}

#[test]
fn upgrades_equal_and_unknown_versions_need_no_consent() {
    let iso = tempfile::tempdir().unwrap();
    // (installed, incoming): upgrade, equal precedence, unknown either side.
    for (from, to) in [
        (Some("1.0.0"), Some("1.1.0")),
        (Some("1.0.0+a"), Some("1.0.0+b")),
        (None, Some("0.1.0")),
        (Some("3.0.0"), None),
    ] {
        let (template, target, formal, answers) = installed(iso.path(), from, "Hello {{ name }}\n");
        revise(template.path(), &formal, to, "Hi {{ name }}\n");
        let output = replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[],
        );
        assert_eq!(status(&output), "applied", "{from:?} -> {to:?}");
        assert_eq!(
            entry(target.path())["template_version"],
            to.map_or(Value::Null, |v| json!(v)),
            "{from:?} -> {to:?}"
        );
    }
}

#[test]
fn a_recorded_version_that_disagrees_with_its_revision_is_refused() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) =
        installed(iso.path(), Some("1.0.0"), "Hello {{ name }}\n");
    let mut saved = record(target.path());
    saved["applications"][0]["template_version"] = json!("1.0.0+edited");
    std::fs::write(
        target.path().join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&saved).unwrap()),
    )
    .unwrap();
    commit_all(target.path(), "hand edit");
    revise(template.path(), &formal, Some("2.0.0"), "Hi {{ name }}\n");
    let before = snapshot(target.path());
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(".toha.json")
            && stderr.contains("1.0.0+edited")
            && stderr.contains("declares version 1.0.0")
            && stderr.contains("reconcile"),
        "{stderr}"
    );
    assert_eq!(snapshot(target.path()), before);
}

/// `toha ARGS...` in the isolated environment with no terminal input.
fn toha(iso: &Path, args: &[&std::ffi::OsStr]) -> std::process::Output {
    let mut command = support::isolated_command(iso);
    command.args(args).stdin(std::process::Stdio::null());
    command.output().unwrap()
}

/// The one staged record under the isolated state directory, if any.
fn staged(iso: &Path) -> Option<(PathBuf, Value)> {
    let dir = support::staged_dir(iso);
    let path = std::fs::read_dir(&dir).ok()?.next()?.unwrap().path();
    let value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    Some((path, value))
}

#[test]
fn a_staged_update_downgrade_needs_the_flag_at_stage_and_never_asks_again() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, _answers) =
        installed(iso.path(), Some("2.0.0"), "v2 Hello {{ name }}\n");
    revise(
        template.path(),
        &formal,
        Some("1.4.0"),
        "v1 Hello {{ name }}\n",
    );
    let stage = |extra: &[&str]| {
        let mut args = vec![
            os("stage"),
            os(&formal),
            target.path().as_os_str(),
            os("--update"),
            os("--async"),
        ];
        args.extend(extra.iter().map(os));
        toha(iso.path(), &args)
    };
    let output = stage(&[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("2.0.0")
            && stderr.contains("1.4.0")
            && stderr.contains("toha stage --update --allow-downgrade"),
        "{stderr}"
    );
    assert!(staged(iso.path()).is_none(), "refusal stages nothing");

    let output = stage(&["--allow-downgrade"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let (_, saved) = staged(iso.path()).expect("a stage");
    assert_eq!(
        saved["downgrade"],
        json!({ "installed": "2.0.0", "incoming": "1.4.0" })
    );
    let output = toha(iso.path(), &[os("apply"), target.path().as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(notes(target.path()), "v1 Hello sample\n");
    assert_eq!(entry(target.path())["template_version"], "1.4.0");
    assert!(
        staged(iso.path()).is_none(),
        "the applied stage is consumed"
    );
}

/// A folder template at `version` whose body reports the previous version.
const PREVIOUS: &str = "{{ toha_previous.version }} {{ name }}\n";

/// A body that reports both previous members a baseline projects.
const PRESENCE: &str = "{{ toha_previous.exists }} {{ toha_previous.version }} {{ name }}\n";

#[test]
fn a_staged_folder_baseline_binds_consent_to_both_versions_and_its_entry() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("2.0.0"), "Hello {{ name }}\n");
    target_repo(target.path());
    let folder = support::formal_name(template.path());
    let answers = envelope(iso.path(), "a.json", &folder, json!({ "name": "sample" }));
    let output = apply(
        iso.path(),
        &[
            os(&folder),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    commit_all(target.path(), "fresh");
    let installed_entry = entry(target.path());

    write_template(template.path(), Some("1.4.0"), "Hello {{ name }}\n");
    std::fs::write(template.path().join("template/previous.txt"), PREVIOUS).unwrap();
    let stage = || {
        toha(
            iso.path(),
            &[
                os("stage"),
                os(&folder),
                target.path().as_os_str(),
                os("--baseline"),
                os("--async"),
                os("--allow-downgrade"),
            ],
        )
    };
    // A baseline never submits the installed answers, so the stage asks.
    let output = stage();
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let (stage_path, saved) = staged(iso.path()).expect("a stage");
    assert_eq!(saved["base"], "@baseline");
    assert_eq!(saved["baseline_entry"], json!({ "entry": installed_entry }));
    assert_eq!(
        saved["downgrade"],
        json!({ "installed": "2.0.0", "incoming": "1.4.0" })
    );

    // An edit that keeps both versions keeps the consent.
    std::fs::write(template.path().join("template/extra.txt"), "extra\n").unwrap();
    let output = toha(
        iso.path(),
        &[
            os("continue"),
            target.path().as_os_str(),
            answers.as_os_str(),
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    // A changed incoming version needs a new stage.
    write_template(template.path(), Some("1.3.0"), "Hello {{ name }}\n");
    let before = snapshot(target.path());
    let output = toha(iso.path(), &[os("apply"), target.path().as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1.3.0")
            && stderr.contains("did not confirm")
            && stderr.contains("toha stage --baseline --allow-downgrade"),
        "{stderr}"
    );
    assert_eq!(snapshot(target.path()), before);
    assert!(stage_path.exists(), "a refused resume keeps the stage");

    // Back at the acknowledged versions the stage applies, and the template
    // sees the replaced entry's version.
    write_template(template.path(), Some("1.4.0"), "Hello {{ name }}\n");
    let output = toha(iso.path(), &[os("apply"), target.path().as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        std::fs::read_to_string(target.path().join("previous.txt")).unwrap(),
        "2.0.0 sample\n"
    );
    let replaced = entry(target.path());
    assert_eq!(replaced["template_version"], "1.4.0");
    assert!(
        replaced.get("render_inputs").is_none(),
        "a folder keeps no render inputs"
    );
}

#[test]
fn a_stale_or_unpinned_baseline_stage_requires_restaging() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("2.0.0"), PREVIOUS);
    target_repo(target.path());
    let folder = support::formal_name(template.path());
    let answers = envelope(iso.path(), "a.json", &folder, json!({ "name": "sample" }));
    assert!(
        apply(
            iso.path(),
            &[
                os(&folder),
                target.path().as_os_str(),
                os("--answers"),
                answers.as_os_str()
            ],
        )
        .status
        .success()
    );
    commit_all(target.path(), "fresh");
    write_template(template.path(), Some("1.0.0"), PREVIOUS);
    let stage = || {
        toha(
            iso.path(),
            &[
                os("stage"),
                os(&folder),
                target.path().as_os_str(),
                os("--baseline"),
                os("--async"),
                os("--allow-downgrade"),
            ],
        )
    };
    let resume = || {
        toha(
            iso.path(),
            &[
                os("continue"),
                target.path().as_os_str(),
                answers.as_os_str(),
            ],
        )
    };
    let abort = || toha(iso.path(), &[os("abort"), target.path().as_os_str()]);

    // A stage written before the consent existed refuses the downgrade.
    assert_eq!(stage().status.code(), Some(4));
    let (path, mut saved) = staged(iso.path()).unwrap();
    saved.as_object_mut().unwrap().remove("downgrade");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let output = resume();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("did not confirm"));

    // A stage written before the pin existed refuses when an entry exists.
    saved.as_object_mut().unwrap().remove("baseline_entry");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let output = resume();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("run stage TEMPLATE PATH --baseline"),
        "{output:?}"
    );
    assert!(abort().status.success());

    // A changed entry after staging refuses too.
    assert_eq!(stage().status.code(), Some(4));
    let mut record_value = record(target.path());
    record_value["applications"][0]["answers"]["name"] = json!("changed");
    std::fs::write(
        target.path().join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&record_value).unwrap()),
    )
    .unwrap();
    commit_all(target.path(), "changed entry");
    let output = resume();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("changed since the baseline was staged"),
        "{output:?}"
    );
}

#[test]
fn a_baseline_projects_the_entry_it_replaces_without_replaying_answers() {
    let iso = tempfile::tempdir().unwrap();
    for git_template in [false, true] {
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write_template(template.path(), Some("1.0.0"), "Hello {{ name }}\n");
        target_repo(target.path());
        let source = if git_template {
            support::versioned_template(template.path())
        } else {
            support::formal_name(template.path())
        };
        let answers = envelope(iso.path(), "a.json", &source, json!({ "name": "sample" }));
        let output = apply(
            iso.path(),
            &[
                os(&source),
                target.path().as_os_str(),
                os("--answers"),
                answers.as_os_str(),
            ],
        );
        assert!(output.status.success(), "{output:?}");
        commit_all(target.path(), "fresh");

        // The baseline asks for every answer: none is replayed.
        write_template(template.path(), Some("2.0.0"), "Hello {{ name }}\n");
        std::fs::write(template.path().join("template/previous.txt"), PRESENCE).unwrap();
        support::refresh_template(&source);
        let empty = envelope(iso.path(), "empty.json", &source, json!({}));
        let output = replace(
            iso.path(),
            &source,
            target.path(),
            "--baseline",
            &empty,
            &[],
        );
        assert_eq!(output.status.code(), Some(4), "{git_template}: {output:?}");
        assert_eq!(
            support::first_document(&output.stdout)["status"],
            "questions",
            "{git_template}"
        );

        let other = envelope(
            iso.path(),
            "other.json",
            &source,
            json!({ "name": "sample" }),
        );
        let output = replace(
            iso.path(),
            &source,
            target.path(),
            "--baseline",
            &other,
            &[],
        );
        let document = result_document(&output);
        assert_eq!(document["status"], "applied", "{git_template}: {document}");
        let replaced = entry(target.path());
        assert_eq!(replaced["template_version"], "2.0.0", "{git_template}");
        let inputs = replaced.get("render_inputs").cloned();
        if git_template {
            assert_eq!(
                inputs,
                Some(
                    json!({ "projection": 2, "previous": { "exists": true, "version": "1.0.0" } })
                ),
                "a Git baseline records what it read"
            );
        } else {
            assert_eq!(inputs, None, "a folder baseline records no render inputs");
        }
        assert_eq!(
            std::fs::read_to_string(target.path().join("previous.txt")).unwrap(),
            "True 1.0.0 sample\n",
            "{git_template}: the template reads the replaced entry's version"
        );
        commit_all(target.path(), "baseline");

        // After the replacement the next baseline sees 2.0.0.
        let output = replace(
            iso.path(),
            &source,
            target.path(),
            "--baseline",
            &other,
            &[],
        );
        assert!(output.status.success(), "{output:?}");
        let document = result_document(&output);
        assert_eq!(
            document["merge"]["conflicted"],
            json!(["previous.txt"]),
            "{git_template}: the new render meets the committed file as add/add: {document}"
        );
        let theirs = StdCommand::new("git")
            .args(["show", ":3:previous.txt"])
            .current_dir(target.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&theirs.stdout),
            "True 2.0.0 sample\n",
            "{git_template}: the next baseline sees the replacement's version"
        );

        // A first baseline in another repository has no previous application.
        let fresh_repo = tempfile::tempdir().unwrap();
        target_repo(fresh_repo.path());
        let first = fresh_repo.path().to_path_buf();
        let output = replace(iso.path(), &source, &first, "--baseline", &other, &[]);
        assert!(output.status.success(), "{git_template}: {output:?}");
        assert_eq!(
            std::fs::read_to_string(first.join("previous.txt")).unwrap(),
            "False  sample\n",
            "{git_template}: a first adoption sees no previous application"
        );
    }
}

#[test]
fn separate_targets_keep_separate_previous_versions() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("1.0.0"), MIGRATION);
    target_repo(repo.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({ "name": "sample" }));
    let first = repo.path().join("first");
    let second = repo.path().join("second");
    for target in [&first, &second] {
        let output = apply(
            iso.path(),
            &[
                os(&formal),
                target.as_os_str(),
                os("--answers"),
                answers.as_os_str(),
            ],
        );
        assert!(output.status.success(), "{output:?}");
    }
    commit_all(repo.path(), "two targets");
    let second_entry = |saved: &Value| {
        saved["applications"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["target"] == "second")
            .cloned()
            .unwrap()
    };
    let untouched = second_entry(&record(repo.path()));

    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    let output = replace(iso.path(), &formal, &first, "--update", &answers, &[]);
    assert_eq!(status(&output), "applied");
    assert_eq!(notes(&first), "upgraded from 1.0.0\nHello sample\n");
    assert_eq!(notes(&second), "Hello sample\n");
    let saved = record(repo.path());
    assert_eq!(saved["$schema"], toha::applied::SCHEMA_ID_2);
    assert_eq!(
        second_entry(&saved),
        untouched,
        "the other target keeps its entry"
    );
    commit_all(repo.path(), "first updated");

    let output = replace(iso.path(), &formal, &second, "--update", &answers, &[]);
    assert_eq!(status(&output), "applied");
    assert_eq!(notes(&second), "upgraded from 1.0.0\nHello sample\n");
}

#[cfg(unix)]
#[test]
fn a_person_downgrade_asks_and_declining_changes_nothing() {
    use expectrl::{Expect, Session, process::unix::WaitStatus};
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, _answers) =
        installed(iso.path(), Some("2.0.0"), "v2 Hello {{ name }}\n");
    revise(
        template.path(),
        &formal,
        Some("1.4.0"),
        "v1 Hello {{ name }}\n",
    );
    let before = snapshot(target.path());
    let person = || {
        let mut command = support::isolated_command(iso.path());
        command
            .arg("apply")
            .arg(&formal)
            .arg(target.path())
            .arg("--update");
        Session::spawn(command).unwrap()
    };

    let mut session = person();
    session.expect("template version 2.0.0").unwrap();
    session.expect("declares 1.4.0").unwrap();
    session.expect("Apply the template downgrade?").unwrap();
    session.send_line("").unwrap();
    session.expect("Template downgrade declined.").unwrap();
    assert_eq!(
        session.get_process().wait().unwrap(),
        WaitStatus::Exited(session.get_process().pid(), 1)
    );
    assert_eq!(snapshot(target.path()), before, "declining changes nothing");

    let mut session = person();
    session.expect("Apply the template downgrade?").unwrap();
    session.send_line("y").unwrap();
    session.expect(expectrl::Eof).unwrap();
    assert_eq!(notes(target.path()), "v1 Hello sample\n");
    assert_eq!(entry(target.path())["template_version"], "1.4.0");
}

#[test]
fn a_staged_like_seed_copies_answers_but_not_the_previous_version() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("1.0.0"), MIGRATION);
    target_repo(repo.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({ "name": "seeded" }));
    let first = repo.path().join("first");
    let output = apply(
        iso.path(),
        &[
            os(&formal),
            first.as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    commit_all(repo.path(), "first");
    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    assert_eq!(
        status(&replace(
            iso.path(),
            &formal,
            &first,
            "--update",
            &answers,
            &[]
        )),
        "applied"
    );
    commit_all(repo.path(), "first at 2.0.0");

    let second = repo.path().join("second");
    let output = toha(
        iso.path(),
        &[
            os("stage"),
            os(&formal),
            second.as_os_str(),
            os("--like"),
            os("first"),
            os("--async"),
        ],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let (_, saved) = staged(iso.path()).expect("a stage");
    assert_eq!(saved["seed_entry"]["template_version"], "2.0.0");
    assert_eq!(
        saved["seed_entry"]["render_inputs"],
        json!({ "projection": 2, "previous": { "version": "1.0.0" } })
    );
    let empty = envelope(iso.path(), "empty.json", &formal, json!({}));
    let output = toha(
        iso.path(),
        &[os("continue"), second.as_os_str(), empty.as_os_str()],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = toha(iso.path(), &[os("apply"), second.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        notes(&second),
        "Hello seeded\n",
        "a new target has no previous version"
    );
    let saved = record(repo.path());
    let entry = saved["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["target"] == "second")
        .unwrap();
    assert_eq!(
        entry["render_inputs"],
        json!({ "projection": 2, "previous": { "version": null } })
    );
}

#[test]
fn a_rust_caller_inspects_the_version_change_before_finishing() {
    use toha::{
        VersionComparison,
        context::{FixedEnvironment, FixedEnvironmentSource, HostFacts},
        updates::{Environment, Preparation, PrepareMode, UpdateBase},
    };
    struct NoEnvironment;
    impl FixedEnvironmentSource for NoEnvironment {
        fn capture(&mut self) -> FixedEnvironment {
            FixedEnvironment::new(None, None, None, None, None)
        }
    }
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, _answers) =
        installed(iso.path(), Some("2.0.0"), "Hello {{ name }}\n");
    revise(template.path(), &formal, Some("1.4.0"), "Hi {{ name }}\n");
    let base = iso.path();
    let paths = toha::resolve::Paths {
        system_config: base.join("system/config.yml"),
        user_config: base.join("config/toha/config.yml"),
        local_config_override: None,
        system_data: base.join("system"),
        user_data: base.join("data/toha"),
        cache: base.join("cache/toha"),
        state: base.join("toha/staged"),
        home: base.join("home"),
    };
    let (config, registry, _) = toha::resolve::load_context(&paths, base).unwrap();
    let target_id = toha::staging::canonical_target(target.path()).unwrap();
    for mode in [UpdateBase::Update, UpdateBase::Baseline] {
        let before = snapshot(target.path());
        let preparation =
            Preparation::new(&mode, &formal, &target_id, &paths, &config, &registry, base).unwrap();
        let change = preparation.version_change();
        assert_eq!(
            change.comparison(),
            VersionComparison::Downgrade,
            "{mode:?}"
        );
        assert_eq!(change.installed().unwrap().to_string(), "2.0.0");
        assert_eq!(change.incoming().unwrap().to_string(), "1.4.0");
        // The library asks nothing; a caller that declines drops the
        // preparation and the project is unchanged.
        drop(preparation);
        assert_eq!(snapshot(target.path()), before, "{mode:?}");
        // A caller that accepts finishes and sees the same comparison.
        let mut source = NoEnvironment;
        let mut environment = Environment {
            config: &config,
            registry: &registry,
            cwd: base,
            now: "2026-01-02T03:04:05+00:00[UTC]".parse().unwrap(),
            host: HostFacts::new("linux".into(), "x86_64".into(), None, None, vec![]),
            is_admin: false,
            source: &mut source,
        };
        let prepared =
            Preparation::new(&mode, &formal, &target_id, &paths, &config, &registry, base)
                .unwrap()
                .finish(false, PrepareMode::Apply, false, &mut environment)
                .unwrap();
        assert_eq!(prepared.version_change(), change, "{mode:?}");
    }
}

#[test]
fn a_projected_entry_missing_its_previous_version_has_no_reproducible_base() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), MIGRATION);
    let mut saved = record(target.path());
    assert_eq!(
        saved["applications"][0]["render_inputs"],
        json!({ "projection": 2, "previous": { "version": null } })
    );
    saved["applications"][0]["render_inputs"] = json!({ "projection": 2 });
    std::fs::write(
        target.path().join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&saved).unwrap()),
    )
    .unwrap();
    commit_all(target.path(), "drop the saved input");
    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    let before = snapshot(target.path());
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("a referenced previous version is missing from the record")
            && stderr.contains("--baseline"),
        "{stderr}"
    );
    assert_eq!(snapshot(target.path()), before);
}

/// Clones `origin` through Git transport, which copies only reachable
/// objects, and checks that the clone is clean and lacks the recorded blob of
/// `notes.txt`, so an update there must rebuild its merge base rather than
/// read that blob. Line-ending conversion is off before checkout, so a host
/// default such as Windows' `core.autocrlf=true` cannot dirty the clone.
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

#[test]
fn a_fresh_clone_reproduces_the_previous_render_from_saved_inputs() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), MIGRATION);
    revise(template.path(), &formal, Some("2.0.0"), MIGRATION);
    assert_eq!(
        status(&replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[]
        )),
        "applied"
    );
    // The operator edits the rendered file before committing, so the recorded
    // blob never enters history.
    std::fs::write(
        target.path().join("notes.txt"),
        "upgraded from 1.0.0\nHello sample\noperator line\n",
    )
    .unwrap();
    commit_all(target.path(), "2.0.0 with an operator line");
    let (_clone, project) = clone_without_recorded_blob(target.path());
    let output = replace(iso.path(), &formal, &project, "--update", &answers, &[]);
    let document = result_document(&output);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
    assert_eq!(
        notes(&project),
        "Hello sample\noperator line\n",
        "the base rendered with the saved 1.0.0 input, so only the note goes"
    );
}

#[test]
fn a_version_only_change_rewrites_the_entry() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) =
        installed(iso.path(), Some("1.0.0"), "Hello {{ name }}\n");
    revise(
        template.path(),
        &formal,
        Some("1.0.1"),
        "Hello {{ name }}\n",
    );
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(
        status(&output),
        "applied",
        "a new declared version is not already-current"
    );
    assert_eq!(entry(target.path())["template_version"], "1.0.1");
    assert_eq!(notes(target.path()), "Hello sample\n");
}

/// The notes template with the issue's migration instruction: an after-apply
/// message shown only to projects coming from below 2.0.0.
fn write_scenario(dir: &Path, version: &str, hooks: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: notes\nversion: {version}\ninterview:\n  - id: name\n    type: text\n    prompt: Name\n    required: true\nmessages:\n  after-apply: \"{{% if toha_previous.version | version_before('2.0.0') %}}Migrate from {{{{ toha_previous.version }}}}: run task migrate.{{% endif %}}\"\n{hooks}"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("template/notes.txt"),
        format!("Hello {{{{ name }}}}\nrelease {version}\n"),
    )
    .unwrap();
}

/// A target with the notes template applied at 1.0.0, one generated file
/// edited locally, and both committed.
fn edited_at_1(iso: &Path, formal: &str, target: &Path, answers: &Path) {
    let output = apply(
        iso,
        &[
            os(formal),
            target.as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let text = notes(target);
    std::fs::write(target.join("notes.txt"), format!("local edit\n{text}")).unwrap();
}

/// The issue scenario: apply 1.0.0, edit and commit, update to 2.0.0 with a
/// migration instruction for projects from 1.x. Each route shows the
/// instruction where it reports messages, keeps the local edit and records
/// 2.0.0. A failed update leaves the record intact, and neither a fresh 2.0.0
/// apply nor a repeat shows the instruction again.
#[cfg(unix)]
#[test]
fn the_issue_scenario_across_routes_failures_and_repeats() {
    use expectrl::{Expect, Session};
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write_scenario(template.path(), "1.0.0", "");
    target_repo(repo.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({ "name": "sample" }));
    let [scripted, person, staged_target] =
        ["scripted", "person", "staged"].map(|name| repo.path().join(name));
    for target in [&scripted, &person, &staged_target] {
        edited_at_1(iso.path(), &formal, target, &answers);
    }
    commit_all(repo.path(), "1.0.0 with local edits");
    let installed_record = std::fs::read(repo.path().join(".toha.json")).unwrap();

    // A failed update leaves the files and the record intact.
    write_scenario(
        template.path(),
        "2.0.0",
        "hooks:\n  - run: [git, definitely-not-a-git-command]\n",
    );
    support::refresh_template(&formal);
    let before = snapshot(repo.path());
    let output = replace(
        iso.path(),
        &formal,
        &scripted,
        "--update",
        &answers,
        &["--trust"],
    );
    assert!(!output.status.success(), "the hook fails: {output:?}");
    assert_eq!(
        snapshot(repo.path()),
        before,
        "a failed update writes nothing"
    );
    assert_eq!(
        std::fs::read(repo.path().join(".toha.json")).unwrap(),
        installed_record
    );

    write_scenario(template.path(), "2.0.0", "");
    support::refresh_template(&formal);
    let updated = "local edit\nHello sample\nrelease 2.0.0\n";

    // Scripted.
    let output = replace(iso.path(), &formal, &scripted, "--update", &answers, &[]);
    assert_eq!(status(&output), "applied");
    assert_eq!(
        support::document_messages(&result_document(&output)),
        vec!["Migrate from 1.0.0: run task migrate.".to_owned()]
    );
    assert_eq!(notes(&scripted), updated, "the local edit survives");
    // The record is shared by every target, so commit before the next update.
    commit_all(repo.path(), "scripted update");

    // Person: the instruction is printed after the merge.
    let mut command = support::isolated_command(iso.path());
    command
        .arg("apply")
        .arg(&formal)
        .arg(&person)
        .arg("--update");
    let mut session = Session::spawn(command).unwrap();
    session.expect("notes.txt").unwrap();
    session
        .expect("Migrate from 1.0.0: run task migrate.")
        .unwrap();
    session.expect(expectrl::Eof).unwrap();
    assert_eq!(notes(&person), updated);
    commit_all(repo.path(), "person update");

    // Staged: the agent stages, then applies; apply prints the instruction.
    let output = toha(
        iso.path(),
        &[
            os("stage"),
            os(&formal),
            staged_target.as_os_str(),
            os("--update"),
            os("--async"),
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = toha(iso.path(), &[os("apply"), staged_target.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Migrate from 1.0.0: run task migrate."),
        "{stdout}"
    );
    assert_eq!(notes(&staged_target), updated);

    let saved = record(repo.path());
    for entry in saved["applications"].as_array().unwrap() {
        assert_eq!(entry["template_version"], "2.0.0", "{entry}");
    }
    commit_all(repo.path(), "2.0.0");

    // A repeat is already current and silent.
    let mut command = support::isolated_command(iso.path());
    command
        .arg("apply")
        .arg(&formal)
        .arg(&person)
        .arg("--update")
        .stdin(std::process::Stdio::null());
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Already current."), "{stdout}");
    assert!(!stdout.contains("Migrate"), "{stdout}");

    // A fresh 2.0.0 apply never sees a previous version.
    let fresh = repo.path().join("fresh");
    let output = toha(
        iso.path(),
        &[os("stage"), os(&formal), fresh.as_os_str(), os("--async")],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let output = toha(
        iso.path(),
        &[os("continue"), fresh.as_os_str(), answers.as_os_str()],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = toha(iso.path(), &[os("apply"), fresh.as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Migrate"));
    assert_eq!(notes(&fresh), "Hello sample\nrelease 2.0.0\n");
}

/// A record written before templates declared versions updates normally: its
/// entry has no version, so the instruction for 1.x projects stays silent.
#[test]
fn a_legacy_unversioned_entry_updates_with_no_previous_version() {
    let iso = tempfile::tempdir().unwrap();
    let (template, target, formal, answers) = installed(iso.path(), None, "Hello {{ name }}\n");
    assert_eq!(record(target.path())["$schema"], toha::applied::SCHEMA_ID);
    write_scenario(template.path(), "2.0.0", "");
    std::fs::write(template.path().join("template/previous.txt"), PREVIOUS).unwrap();
    support::refresh_template(&formal);
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(status(&output), "applied");
    assert_eq!(
        std::fs::read_to_string(target.path().join("previous.txt")).unwrap(),
        " sample\n",
        "an unversioned entry projects toha_previous.version as none"
    );
    let saved = record(target.path());
    assert_eq!(saved["$schema"], toha::applied::SCHEMA_ID_2);
    assert_eq!(saved["applications"][0]["template_version"], "2.0.0");
    assert_eq!(
        saved["applications"][0]["render_inputs"],
        json!({ "projection": 2, "previous": { "version": null } })
    );
}

/// The first versioned release's migration condition: every existing
/// installation below 2.0.0, including one recorded before templates declared
/// versions, and never a fresh one.
const FIRST_RELEASE: &str = "toha_previous.exists and (toha_previous.version is none or (toha_previous.version | version_before('2.0.0')))";

/// A legacy notes template with no version: `interview` is its whole
/// interview, so an entry can record no answers at all.
fn write_legacy(dir: &Path, interview: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    std::fs::write(
        dir.join("template.yml"),
        format!("name: notes\n{interview}"),
    )
    .unwrap();
    std::fs::write(dir.join("template/notes.txt"), "release legacy\n").unwrap();
}

/// The first versioned release of the notes template, with a migration line
/// and an after-apply instruction for every existing installation.
fn write_first_release(dir: &Path, interview: &str) {
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: notes\nversion: 2.0.0\n{interview}messages:\n  after-apply: \"{{% if {FIRST_RELEASE} %}}Migrate the 1.x layout.{{% endif %}}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("template/notes.txt"),
        format!("{{% if {FIRST_RELEASE} %}}migrate the 1.x layout\n{{% endif %}}release {{{{ toha_template_version }}}}\n"),
    )
    .unwrap();
}

#[test]
fn a_first_versioned_release_reaches_empty_and_parts_only_legacy_entries() {
    let parts_only = "interview:\n  - {id: features, type: multiselect, parts: true, prompt: Features, options: [core, extra], default: [core]}\n";
    for (label, interview) in [("empty", ""), ("parts-only", parts_only)] {
        let iso = tempfile::tempdir().unwrap();
        let template = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        write_legacy(template.path(), interview);
        target_repo(repo.path());
        let formal = support::versioned_template(template.path());
        let answers = envelope(iso.path(), "a.json", &formal, json!({}));
        let [direct, staged_target, other] =
            ["direct", "staged", "other"].map(|name| repo.path().join(name));
        for target in [&direct, &staged_target] {
            let output = apply(
                iso.path(),
                &[
                    os(&formal),
                    target.as_os_str(),
                    os("--answers"),
                    answers.as_os_str(),
                ],
            );
            assert!(output.status.success(), "{label}: {output:?}");
        }
        commit_all(repo.path(), "legacy entries");
        let legacy = record(repo.path());
        assert_eq!(legacy["$schema"], toha::applied::SCHEMA_ID, "{label}");
        let recorded = &legacy["applications"][0];
        assert_eq!(
            recorded["answers"],
            json!({}),
            "{label}: no recorded answers"
        );
        let staged_entry = legacy["applications"][1].clone();

        write_first_release(template.path(), interview);
        support::refresh_template(&formal);
        let migrated = "migrate the 1.x layout\nrelease 2.0.0\n";

        // Direct: the legacy entry exists, so the migration reaches it and
        // the scripted result carries the instruction.
        let output = replace(iso.path(), &formal, &direct, "--update", &answers, &[]);
        assert_eq!(status(&output), "applied", "{label}");
        assert_eq!(
            support::document_messages(&result_document(&output)),
            vec!["Migrate the 1.x layout.".to_owned()],
            "{label}"
        );
        assert_eq!(notes(&direct), migrated, "{label}");
        let saved = record(repo.path());
        let entry = saved["applications"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["target"] == "direct")
            .unwrap()
            .clone();
        assert_eq!(
            entry["render_inputs"],
            json!({ "projection": 2, "previous": { "exists": true, "version": null } }),
            "{label}: only presence and version are saved, never answers"
        );
        let untouched = saved["applications"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["target"] == "staged")
            .unwrap()
            .clone();
        assert_eq!(
            untouched, staged_entry,
            "{label}: the other target keeps its entry"
        );
        commit_all(repo.path(), "direct");

        // Staged: apply prints the instruction.
        let output = toha(
            iso.path(),
            &[
                os("stage"),
                os(&formal),
                staged_target.as_os_str(),
                os("--update"),
                os("--async"),
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{label}: {output:?}");
        let output = toha(iso.path(), &[os("apply"), staged_target.as_os_str()]);
        assert_eq!(output.status.code(), Some(0), "{label}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("Migrate the 1.x layout."),
            "{label}: {output:?}"
        );
        assert_eq!(notes(&staged_target), migrated, "{label}");
        commit_all(repo.path(), "staged");

        // A fresh 2.0.0 target has no previous application.
        let output = apply(
            iso.path(),
            &[
                os(&formal),
                other.as_os_str(),
                os("--answers"),
                answers.as_os_str(),
            ],
        );
        assert!(output.status.success(), "{label}: {output:?}");
        assert!(
            support::document_messages(&result_document(&output)).is_empty(),
            "{label}: a fresh apply gets no migration instruction"
        );
        assert_eq!(notes(&other), "release 2.0.0\n", "{label}");
        commit_all(repo.path(), "fresh");

        // A repeat at 2.0.0 drops the migration line: silent, already applied.
        let mut command = support::isolated_command(iso.path());
        command
            .arg("apply")
            .arg(&formal)
            .arg(&staged_target)
            .arg("--update")
            .stdin(std::process::Stdio::null());
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{label}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("Migrate"), "{label}: {stdout}");
        assert_eq!(notes(&staged_target), "release 2.0.0\n", "{label}");
        commit_all(repo.path(), "staged repeat");

        // Scripted repeats: the first drops the line without the instruction,
        // the next is unchanged, already current and silent.
        let output = replace(iso.path(), &formal, &direct, "--update", &answers, &[]);
        let document = result_document(&output);
        assert_eq!(document["status"], "applied", "{label}: {document}");
        assert!(
            support::document_messages(&document).is_empty(),
            "{label}: {document}"
        );
        assert_eq!(notes(&direct), "release 2.0.0\n", "{label}");
        commit_all(repo.path(), "direct repeat");
        let before = std::fs::read(repo.path().join(".toha.json")).unwrap();
        let output = replace(iso.path(), &formal, &direct, "--update", &answers, &[]);
        let document = result_document(&output);
        assert_eq!(document["status"], "already-current", "{label}: {document}");
        assert!(
            support::document_messages(&document).is_empty(),
            "{label}: {document}"
        );
        assert_eq!(
            std::fs::read(repo.path().join(".toha.json")).unwrap(),
            before
        );
    }
}

#[test]
fn a_clone_rebuilds_a_presence_dependent_merge_base_from_saved_inputs() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_legacy(template.path(), "");
    target_repo(target.path());
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({}));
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
    commit_all(target.path(), "legacy");
    write_first_release(template.path(), "");
    support::refresh_template(&formal);
    assert_eq!(
        status(&replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[]
        )),
        "applied"
    );
    // Edit before committing so the recorded blob stays out of history.
    std::fs::write(
        target.path().join("notes.txt"),
        "migrate the 1.x layout\nrelease 2.0.0\noperator line\n",
    )
    .unwrap();
    commit_all(target.path(), "2.0.0 with an operator line");
    let (_clone, project) = clone_without_recorded_blob(target.path());
    let output = replace(iso.path(), &formal, &project, "--update", &answers, &[]);
    let document = result_document(&output);
    assert_eq!(document["status"], "applied", "{document}");
    assert_eq!(document["merge"]["conflicted"], json!([]), "{document}");
    assert_eq!(
        notes(&project),
        "release 2.0.0\noperator line\n",
        "the base rendered with the saved presence, so only the migration line goes"
    );
}

#[test]
fn an_exists_only_read_saves_presence_alone_and_requires_it_on_replay() {
    let iso = tempfile::tempdir().unwrap();
    let body = "{% if toha_previous.exists %}existing {% endif %}{{ name }}\n";
    let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), body);
    assert_eq!(
        entry(target.path())["render_inputs"],
        json!({ "projection": 2, "previous": { "exists": false } }),
        "a fresh apply saves only the presence it read"
    );
    assert_eq!(notes(target.path()), "sample\n");
    revise(template.path(), &formal, Some("1.1.0"), body);
    assert_eq!(
        status(&replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[]
        )),
        "applied"
    );
    assert_eq!(notes(target.path()), "existing sample\n");
    assert_eq!(
        entry(target.path())["render_inputs"],
        json!({ "projection": 2, "previous": { "exists": true } })
    );
    commit_all(target.path(), "1.1.0");

    // A projected entry without its saved presence has no reproducible base.
    let mut saved = record(target.path());
    saved["applications"][0]["render_inputs"] = json!({ "projection": 2 });
    std::fs::write(
        target.path().join(".toha.json"),
        format!("{}\n", serde_json::to_string_pretty(&saved).unwrap()),
    )
    .unwrap();
    commit_all(target.path(), "drop the saved presence");
    revise(template.path(), &formal, Some("1.2.0"), body);
    let output = replace(
        iso.path(),
        &formal,
        target.path(),
        "--update",
        &answers,
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("a referenced previous presence is missing from the record"),
        "{output:?}"
    );
}

/// Bodies that read a version built-in only on the right-hand side of an
/// assignment to the same name, then use the local value: the migrated file
/// after the 1.0.0 to 2.0.0 update, and the repeat's status and file once an
/// operator line is added. The version read drops its line on the repeat; the
/// presence read keeps it, so that repeat is already current.
const SHADOWED: [(&str, &str, &str, &str); 2] = [
    (
        "{% set toha_previous = toha_previous.version %}{% if toha_previous | version_before('2.0.0') %}upgraded from {{ toha_previous }}\n{% endif %}Hello {{ name }}\n",
        "upgraded from 1.0.0\nHello sample\n",
        "applied",
        "Hello sample\noperator line\n",
    ),
    (
        "{% set toha_previous = toha_previous.exists %}{% if toha_previous %}upgraded\n{% endif %}Hello {{ name }}\n",
        "upgraded\nHello sample\n",
        "already-current",
        "upgraded\nHello sample\noperator line\n",
    ),
];

#[test]
fn an_assignment_from_a_built_in_is_saved_for_the_next_merge() {
    for (body, migrated, repeat, repeated) in SHADOWED {
        let iso = tempfile::tempdir().unwrap();
        let (template, target, formal, answers) = installed(iso.path(), Some("1.0.0"), body);
        revise(template.path(), &formal, Some("2.0.0"), body);
        let output = replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[],
        );
        assert_eq!(status(&output), "applied", "{body}");
        assert_eq!(notes(target.path()), migrated, "{body}");
        let previous = &entry(target.path())["render_inputs"]["previous"];
        assert!(
            previous.is_object() && previous.get("answers").is_none(),
            "{body}: the read member is saved and no answers are: {previous}"
        );
        // Keep the recorded blob out of history, then repeat from a clone that
        // must rebuild the merge base from the saved input.
        std::fs::write(
            target.path().join("notes.txt"),
            format!("{migrated}operator line\n"),
        )
        .unwrap();
        commit_all(target.path(), "2.0.0 with an operator line");
        let (_clone, project) = clone_without_recorded_blob(target.path());
        let output = replace(iso.path(), &formal, &project, "--update", &answers, &[]);
        // The repeat must rebuild its merge base from the saved input: the
        // recorded blob is unreachable here and a missing input fails.
        let document = result_document(&output);
        assert_eq!(document["status"], repeat, "{body}: {document}");
        if repeat == "applied" {
            assert_eq!(
                document["merge"]["conflicted"],
                json!([]),
                "{body}: {document}"
            );
        }
        assert_eq!(notes(&project), repeated, "{body}");
    }
}

/// A region template: `content` fills the managed `features` region of the
/// target's `config.toml`.
fn write_region_template(dir: &Path, version: &str, content: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    std::fs::write(dir.join("template/.keep"), "").unwrap();
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: cfg\nversion: {version}\nignore: [.keep]\ninject:\n  - into: config.toml\n    region: features\n    content: |\n      {content}\n    anchor: {{ after: \"[application]\", occurrence: only }}\n    marker: '#'\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_force_retry_keeps_explicit_downgrade_consent_and_force_never_implies_it() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_region_template(template.path(), "2.0.0", "alpha = 1");
    target_repo(target.path());
    std::fs::write(
        target.path().join("config.toml"),
        "[application]\n\n[other]\nkeep = 1\n",
    )
    .unwrap();
    commit_all(target.path(), "config");
    let formal = support::versioned_template(template.path());
    let answers = envelope(iso.path(), "a.json", &formal, json!({}));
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
    commit_all(target.path(), "apply");
    // The operator edits inside the managed region.
    let config = target.path().join("config.toml");
    let edited = std::fs::read_to_string(&config)
        .unwrap()
        .replace("alpha = 1", "alpha = 7");
    std::fs::write(&config, edited).unwrap();
    commit_all(target.path(), "operator edit");
    write_region_template(template.path(), "1.4.0", "alpha = 2");
    support::refresh_template(&formal);

    // The confirmed downgrade stops at the region drift and prints a force
    // retry that keeps the confirmation.
    let output = toha(
        iso.path(),
        &[
            os("apply"),
            os(&formal),
            target.path().as_os_str(),
            os("--update"),
            os("--allow-downgrade"),
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let retry = support::suggested(&stderr, "to overwrite them:");
    assert!(
        retry.iter().any(|arg| arg == "--force")
            && retry.iter().any(|arg| arg == "--allow-downgrade"),
        "{stderr}"
    );

    // Force alone is no consent.
    let forced: Vec<&std::ffi::OsStr> = retry
        .iter()
        .filter(|arg| *arg != "--allow-downgrade")
        .map(os)
        .collect();
    let before = snapshot(target.path());
    let output = toha(iso.path(), &forced);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--allow-downgrade"),
        "{output:?}"
    );
    assert_eq!(snapshot(target.path()), before);

    // The exact printed retry applies the downgrade over the edit.
    let printed: Vec<&std::ffi::OsStr> = retry.iter().map(os).collect();
    let output = toha(iso.path(), &printed);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let content = std::fs::read_to_string(&config).unwrap();
    assert!(
        content.contains("alpha = 2") && !content.contains("alpha = 7"),
        "{content}"
    );
    assert_eq!(entry(target.path())["template_version"], "1.4.0");
}

#[test]
fn a_folder_edit_that_ends_the_downgrade_resumes_without_consent() {
    let iso = tempfile::tempdir().unwrap();
    let template = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write_template(template.path(), Some("2.0.0"), "Hello {{ name }}\n");
    target_repo(target.path());
    let folder = support::formal_name(template.path());
    let answers = envelope(iso.path(), "a.json", &folder, json!({ "name": "sample" }));
    let output = apply(
        iso.path(),
        &[
            os(&folder),
            target.path().as_os_str(),
            os("--answers"),
            answers.as_os_str(),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    commit_all(target.path(), "fresh");
    write_template(template.path(), Some("1.4.0"), "Hi {{ name }}\n");
    let output = toha(
        iso.path(),
        &[
            os("stage"),
            os(&folder),
            target.path().as_os_str(),
            os("--baseline"),
            os("--async"),
            os("--allow-downgrade"),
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
    // The folder now declares a higher version: no longer a downgrade.
    write_template(template.path(), Some("2.1.0"), "Hi {{ name }}\n");
    let output = toha(iso.path(), &[os("apply"), target.path().as_os_str()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(entry(target.path())["template_version"], "2.1.0");
}

/// A body whose loop `else` rebinds `toha_previous` only when the loop is
/// empty, then reads `toha_previous.version`.
const LOOP_ELSE: &str = "{% for migration in migrations %}{% else %}{% set toha_previous = {'version': none} %}{% endfor %}{% if toha_previous.version | version_before('2.0.0') %}Migrate from {{ toha_previous.version }}\n{% endif %}Hello {{ name }}\n";

/// The notes template with `migrations` data and the loop-else body.
fn write_loop_else(dir: &Path, version: &str, migrations: &str) {
    std::fs::create_dir_all(dir.join("template")).unwrap();
    std::fs::write(
        dir.join("template.yml"),
        format!(
            "name: notes\nversion: {version}\ndata: {{ migrations: {migrations} }}\ninterview:\n  - id: name\n    type: text\n    prompt: Name\n    required: true\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("template/notes.txt"), LOOP_ELSE).unwrap();
}

#[test]
fn a_binding_in_a_skipped_loop_else_does_not_hide_a_later_read() {
    // (migrations, file after the 1.0.0 to 2.0.0 update, saved previous)
    let cases = [
        (
            "[layout]",
            "Migrate from 1.0.0\nHello sample\n",
            json!({ "version": "1.0.0" }),
        ),
        // An empty loop runs `else`, whose binding hides the built-in after
        // the loop; the analysis still saves the version it could read.
        ("[]", "Hello sample\n", json!({ "version": "1.0.0" })),
    ];
    for (migrations, migrated, previous) in cases {
        let iso = tempfile::tempdir().unwrap();
        let template = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write_loop_else(template.path(), "1.0.0", migrations);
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
        assert!(output.status.success(), "{migrations}: {output:?}");
        commit_all(target.path(), "1.0.0");
        write_loop_else(template.path(), "2.0.0", migrations);
        support::refresh_template(&formal);
        let output = replace(
            iso.path(),
            &formal,
            target.path(),
            "--update",
            &answers,
            &[],
        );
        assert_eq!(status(&output), "applied", "{migrations}");
        assert_eq!(notes(target.path()), migrated, "{migrations}");
        assert_eq!(
            entry(target.path())["render_inputs"]["previous"],
            previous,
            "{migrations}: the conditional binding cannot hide the read"
        );
        if migrated == "Hello sample\n" {
            // The empty loop rendered the 1.0.0 bytes again, so the recorded
            // blob is already in history; a repeat is simply current.
            commit_all(target.path(), "2.0.0");
            let output = replace(
                iso.path(),
                &formal,
                target.path(),
                "--update",
                &answers,
                &[],
            );
            assert_eq!(status(&output), "already-current", "{migrations}");
            continue;
        }
        std::fs::write(
            target.path().join("notes.txt"),
            format!("{migrated}operator line\n"),
        )
        .unwrap();
        commit_all(target.path(), "2.0.0 with an operator line");
        let (_clone, project) = clone_without_recorded_blob(target.path());
        let output = replace(iso.path(), &formal, &project, "--update", &answers, &[]);
        let document = result_document(&output);
        assert_eq!(
            document["merge"]["conflicted"],
            json!([]),
            "{migrations}: {document}"
        );
        assert_eq!(
            notes(&project),
            "Hello sample\noperator line\n",
            "{migrations}: the repeat drops only the migration line"
        );
    }
}
