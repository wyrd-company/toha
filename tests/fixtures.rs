// ---
// relationships:
//   implements: architecture
// ---
#[allow(dead_code)]
mod support;

use std::{fs, path::Path};
use toha::{
    AnswerError, Applied, ApplyOptions, Id, Interview, Plan, RawAnswer, RawAnswers, Seed, Template,
    hook::RecordingRunner,
};

fn run(fixture: &Path, target: &Path) -> Result<Vec<String>, (u8, String)> {
    let target = toha::staging::canonical_target(target).map_err(|error| (1, error.to_string()))?;
    let template =
        Template::load(&fixture.join("template")).map_err(|error| (1, error.to_string()))?;
    toha::requirement::check(&template).map_err(|error| (1, error.to_string()))?;
    let json: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(fixture.join("answers.json")).unwrap()).unwrap();
    let mut raw: RawAnswers = json
        .into_iter()
        .map(|(key, value)| (Id::parse(&key).unwrap(), RawAnswer(value)))
        .collect();
    let mut interview = Interview::start(
        &template,
        Seed {
            now: support::expectation(fixture).now.parse().unwrap(),
            defaults: indexmap::IndexMap::new(),
            context: toha::context::InvocationContext::for_target(target.clone()),
        },
    )
    .map_err(|error| (1, error.to_string()))?;
    let completed = loop {
        match interview {
            Interview::Complete(completed) => break completed,
            // A flow stop/abort ends without a plan; report its messages, exit 0.
            Interview::Ended(ended) => return Ok(ended.messages),
            Interview::Asking(pending) => {
                interview =
                    pending
                        .answer(std::mem::take(&mut raw))
                        .map_err(|error| match error {
                            AnswerError::Rejected { rejections, .. } => (
                                4,
                                rejections
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            ),
                            AnswerError::Eval(error) => (1, error.to_string()),
                        })?;
            }
        }
    };
    let expect = support::expectation(fixture);
    let plan =
        Plan::build(&template, &completed, &target).map_err(|error| (1, error.to_string()))?;
    assert_eq!(
        plan.before_apply,
        expect.before_apply,
        "{}",
        fixture.display()
    );
    // A result-free after-apply is rendered at plan build (`Ready`); a
    // result-reading one is retained (`AfterHooks`) and rendered during apply, so
    // its text is checked through the applied output, not here.
    let plan_after_apply = plan.after_apply.as_ref().and_then(|planned| match planned {
        toha::Planned::Ready(text) => Some(text.clone()),
        toha::Planned::AfterHooks(_) => None,
    });
    assert_eq!(
        plan_after_apply,
        expect.after_apply,
        "{}",
        fixture.display()
    );
    let runner = expect
        .fail_hook
        .map(RecordingRunner::fail_at)
        .unwrap_or_default();
    let result = if expect.options.dry_run {
        // A dry run of untrusted hooks reports a `planned` document with
        // `trusted: false` and exit 3, the same as the scripted route.
        if !plan.hooks.is_empty() && !expect.options.trust {
            Err((3, String::new()))
        } else {
            Ok(Applied::Written {
                record: toha::applied::RecordOutcome::Internal,
                files: vec![],
                hooks_run: 0,
                hooks: vec![],
                after_apply: None,
                git: None,
            })
        }
    } else {
        plan.apply(
            &target,
            ApplyOptions {
                force: expect.options.force,
                trusted: expect.options.trust,
            },
            &runner,
        )
        .map_err(|error| (1, error.to_string()))
    };
    let calls = runner.calls();
    let wanted: Vec<_> = expect
        .hooks
        .iter()
        .map(|h| (h.argv.clone(), h.cwd.clone()))
        .collect();
    assert_eq!(calls, wanted, "{}", fixture.display());
    match result? {
        Applied::Written { .. } => Ok(completed.messages),
        Applied::NeedsTrust(_) => Err((3, "hooks will not run without --trust".into())),
    }
}

fn planning_error(folder: &Path) -> String {
    let template = Template::load(folder).unwrap();
    let target = tempfile::tempdir().unwrap();
    let target = toha::staging::canonical_target(target.path()).unwrap();
    let Interview::Complete(completed) = Interview::start(
        &template,
        Seed {
            now: "2026-01-02T03:04:05+00:00[UTC]".parse().unwrap(),
            defaults: Default::default(),
            context: toha::context::InvocationContext::for_target(target.clone()),
        },
    )
    .unwrap() else {
        panic!("expected complete interview")
    };
    Plan::build(&template, &completed, &target)
        .unwrap_err()
        .to_string()
}

