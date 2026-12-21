// ---
// relationships:
//   verifies: applied-record
// ---
//! Applied-record line 2: each file validates against the line it declares,
//! the optional `template_version` and `render_inputs` members round-trip, and
//! a write never lowers a file's line.
use serde_json::{Value, json};
use toha::applied::{AppliedRecord, SCHEMA_2, SCHEMA_ID, SCHEMA_ID_2};

fn line_2() -> Value {
    let mut value: Value =
        serde_json::from_str(include_str!("records/applied-record/valid.json")).unwrap();
    value["$schema"] = json!(SCHEMA_ID_2);
    value["applications"][0]["template_version"] = json!("2.0.0-rc.1+build.5");
    value["applications"][0]["render_inputs"] =
        json!({ "projection": 2, "previous": { "version": null } });
    value
}

fn parse(value: &Value) -> Result<AppliedRecord, String> {
    AppliedRecord::parse(&serde_json::to_vec(value).unwrap()).map_err(|e| e.to_string())
}

fn written(record: &AppliedRecord) -> Value {
    serde_json::from_slice(&record.to_json_bytes().unwrap()).unwrap()
}

#[test]
fn the_line_2_schema_is_published_at_its_own_identifier() {
    let schema: Value = serde_norway::from_str(SCHEMA_2).unwrap();
    assert_eq!(schema["$id"], SCHEMA_ID_2);
    assert_eq!(schema["properties"]["$schema"]["const"], SCHEMA_ID_2);
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&line_2()));
}

#[test]
fn line_2_members_round_trip_exactly() {
    let value = line_2();
    let record = parse(&value).unwrap();
    let application = &record.applications()[0];
    assert_eq!(
        application
            .template_version()
            .map(ToString::to_string)
            .as_deref(),
        Some("2.0.0-rc.1+build.5")
    );
    assert_eq!(written(&record), value);
    let mut value = line_2();
    value["applications"][0]["render_inputs"] = json!({
        "projection": 2,
        "previous": { "exists": true, "version": "1.0.0", "answers": { "level": null } },
        "skipped": { "targets": ["windows"] }
    });
    assert_eq!(written(&parse(&value).unwrap()), value);
}

#[test]
fn a_line_1_record_stays_line_1_and_a_line_2_record_is_never_lowered() {
    let line_1: Value =
        serde_json::from_str(include_str!("records/applied-record/valid.json")).unwrap();
    assert_eq!(written(&parse(&line_1).unwrap())["$schema"], SCHEMA_ID);
    let mut plain_line_2 = line_1.clone();
    plain_line_2["$schema"] = json!(SCHEMA_ID_2);
    assert_eq!(
        written(&parse(&plain_line_2).unwrap()),
        plain_line_2,
        "an entry without line 2 members keeps the file at line 2"
    );
}

#[test]
fn each_file_validates_against_the_line_it_declares() {
    let mut value = line_2();
    value["$schema"] = json!(SCHEMA_ID);
    let error = parse(&value).unwrap_err();
    assert!(
        error.contains("fails its schema at /applications/0"),
        "{error}"
    );
    let mut value = line_2();
    value["$schema"] = json!("https://wyrd.foo/toha/schemas/applied-record/3");
    assert_eq!(
        parse(&value).unwrap_err(),
        "applied record fails its schema at /$schema",
        "the 0.5.x diagnostic for a newer line is unchanged"
    );
}

#[test]
fn malformed_line_2_members_are_refused() {
    let cases: [(&str, Value); 10] = [
        ("template_version", json!("v2.0.0")),
        ("template_version", json!(null)),
        ("render_inputs", json!({})),
        ("render_inputs", json!({ "projection": 3 })),
        ("render_inputs", json!({ "projection": 2, "previous": {} })),
        ("render_inputs", json!({ "previous": { "version": "2.0" } })),
        ("render_inputs", json!({ "skipped": {} })),
        ("render_inputs", json!({ "skipped": { "Bad-Id": 1 } })),
        ("render_inputs", json!({ "projection": 2, "extra": true })),
        ("render_inputs", json!({ "previous": { "exists": "yes" } })),
    ];
    for (member, bad) in cases {
        let mut value = line_2();
        value["applications"][0][member] = bad.clone();
        assert!(parse(&value).is_err(), "{member}: {bad}");
    }
}

#[test]
fn render_inputs_require_a_reproducible_revision() {
    let mut value = line_2();
    value["applications"][0]["commit"] = Value::Null;
    assert!(
        parse(&value).is_err(),
        "an unversioned entry has no render inputs"
    );
    value["applications"][0]
        .as_object_mut()
        .unwrap()
        .remove("render_inputs");
    assert!(
        parse(&value).is_ok(),
        "an unversioned entry may keep its version"
    );
    value["applications"][0]["content_digest"] = json!("d".repeat(64));
    value["applications"][0]["render_inputs"] = json!({ "projection": 2 });
    assert!(parse(&value).is_ok(), "a content digest is reproducible");
}
