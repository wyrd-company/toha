// ---
// relationships:
//   implements:
//     - template-format
//     - template-upgrades
// ---
//! The declared template version through the public API: the `version`
//! declaration, the `version_before` filter, and the `toha_template_version`
//! and `toha_previous` built-ins as a fresh interview projects them.

use toha::context::InvocationContext;
use toha::staging::{StagedRecord, canonical_target};
use toha::{Answer, Id, Interview, Seed, Template, VersionChange, VersionComparison};

const NOW: &str = "2026-01-02T03:04:05+00:00[UTC]";

fn write(yaml: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("template")).unwrap();
    std::fs::write(dir.path().join("template.yml"), yaml).unwrap();
    dir
}

fn load(yaml: &str) -> (tempfile::TempDir, Template) {
    let dir = write(yaml);
    let template = Template::load(dir.path()).unwrap_or_else(|e| panic!("{yaml}: {e}"));
    (dir, template)
}

fn load_error(yaml: &str) -> String {
    let dir = write(yaml);
    Template::load(dir.path())
        .expect_err("the template must not load")
        .to_string()
}

/// Starts a fresh interview of `template` and returns its completed answers.
fn answers(template: &Template) -> toha::Answers {
    let target = canonical_target(tempfile::tempdir().unwrap().path()).unwrap();
    let interview = Interview::start(
        template,
        Seed {
            now: NOW.parse().unwrap(),
            defaults: Default::default(),
            context: InvocationContext::for_target(target),
        },
    )
    .unwrap();
    let Interview::Complete(completed) = interview else {
        panic!("the probe interview must complete");
    };
    completed.answers
}

fn value(answers: &toha::Answers, id: &str) -> serde_json::Value {
    match answers.get(&Id::parse(id).unwrap()).expect(id) {
        Answer::Value(value) => value.clone(),
        other => other.to_json(),
    }
}