#[test]
fn file_rule_faults_retain_support_path_field_expression_and_engine_text() {
    let when = Path::new("tests/fixtures/err-files-when-eval/template");
    let error = planning_error(when);
    assert!(
        error.starts_with(&format!(
            "{}: template error in files[0].when `'bad' | dateformat`: ",
            when.join("part.txt").canonicalize().unwrap().display()
        )),
        "{error}"
    );
    assert!(
        error.contains("invalid operation: expected four digit year"),
        "{error}"
    );

    let each = Path::new("tests/fixtures/err-each-not-array/template");
    let error = planning_error(each);
    assert_eq!(
        error,
        format!(
            "{}: template error in files[0].each `42`: expected array",
            each.join("part.txt").canonicalize().unwrap().display()
        )
    );

    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("template")).unwrap();
    fs::write(folder.path().join("part.txt"), "content").unwrap();
    fs::write(
        folder.path().join("template.yml"),
        "name: sample\nfiles:\n  - each: '[\"bad\"] as item'\n    source: part.txt\n    path: '{{ item | dateformat }}.txt'\n",
    )
    .unwrap();
    let error = planning_error(folder.path());
    assert!(
        error.starts_with(&format!(
            "{}: template error in files[0].path `{{{{ item | dateformat }}}}.txt`: ",
            folder
                .path()
                .join("part.txt")
                .canonicalize()
                .unwrap()
                .display()
        )),
        "{error}"
    );
    assert!(
        error.contains("invalid operation: expected four digit year"),
        "{error}"
    );
}

#[test]
fn ordinary_path_fault_names_exact_segment_and_content_fault_stays_unchanged() {
    let folder = tempfile::tempdir().unwrap();
    let segment = "{{ label + [] }}";
    let source = folder
        .path()
        .join("template")
        .join(segment)
        .join("note.txt");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, "content").unwrap();
    fs::write(
        folder.path().join("template.yml"),
        "name: sample\ndata: { label: bad }\n",
    )
    .unwrap();
    let error = planning_error(folder.path());
    assert!(
        error.starts_with(&format!(
            "{}: template error in path `{segment}`: ",
            source.canonicalize().unwrap().display()
        )),
        "{error}"
    );
    assert!(
        error.contains(
            "invalid operation: tried to use + operator on unsupported types string and sequence"
        ),
        "{error}"
    );

    let content_folder = tempfile::tempdir().unwrap();
    fs::create_dir(content_folder.path().join("template")).unwrap();
    let content = content_folder.path().join("template/body.txt");
    fs::write(&content, "{{ 'bad' | dateformat }}").unwrap();
    fs::write(content_folder.path().join("template.yml"), "name: sample\n").unwrap();
    let error = planning_error(content_folder.path());
    assert!(
        error.starts_with(&format!(
            "{}: invalid operation",
            content.canonicalize().unwrap().display()
        )),
        "{error}"
    );
    assert!(!error.contains("template error in path"), "{error}");
}

#[test]
fn planning_fault_reports_the_same_message_through_direct_staged_and_crate_routes() {
    let template_path = Path::new("tests/fixtures/err-files-when-eval/template")
        .canonicalize()
        .unwrap();
    let target = tempfile::tempdir().unwrap();
    let bare = target.path().join("answers.json");
    fs::write(&bare, "{}").unwrap();

    // Direct scripted route: the fault is an `error` document on standard output.
    let direct_state = tempfile::tempdir().unwrap();
    let answers = support::envelope_file(
        direct_state.path(),
        &support::formal_name(&template_path),
        &bare,
    );
    let direct = support::isolated_command(direct_state.path())
        .arg("apply")
        .arg(support::folder_address(&template_path))
        .arg(target.path())
        .args(["--answers"])
        .arg(&answers)
        .output()
        .unwrap();
    assert_eq!(direct.status.code(), Some(1));
    let direct_message = support::diagnostic_text(&support::first_document(&direct.stdout));

    // Staged agent route: `stage --async` then `apply PATH` reports the fault on
    // standard error.
    let staged_state = tempfile::tempdir().unwrap();
    let staged = support::isolated_command(staged_state.path())
        .arg("stage")
        .arg(support::folder_address(&template_path))
        .arg(target.path())
        .arg("--async")
        .output()
        .unwrap();
    assert_eq!(staged.status.code(), Some(0));
    let applied = support::isolated_command(staged_state.path())
        .arg("apply")
        .arg(target.path())
        .output()
        .unwrap();
    assert_eq!(applied.status.code(), Some(1));
    let applied_message = String::from_utf8(applied.stderr).unwrap();

    let template = Template::load(&template_path).unwrap();
    let canonical = toha::staging::canonical_target(target.path()).unwrap();
    let Interview::Complete(completed) = Interview::start(
        &template,
        Seed {
            now: "2026-01-02T03:04:05+00:00[UTC]".parse().unwrap(),
            defaults: Default::default(),
            context: toha::context::InvocationContext::for_target(canonical.clone()),
        },
    )
    .unwrap() else {
        panic!("expected complete interview")
    };
    let crate_error = Plan::build(&template, &completed, &canonical)
        .unwrap_err()
        .to_string();
    // The scripted route carries the fault as the error document's message, the
    // agent apply route on standard error; both equal the crate message.
    assert_eq!(direct_message, crate_error);
    assert_eq!(applied_message, format!("{crate_error}\n"));
}

#[test]
fn every_fixture_through_library() {
    for fixture in support::fixtures() {
        let target = tempfile::tempdir().unwrap();
        let expect = support::expectation(&fixture);
        support::copy_tree(&fixture.join("existing"), target.path());
        let result = run(&fixture, target.path());
        let name = fixture.file_name().unwrap().to_string_lossy();
        match result {
            Ok(messages) => {
                assert_eq!(expect.exit, 0, "{name}");
                assert_eq!(messages, expect.messages, "{name}");
                support::assert_tree(target.path(), &fixture.join("expected"), &fixture);
            }
            Err((exit, text)) => {
                assert_eq!(exit, expect.exit, "{name}: {text}");
                for part in expect.error_contains {
                    assert!(text.contains(&part), "{name}: missing {part:?} in {text:?}");
                }
                if fixture.join("expected").exists() {
                    support::assert_tree(target.path(), &fixture.join("expected"), &fixture);
                } else {
                    assert!(
                        fs::read_dir(target.path()).unwrap().next().is_none(),
                        "{name}: wrote files on error"
                    );
                }
            }
        }
    }
}

#[test]
fn deeply_nested_alternates_report_the_template_pattern() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("template")).unwrap();
    let pattern = format!("{}a{}", "{".repeat(101), ",b}".repeat(101));
    for key in ["ignore", "static"] {
        fs::write(
            root.path().join("template.yml"),
            format!("name: test\ninterview: []\n{key}: ['{pattern}']\n"),
        )
        .unwrap();
        let error = Template::load(root.path()).unwrap_err().to_string();
        assert!(error.contains(&format!("{key}[0]")), "{error}");
        assert!(
            error.contains("alternate groups nested too deeply"),
            "{error}"
        );
    }
}

/// Git cannot keep an empty directory, so one under the fixture tree exists only
/// in the working tree that made it. Refuse it here so that a fixture never
/// passes locally and fails on a fresh checkout.
#[test]
fn fixture_tree_has_no_empty_directories() {
    fn collect(dir: &Path, empty: &mut Vec<std::path::PathBuf>) {
        let entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        if entries.is_empty() {
            empty.push(dir.to_owned());
        }
        for entry in entries {
            if entry.file_type().unwrap().is_dir() {
                collect(&entry.path(), empty);
            }
        }
    }
    let mut empty = Vec::new();
    collect(Path::new("tests/fixtures"), &mut empty);
    assert!(
        empty.is_empty(),
        "Git does not keep these empty fixture directories; add a tracked file: {empty:#?}"
    );
}

#[test]
fn rejected_batch_keeps_answers_unrecorded() {
    let template = Template::load(Path::new("tests/fixtures/text-basic/template")).unwrap();
    let Interview::Asking(pending) = Interview::start(
        &template,
        Seed {
            now: support::expectation(Path::new("tests/fixtures/text-basic"))
                .now
                .parse()
                .unwrap(),
            defaults: indexmap::IndexMap::new(),
            context: toha::context::InvocationContext::for_target(
                toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
            ),
        },
    )
    .unwrap() else {
        panic!("expected batch")
    };
    let mut bad = RawAnswers::new();
    bad.insert(
        Id::parse("name").unwrap(),
        RawAnswer(serde_json::json!("Item")),
    );
    bad.insert(
        Id::parse("other").unwrap(),
        RawAnswer(serde_json::json!("x")),
    );
    let AnswerError::Rejected {
        pending,
        rejections,
    } = pending.answer(bad).unwrap_err()
    else {
        panic!("expected rejection")
    };
    assert_eq!(rejections.len(), 1);
    assert_eq!(pending.batch().items.len(), 1);
    let result = pending.answer(RawAnswers::new());
    assert!(result.is_err(), "rejected answer must not be retained");
}