/// Evaluates `expression` as a computed node of a template declaring `header`.
fn evaluate(header: &str, expression: &str) -> Result<serde_json::Value, String> {
    let yaml = format!(
        "name: w\n{header}interview:\n  - id: probe\n    computed: {}\n",
        serde_json::to_string(expression).unwrap()
    );
    let dir = write(&yaml);
    let template = Template::load(dir.path()).map_err(|e| e.to_string())?;
    let target = canonical_target(tempfile::tempdir().unwrap().path()).unwrap();
    match Interview::start(
        &template,
        Seed {
            now: NOW.parse().unwrap(),
            defaults: Default::default(),
            context: InvocationContext::for_target(target),
        },
    ) {
        Ok(Interview::Complete(completed)) => Ok(value(&completed.answers, "probe")),
        Ok(_) => Err("the probe interview did not complete".into()),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_declared_version_is_parsed_and_kept_exactly() {
    let (_dir, template) = load("name: w\nversion: 2.0.0-rc.1+build.5\n");
    assert_eq!(
        template.version().map(ToString::to_string).as_deref(),
        Some("2.0.0-rc.1+build.5")
    );
    let (_dir, template) = load("name: w\n");
    assert!(template.version().is_none(), "omission leaves it unknown");
}

#[test]
fn a_malformed_version_fails_at_its_declaration() {
    for declaration in [
        "version: null",
        "version: 1",
        "version: [1, 0, 0]",
        "version: v1.0.0",
        "version: '^1.0.0'",
        "version: '>=1.0.0, <2.0.0'",
        "version: '1.0'",
        "version: '1.x'",
        "version: '{{ release }}'",
    ] {
        let error = load_error(&format!("name: w\n{declaration}\n"));
        assert!(error.starts_with("version: "), "{declaration}: {error}");
        assert!(error.contains("SemVer 2.0.0"), "{declaration}: {error}");
    }
}

#[test]
fn the_template_version_built_in_projects_the_declaration() {
    assert_eq!(
        evaluate("version: 2.0.0\n", "toha_template_version").unwrap(),
        serde_json::json!("2.0.0")
    );
    assert_eq!(
        evaluate("", "toha_template_version").unwrap(),
        serde_json::Value::Null,
        "an unversioned template sees none"
    );
}

#[test]
fn a_fresh_apply_sees_no_previous_version() {
    assert_eq!(
        evaluate("version: 2.0.0\n", "toha_previous.version").unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(
        evaluate("", "toha_previous.version is none").unwrap(),
        serde_json::json!(true)
    );
    assert_eq!(
        evaluate("version: 2.0.0\n", "toha_previous.exists").unwrap(),
        serde_json::json!(false),
        "a fresh apply has no previous application"
    );
}

#[test]
fn version_before_compares_by_semver_precedence() {
    let check = |expression: &str| evaluate("", expression).unwrap();
    assert_eq!(
        check("'0.9.0-rc.1' | version_before('0.9.0')"),
        serde_json::json!(true)
    );
    assert_eq!(
        check("'1.4.0' | version_before('2.0.0')"),
        serde_json::json!(true)
    );
    assert_eq!(
        check("'0.9.0+local' | version_before('0.9.0')"),
        serde_json::json!(false)
    );
    assert_eq!(
        check("'0.9.0' | version_before('0.9.0')"),
        serde_json::json!(false)
    );
    assert_eq!(
        check("'0.10.0' | version_before('0.9.0')"),
        serde_json::json!(false)
    );
    assert_eq!(
        check("none | version_before('0.9.0')"),
        serde_json::json!(false)
    );
    // Ordinary Jinja comparison of strings stays lexical.
    assert_eq!(check("'0.10.0' < '0.9.0'"), serde_json::json!(true));
}

#[test]
fn version_before_refuses_invalid_and_undefined_operands() {
    for expression in [
        "none | version_before('2')",
        "'1.0.0' | version_before('v2.0.0')",
        "'1.0.0' | version_before(none)",
        "'1.0' | version_before('2.0.0')",
        "1 | version_before('2.0.0')",
        "toha_previous.missing | version_before('2.0.0')",
    ] {
        let error = evaluate("", expression).expect_err(expression);
        assert!(error.contains("version_before"), "{expression}: {error}");
        assert!(
            error.contains("probe.computed"),
            "{expression}: attributed: {error}"
        );
    }
}

#[test]
fn a_versioned_template_reserves_both_built_in_names() {
    let error = load_error(
        "name: w\nversion: 1.0.0\ndata: { toha_previous: x }\ninterview:\n  - { id: toha_template_version, type: text, prompt: Q? }\n",
    );
    assert!(
        error.contains("version: declaring a version reserves \"toha_previous\"")
            && error.contains("data.toha_previous"),
        "{error}"
    );
    assert!(
        error.contains("reserves \"toha_template_version\"") && error.contains("interview[0].id"),
        "{error}"
    );
    let error = load_error(
        "name: w\nversion: 1.0.0\nfiles:\n  - { source: f.txt, path: '{{ toha_previous }}', each: '[1] as toha_previous' }\n",
    );
    assert!(error.contains("files[0].each"), "{error}");
}

#[test]
fn an_unversioned_template_keeps_its_own_binding() {
    let (_dir, template) = load(
        "name: w\ndata: { toha_previous: mine }\ninterview:\n  - { id: seen, computed: toha_previous }\n  - { id: version, computed: toha_template_version }\n",
    );
    let answers = answers(&template);
    assert_eq!(value(&answers, "seen"), serde_json::json!("mine"));
    assert_eq!(value(&answers, "version"), serde_json::Value::Null);

    // A question that owns the name is asked; the built-in never answers it.
    let (_dir, template) =
        load("name: w\ninterview:\n  - { id: toha_template_version, type: text, prompt: Q? }\n");
    let target = canonical_target(tempfile::tempdir().unwrap().path()).unwrap();
    let interview = Interview::start(
        &template,
        Seed {
            now: NOW.parse().unwrap(),
            defaults: Default::default(),
            context: InvocationContext::for_target(target),
        },
    )
    .unwrap();
    assert!(matches!(interview, Interview::Asking(_)));
}

#[test]
fn a_pre_context_stage_projects_no_version_built_in() {
    let (_dir, template) =
        load("name: w\ninterview:\n  - { id: shown, computed: toha_template_version }\n");
    let directory = tempfile::tempdir().unwrap();
    let target = canonical_target(directory.path()).unwrap();
    let record = StagedRecord::new(
        &target,
        "w".into(),
        String::new(),
        false,
        NOW.into(),
        vec![],
    );
    let Interview::Complete(completed) = record.replay(&template, &target).unwrap() else {
        panic!("expected complete");
    };
    assert_eq!(value(&completed.answers, "shown"), serde_json::Value::Null);
}

#[test]
fn version_change_is_public_for_caller_policy() {
    let version = |text: &str| toha::TemplateVersion::parse(text).unwrap();
    let change = VersionChange::new(Some(version("2.0.0")), Some(version("1.4.0")));
    assert!(change.is_downgrade());
    assert_eq!(change.comparison(), VersionComparison::Downgrade);
    assert_eq!(change.installed().unwrap().to_string(), "2.0.0");
    assert_eq!(change.incoming().unwrap().to_string(), "1.4.0");
}

/// A staged `--like` record pinning `entry` as the seed at target `seed`.
fn seeded(entry: serde_json::Value, seed: &str) -> StagedRecord {
    let directory = tempfile::tempdir().unwrap();
    let target = canonical_target(directory.path()).unwrap();
    let mut record = StagedRecord::new(
        &target,
        "w".into(),
        String::new(),
        false,
        NOW.into(),
        vec![],
    );
    record.seed = Some(seed.into());
    record.seed_entry = Some(entry);
    record
}

fn seed_entry() -> serde_json::Value {
    serde_json::json!({
        "target": "first",
        "template": "forge:example/widget@v2",
        "source": "forge:example/widget",
        "commit": "a".repeat(40),
        "generated": NOW,
        "parts": [],
        "answers": { "name": "seeded" },
        "context": {},
        "paths": {}
    })
}

#[test]
fn a_staged_like_copy_validates_as_line_2_and_seeds_only_answers() {
    let source = "forge:example/widget";
    let with = |member: &str, value: serde_json::Value| {
        let mut entry = seed_entry();
        entry[member] = value;
        entry
    };
    let mut both = with("template_version", serde_json::json!("2.0.0"));
    both["render_inputs"] =
        serde_json::json!({ "projection": 2, "previous": { "version": "1.0.0" } });
    for entry in [
        seed_entry(),
        with("template_version", serde_json::json!("2.0.0")),
        with("render_inputs", serde_json::json!({ "projection": 2 })),
        both,
    ] {
        let seed = toha::operations::pinned_seed(&seeded(entry.clone(), "first"), source)
            .unwrap_or_else(|e| panic!("{entry}: {e}"))
            .expect("a seed");
        assert_eq!(seed.from, "first");
        assert_eq!(
            seed.defaults
                .iter()
                .map(|(id, raw)| (id.to_string(), raw.0.clone()))
                .collect::<Vec<_>>(),
            vec![("name".to_owned(), serde_json::json!("seeded"))],
            "only answers supply defaults: {entry}"
        );
    }
}

#[test]
fn a_staged_like_copy_refuses_malformed_members_and_other_identities() {
    use toha::operations::SeedError;
    let source = "forge:example/widget";
    for (member, value) in [
        ("template_version", serde_json::json!("v2.0.0")),
        ("render_inputs", serde_json::json!({})),
        ("render_inputs", serde_json::json!({ "projection": 1 })),
    ] {
        let mut entry = seed_entry();
        entry[member] = value;
        assert!(
            matches!(
                toha::operations::pinned_seed(&seeded(entry, "first"), source),
                Err(SeedError::Record(_))
            ),
            "{member}"
        );
    }
    assert!(matches!(
        toha::operations::pinned_seed(&seeded(seed_entry(), "first"), "forge:example/other"),
        Err(SeedError::WrongSource)
    ));
    assert!(matches!(
        toha::operations::pinned_seed(&seeded(seed_entry(), "second"), source),
        Err(SeedError::WrongTarget)
    ));
}