#[test]
fn conflict_refuses_every_write() {
    let fixture = Path::new("tests/fixtures/text-basic");
    let target = tempfile::tempdir().unwrap();
    fs::write(target.path().join("Item.txt"), "existing").unwrap();
    let result = run(fixture, target.path());
    assert_eq!(result.as_ref().err().map(|(exit, _)| *exit), Some(1));
    assert_eq!(
        fs::read_to_string(target.path().join("Item.txt")).unwrap(),
        "existing"
    );
    assert!(!target.path().join("nested").exists());
}

#[cfg(unix)]
#[test]
fn target_symlink_cannot_redirect_output() {
    use std::os::unix::fs::symlink;
    let fixture = Path::new("tests/fixtures/text-basic");
    let target = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), target.path().join("nested")).unwrap();
    let result = run(fixture, target.path());
    assert!(
        result
            .as_ref()
            .err()
            .is_some_and(|(_, message)| message.contains("symlink"))
    );
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
}

#[test]
fn basic_example_batch_by_batch_matches_single_submission() {
    let fixture = Path::new("tests/fixtures/basic-example");
    let template = Template::load(&fixture.join("template")).unwrap();
    let values: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(fixture.join("answers.json")).unwrap()).unwrap();
    let all: RawAnswers = values
        .into_iter()
        .map(|(k, v)| (Id::parse(&k).unwrap(), RawAnswer(v)))
        .collect();
    let seed = || Seed {
        now: support::expectation(fixture).now.parse().unwrap(),
        defaults: indexmap::IndexMap::new(),
        context: toha::context::InvocationContext::for_target(
            toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
        ),
    };
    let Interview::Asking(single) = Interview::start(&template, seed()).unwrap() else {
        panic!()
    };
    let mut state = single.answer(all.clone()).unwrap();
    let one = loop {
        match state {
            Interview::Complete(c) => break c.answers,
            Interview::Ended(_) => panic!("unexpected flow end"),
            Interview::Asking(p) => state = p.answer(RawAnswers::new()).unwrap(),
        }
    };
    let mut state = Interview::start(&template, seed()).unwrap();
    let batches = loop {
        match state {
            Interview::Complete(c) => break c.answers,
            Interview::Ended(_) => panic!("unexpected flow end"),
            Interview::Asking(p) => {
                let ids: Vec<_> = p
                    .batch()
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        toha::Item::Prompt(prompt) => Some(prompt.id.clone()),
                        _ => None,
                    })
                    .collect();
                let part: RawAnswers = all
                    .iter()
                    .filter(|(id, _)| ids.contains(id))
                    .map(|(id, v)| (id.clone(), v.clone()))
                    .collect();
                state = p.answer(part).unwrap();
            }
        }
    };
    assert_eq!(one, batches);
}

#[test]
fn configured_default_replaces_question_default() {
    let template = Template::load(Path::new("tests/fixtures/text-default/template")).unwrap();
    let mut defaults = indexmap::IndexMap::new();
    defaults.insert(
        Id::parse("second").unwrap(),
        RawAnswer(serde_json::json!("Configured")),
    );
    let Interview::Asking(pending) = Interview::start(
        &template,
        Seed {
            now: support::expectation(Path::new("tests/fixtures/text-default"))
                .now
                .parse()
                .unwrap(),
            defaults,
            context: toha::context::InvocationContext::for_target(
                toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
            ),
        },
    )
    .unwrap() else {
        panic!()
    };
    let Interview::Complete(completed) = pending
        .answer(
            [(
                Id::parse("first").unwrap(),
                RawAnswer(serde_json::json!("Input")),
            )]
            .into_iter()
            .collect(),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        completed.answers.get(&Id::parse("second").unwrap()),
        Some(&toha::Answer::Text("Configured".into()))
    );
}

#[test]
fn configured_default_does_not_evaluate_question_default() {
    let template = Template::load(Path::new("tests/fixtures/err-default-render/template")).unwrap();
    let mut defaults = indexmap::IndexMap::new();
    defaults.insert(
        Id::parse("second").unwrap(),
        RawAnswer(serde_json::json!("Configured")),
    );
    let seed = Seed {
        now: support::expectation(Path::new("tests/fixtures/err-default-render"))
            .now
            .parse()
            .unwrap(),
        defaults,
        context: toha::context::InvocationContext::for_target(
            toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
        ),
    };
    let Interview::Asking(pending) = Interview::start(&template, seed).unwrap() else {
        panic!()
    };
    let mut answers = RawAnswers::new();
    answers.insert(
        Id::parse("first").unwrap(),
        RawAnswer(serde_json::json!("Input")),
    );
    let Interview::Complete(completed) = pending.answer(answers).unwrap() else {
        panic!()
    };
    assert_eq!(
        completed.answers.get(&Id::parse("second").unwrap()),
        Some(&toha::Answer::Text("Configured".into()))
    );
}

#[test]
fn false_when_waits_for_all_node_references() {
    for name in [
        "skip-boundary",
        "skip-prompt-boundary",
        "group-skip-boundary",
    ] {
        let fixture = Path::new("tests/fixtures").join(name);
        let template = Template::load(&fixture.join("template")).unwrap();
        let seed = Seed {
            now: support::expectation(&fixture).now.parse().unwrap(),
            defaults: indexmap::IndexMap::new(),
            context: toha::context::InvocationContext::for_target(
                toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
            ),
        };
        let Interview::Asking(first_batch) = Interview::start(&template, seed).unwrap() else {
            panic!("{name}: first batch")
        };
        let ids: Vec<_> = first_batch
            .batch()
            .items
            .iter()
            .filter_map(|item| match item {
                toha::Item::Prompt(prompt) => Some(prompt.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            ["first"],
            "{name}: skipped node ran ahead of its references"
        );
        let Interview::Asking(second_batch) = first_batch
            .answer(
                [(
                    Id::parse("first").unwrap(),
                    RawAnswer(serde_json::json!("ready")),
                )]
                .into_iter()
                .collect(),
            )
            .unwrap()
        else {
            panic!("{name}: second batch")
        };
        let ids: Vec<_> = second_batch
            .batch()
            .items
            .iter()
            .filter_map(|item| match item {
                toha::Item::Prompt(prompt) => Some(prompt.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["last"], "{name}: skipped default was not recorded");
    }
}

#[test]
fn check_preserves_format_evaluation_failure() {
    let fixture = Path::new("tests/fixtures/err-format-eval");
    let template = Template::load(&fixture.join("template")).unwrap();
    let seed = Seed {
        now: support::expectation(fixture).now.parse().unwrap(),
        defaults: indexmap::IndexMap::new(),
        context: toha::context::InvocationContext::for_target(
            toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
        ),
    };
    let Interview::Asking(pending) = Interview::start(&template, seed).unwrap() else {
        panic!()
    };
    let error = pending
        .check(
            &Id::parse("item").unwrap(),
            RawAnswer(serde_json::json!("ok")),
        )
        .unwrap_err();
    let toha::CheckError::Eval(error) = error else {
        panic!("format conversion must be evaluation failure")
    };
    assert_eq!(error.field, "format");
}

#[test]
fn false_group_waits_for_all_skipped_defaults_before_rendering_any() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("template")).unwrap();
    fs::write(
        folder.path().join("template.yml"),
        r#"
name: sample
interview:
  - id: first
    type: text
    prompt: First?
  - group: hidden
    when: "false"
    nodes:
      - id: early
        type: text
        prompt: Early?
        default: "{{ 'value' | nope }}"
      - id: late
        type: text
        prompt: Late?
        default: "{{ first }}"
"#,
    )
    .unwrap();
    let template = Template::load(folder.path()).unwrap();
    let seed = Seed {
        now: "2026-01-02T03:04:05+00:00[UTC]".parse().unwrap(),
        defaults: indexmap::IndexMap::new(),
        context: toha::context::InvocationContext::for_target(
            toha::staging::canonical_target(std::path::Path::new(".")).unwrap(),
        ),
    };
    let Interview::Asking(pending) = Interview::start(&template, seed).unwrap() else {
        panic!()
    };
    let ids: Vec<_> = pending
        .batch()
        .items
        .iter()
        .filter_map(|item| match item {
            toha::Item::Prompt(prompt) => Some(prompt.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["first"]);
}

#[test]
fn every_documented_example_loads() {
    for entry in fs::read_dir("docs/examples").unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            Template::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
}
