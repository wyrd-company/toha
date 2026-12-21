// ---
// relationships:
//   validates: architecture
//   references: publish-docs
// ---
//! Execute the docs release rules against real Git repositories: the docs
//! version check, and Publish docs' revision selection with the GitHub
//! Release lookup stubbed and nothing published.
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::TempDir;

const REPOSITORY: &str = "wyrd-company/toha";
const SELECT_STEP: &str = "Select the docs revision";
const PUBLISHER: &str = "wyrd-company/wyrd.foo/.github/workflows/publish-docs.yml@v2";

fn workflow() -> Value {
    serde_norway::from_str(include_str!("../.github/workflows/publish-docs.yml")).unwrap()
}

fn select_step(workflow: &Value) -> &Value {
    workflow["jobs"]["select"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["name"] == SELECT_STEP)
        .unwrap_or_else(|| panic!("missing select step: {SELECT_STEP}"))
}

/// Replaces `from` in the select step's script once, so a guard can be broken.
fn mutate(workflow: &Value, from: &str, to: &str) -> Value {
    let mut workflow = workflow.clone();
    let steps = workflow["jobs"]["select"]["steps"].as_array_mut().unwrap();
    let step = steps
        .iter_mut()
        .find(|step| step["name"] == SELECT_STEP)
        .unwrap();
    let script = step["run"].as_str().unwrap();
    assert_eq!(script.matches(from).count(), 1, "mutation target: {from}");
    step["run"] = Value::String(script.replacen(from, to, 1));
    workflow
}

/// The fixture history: each commit's toha version and docs version, as
/// `intentional apply` projects them into `docs/user/docs.yml`.
const COMMITS: [(&str, &str); 3] = [
    // The current release, with its docs.
    ("0.5.1", "0.1.3"),
    // A mixed release: a product release that also changes the docs.
    ("0.6.0", "0.2.0"),
    // A docs-only release after it.
    ("0.6.0", "0.2.1"),
];
const CURRENT: usize = 0;
const MIXED: usize = 1;
const DOCS_ONLY: usize = 2;

/// The repository's `docs.yml` with the versions Intentional projects.
fn docs_yml(version: &str, docs_version: &str) -> String {
    let real = include_str!("../docs/user/docs.yml");
    assert_eq!(real.matches("\n    version: ").count(), 1);
    assert_eq!(real.matches("\n    docs-version: ").count(), 1);
    real.lines()
        .map(|line| {
            if line.starts_with("    version: ") {
                format!("    version: {version}")
            } else if line.starts_with("    docs-version: ") {
                format!("    docs-version: {docs_version}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(["-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"])
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Stands in for `gh api repos/<repo>/releases/tags/<tag> --jq .draft` and
/// answers from `releases`, with the real CLI's 404 and 403 messages.
const GH: &str = r#"#!/bin/bash
set -euo pipefail
printf '%s\n' "$*" >> "$FIXTURE/gh-calls"
prefix="repos/$GITHUB_REPOSITORY/releases/tags/"
if [[ $# != 4 || $1 != api || $2 != "$prefix"* || $3 != --jq || $4 != .draft ]]; then
  echo "unexpected gh call: $*" >&2
  exit 2
fi
state="$(awk -v tag="${2#"$prefix"}" '$1 == tag { print $2 }' "$FIXTURE/releases")"
case "$state" in
  published) echo false ;;
  draft) echo true ;;
  denied)
    echo '{"message":"Forbidden","status":"403"}'
    echo 'gh: Forbidden (HTTP 403)' >&2
    exit 1 ;;
  '')
    echo '{"message":"Not Found","status":"404"}'
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1 ;;
  *)
    echo "unexpected release state: $state" >&2
    exit 2 ;;
esac
"#;

/// A repository with the fixture history and the GitHub Releases it has.
struct Fixture {
    dir: TempDir,
    commits: Vec<String>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join("docs/user")).unwrap();
        fs::create_dir_all(dir.path().join("bin")).unwrap();
        fs::create_dir_all(dir.path().join("runner")).unwrap();
        let gh = dir.path().join("bin/gh");
        fs::write(&gh, GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.path().join("releases"), "").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let mut commits = Vec::new();
        for (version, docs_version) in COMMITS {
            fs::write(
                repo.join("docs/user/docs.yml"),
                docs_yml(version, docs_version),
            )
            .unwrap();
            git(&repo, &["add", "docs/user/docs.yml"]);
            git(&repo, &["commit", "-q", "-m", version]);
            commits.push(git(&repo, &["rev-parse", "HEAD"]));
        }
        Fixture { dir, commits }
    }

    fn repo(&self) -> std::path::PathBuf {
        self.dir.path().join("repo")
    }

    /// Pushes an annotated tag on a fixture commit, as `intentional tag` makes it.
    fn tag(&self, name: &str, commit: usize) -> &Self {
        git(
            &self.repo(),
            &["tag", "-a", "-m", name, name, &self.commits[commit]],
        );
        self
    }

    /// Sets a GitHub Release's state: `published`, `draft`, or `denied` to refuse the lookup.
    fn release(&self, tag: &str, state: &str) -> &Self {
        let path = self.dir.path().join("releases");
        let mut releases: String = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter(|line| line.split(' ').next() != Some(tag))
            .map(|line| format!("{line}\n"))
            .collect();
        releases.push_str(&format!("{tag} {state}\n"));
        fs::write(path, releases).unwrap();
        self
    }

    /// The commit and the versions of `docs/user/docs.yml` at a ref.
    fn revision(&self, reference: &str) -> (String, String) {
        let commit = git(
            &self.repo(),
            &["rev-parse", &format!("{reference}^{{commit}}")],
        );
        let docs = git(
            &self.repo(),
            &["show", &format!("{reference}:docs/user/docs.yml")],
        );
        let versions = docs
            .lines()
            .filter(|line| {
                line.starts_with("    version: ") || line.starts_with("    docs-version: ")
            })
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(", ");
        (commit, versions)
    }

    /// Runs the select step for one event, as the runner runs a bash step.
    fn select(&self, workflow: &Value, event: &[(&str, &str)]) -> Selection {
        let root = self.dir.path();
        let output_file = root.join("runner/output");
        let summary_file = root.join("runner/summary");
        let calls_file = root.join("gh-calls");
        for file in [&output_file, &summary_file, &calls_file] {
            fs::write(file, "").unwrap();
        }
        let step = select_step(workflow);
        // The runner sets every declared step variable, empty when its expression is.
        let mut env: BTreeMap<&str, &str> = step["env"]
            .as_object()
            .unwrap()
            .keys()
            .map(|key| (key.as_str(), ""))
            .collect();
        for (key, value) in event {
            assert!(
                env.contains_key(key),
                "the select step does not declare {key}"
            );
            env.insert(key, value);
        }
        let output = Command::new("bash")
            .args(["--noprofile", "--norc", "-eo", "pipefail", "-c"])
            .arg(step["run"].as_str().unwrap())
            .current_dir(self.repo())
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .env("HOME", root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FIXTURE", root)
            .env("GITHUB_REPOSITORY", REPOSITORY)
            .env("GITHUB_OUTPUT", &output_file)
            .env("GITHUB_STEP_SUMMARY", &summary_file)
            .env("RUNNER_TEMP", root.join("runner"))
            .envs(env)
            .output()
            .unwrap();
        let outputs = fs::read_to_string(&output_file)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        Selection {
            succeeded: output.status.success(),
            outputs,
            log: format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            summary: fs::read_to_string(&summary_file).unwrap(),
            gh_calls: fs::read_to_string(&calls_file)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect(),
        }
    }
}

#[derive(Debug)]
struct Selection {
    succeeded: bool,
    outputs: BTreeMap<String, String>,
    log: String,
    summary: String,
    gh_calls: Vec<String>,
}

impl Selection {
    /// The ref the publish job receives, or why the run does not publish.
    fn published(&self) -> Result<Option<&str>, String> {
        if !self.succeeded {
            return Err(format!("the select step failed: {}", self.log));
        }
        match self.outputs.get("publish").map(String::as_str) {
            Some("true") => self
                .outputs
                .get("ref")
                .map(|reference| Some(reference.as_str()))
                .ok_or_else(|| "publish=true without a ref".into()),
            Some("false") if !self.outputs.contains_key("ref") => Ok(None),
            other => Err(format!("unexpected outputs: {other:?} {:?}", self.outputs)),
        }
    }

    /// The step failed before the publish job, with an error naming `needle`.
    fn refused(&self, needle: &str) -> Result<(), String> {
        if self.succeeded
            || self
                .outputs
                .get("publish")
                .is_some_and(|value| value == "true")
        {
            return Err(format!(
                "expected a refusal, got {:?}: {}",
                self.outputs, self.log
            ));
        }
        if !self.log.contains("::error::") || !self.log.contains(needle) {
            return Err(format!(
                "the refusal does not name {needle:?}: {}",
                self.log
            ));
        }
        Ok(())
    }
}

fn push(tag: &str) -> [(&'static str, &str); 2] {
    [("EVENT_NAME", "push"), ("DOCS_TAG", tag)]
}

fn cd_completed<'a>(
    tag: &'a str,
    conclusion: &'a str,
    event: &'a str,
    repository: &'a str,
) -> [(&'static str, &'a str); 5] {
    [
        ("EVENT_NAME", "workflow_run"),
        ("RUN_TAG", tag),
        ("RUN_CONCLUSION", conclusion),
        ("RUN_EVENT", event),
        ("RUN_REPOSITORY", repository),
    ]
}

/// A mixed release pushes `0.6.0` and `toha-docs@0.2.0` on one commit. The
/// docs-tag run starts while CD is still building, before the GitHub Release
/// exists. It publishes nothing and asks for no Release, so it cannot wait for
/// one; the successful CD run then publishes that same commit, once.
fn mixed_release(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    fixture
        .tag("0.5.1", CURRENT)
        .tag("toha-docs@0.1.3", CURRENT)
        .release("0.5.1", "published")
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED);

    let early = fixture.select(workflow, &push("toha-docs@0.2.0"));
    if early.published()?.is_some() {
        return Err(format!("an early docs tag published: {early:?}"));
    }
    if !early.gh_calls.is_empty() {
        return Err(format!(
            "an early docs tag looked up a Release: {:?}",
            early.gh_calls
        ));
    }
    if !early.summary.contains("CD run for 0.6.0 succeeds") {
        return Err(format!(
            "the early run does not say who publishes: {}",
            early.summary
        ));
    }

    fixture.release("0.6.0", "published");
    let cd = fixture.select(
        workflow,
        &cd_completed("0.6.0", "success", "push", REPOSITORY),
    );
    let Some(reference) = cd.published()? else {
        return Err("a successful CD run published nothing".into());
    };
    if fixture.revision(reference) != fixture.revision("toha-docs@0.2.0") {
        return Err(format!(
            "CD published {:?}, not the docs tag's revision {:?}",
            fixture.revision(reference),
            fixture.revision("toha-docs@0.2.0")
        ));
    }
    if fixture.revision(reference).1 != "version: 0.6.0, docs-version: 0.2.0" {
        return Err(format!(
            "unexpected docs at {reference}: {:?}",
            fixture.revision(reference)
        ));
    }
    Ok(())
}

/// A CD run that fails, is cancelled, was started by hand or ran in another
/// repository releases nothing, so its completion publishes nothing. A
/// successful re-run of the same release publishes it.
fn failed_cd(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .release("0.6.0", "published");
    for (conclusion, event, repository) in [
        ("failure", "push", REPOSITORY),
        ("cancelled", "push", REPOSITORY),
        ("success", "workflow_dispatch", REPOSITORY),
        ("success", "push", "someone/toha"),
    ] {
        let run = fixture.select(
            workflow,
            &cd_completed("0.6.0", conclusion, event, repository),
        );
        if run.published()?.is_some() {
            return Err(format!(
                "CD {conclusion} from {event} in {repository} published"
            ));
        }
    }
    let rerun = fixture.select(
        workflow,
        &cd_completed("0.6.0", "success", "push", REPOSITORY),
    );
    if rerun.published()? != Some("0.6.0") {
        return Err(format!(
            "a successful re-run did not publish 0.6.0: {rerun:?}"
        ));
    }
    Ok(())
}

/// A docs-only release tags `toha-docs@0.2.1` on a later commit whose docs
/// still name toha 0.6.0. Pushed before Release 0.6.0 exists, it fails at
/// once and asks for no wait; once the Release exists, a re-run publishes the
/// docs tag itself.
fn independent_docs_tag(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY);

    let early = fixture.select(workflow, &push("toha-docs@0.2.1"));
    early.refused("after the CD run for 0.6.0 succeeds")?;
    if early.gh_calls.len() != 1 {
        return Err(format!("expected one Release lookup: {:?}", early.gh_calls));
    }

    fixture.release("0.6.0", "draft");
    fixture
        .select(workflow, &push("toha-docs@0.2.1"))
        .refused("no published GitHub Release")?;

    fixture.release("0.6.0", "published");
    let rerun = fixture.select(workflow, &push("toha-docs@0.2.1"));
    if rerun.published()? != Some("toha-docs@0.2.1") {
        return Err(format!("the docs tag did not publish itself: {rerun:?}"));
    }
    if fixture.revision("toha-docs@0.2.1").1 != "version: 0.6.0, docs-version: 0.2.1" {
        return Err("unexpected docs at toha-docs@0.2.1".into());
    }
    Ok(())
}

/// A docs tag pushed before the release tag of its commit has neither the
/// release tag nor the Release, so it fails rather than publishing the docs
/// of an unreleased version.
fn docs_tag_before_release_tag(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    fixture.tag("toha-docs@0.2.0", MIXED);
    fixture
        .select(workflow, &push("toha-docs@0.2.0"))
        .refused("release tag 0.6.0 is not on its commit")
}

/// A refused or failed lookup is not read as a missing Release.
fn lookup_error(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY)
        .release("0.6.0", "denied");
    let run = fixture.select(workflow, &push("toha-docs@0.2.1"));
    run.refused("Could not read the GitHub Release for toha 0.6.0")?;
    if !run.log.contains("HTTP 403") {
        return Err(format!("the refusal hides the lookup error: {}", run.log));
    }
    Ok(())
}

/// A manual run publishes the tag or commit it names, without checks.
fn manual_run(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::new();
    let commit = fixture.commits[DOCS_ONLY].clone();
    for reference in ["toha-docs@0.2.1", "0.5.1", commit.as_str()] {
        let run = fixture.select(
            workflow,
            &[
                ("EVENT_NAME", "workflow_dispatch"),
                ("DISPATCH_REF", reference),
            ],
        );
        if run.published()? != Some(reference) || !run.gh_calls.is_empty() {
            return Err(format!("a manual run for {reference}: {run:?}"));
        }
    }
    Ok(())
}

/// The triggers and the wiring between the select job and the publisher.
fn wiring(workflow: &Value) -> Result<(), String> {
    let on = &workflow["on"];
    let triggers: Vec<&String> = on.as_object().unwrap().keys().collect();
    if triggers != ["push", "workflow_dispatch", "workflow_run"] {
        return Err(format!("unexpected triggers: {triggers:?}"));
    }
    // Only docs tags push-trigger publication, so a plain push to main does not.
    if on["push"] != json!({"tags": ["toha-docs@*"]}) {
        return Err(format!(
            "push must trigger only on docs tags: {}",
            on["push"]
        ));
    }
    if on["workflow_run"] != json!({"workflows": ["CD"], "types": ["completed"]}) {
        return Err(format!(
            "unexpected workflow_run trigger: {}",
            on["workflow_run"]
        ));
    }
    let inputs: Vec<&String> = on["workflow_dispatch"]["inputs"]
        .as_object()
        .ok_or("a manual run takes inputs")?
        .keys()
        .collect();
    if inputs
        != [
            "feature",
            "feature-days",
            "feature-product",
            "feature-reason",
            "ref",
        ]
        || on["workflow_dispatch"]["inputs"]["ref"]["required"] != true
    {
        return Err(format!("unexpected manual inputs: {inputs:?}"));
    }
    if workflow["permissions"] != json!({}) {
        return Err("the workflow grants no default permissions".into());
    }

    let jobs: Vec<&String> = workflow["jobs"].as_object().unwrap().keys().collect();
    if jobs != ["publish", "select"] {
        return Err(format!("unexpected jobs: {jobs:?}"));
    }
    let select = &workflow["jobs"]["select"];
    if select.get("if").is_some() || select["permissions"] != json!({"contents": "read"}) {
        return Err("select runs for every trigger with read access".into());
    }
    if select["outputs"]
        != json!({
            "publish": "${{ steps.select.outputs.publish }}",
            "ref": "${{ steps.select.outputs.ref }}",
        })
    {
        return Err(format!("unexpected select outputs: {}", select["outputs"]));
    }
    let steps = select["steps"].as_array().unwrap();
    let checkout = &steps[0];
    if steps.len() != 2
        || !checkout["uses"]
            .as_str()
            .unwrap_or("")
            .starts_with("actions/checkout@")
        || checkout["if"] != "github.event_name == 'push'"
        || checkout["with"] != json!({"fetch-depth": 0, "persist-credentials": false})
    {
        return Err("only a docs tag push checks out the repository, with every tag".into());
    }
    let step = select_step(workflow);
    if step["id"] != "select"
        || step["env"]
            != json!({
                "EVENT_NAME": "${{ github.event_name }}",
                "DISPATCH_REF": "${{ inputs.ref }}",
                "RUN_CONCLUSION": "${{ github.event.workflow_run.conclusion }}",
                "RUN_EVENT": "${{ github.event.workflow_run.event }}",
                "RUN_REPOSITORY": "${{ github.event.workflow_run.head_repository.full_name }}",
                "RUN_TAG": "${{ github.event.workflow_run.head_branch }}",
                "DOCS_TAG": "${{ github.ref_name }}",
                "GH_TOKEN": "${{ github.token }}",
            })
    {
        return Err(format!("unexpected select step inputs: {}", step["env"]));
    }

    let publish = &workflow["jobs"]["publish"];
    if publish["needs"] != "select"
        || publish["if"] != "needs.select.outputs.publish == 'true'"
        || publish["uses"] != PUBLISHER
        || publish["permissions"] != json!({"contents": "read"})
    {
        return Err("publish must run the publisher only when select chose a ref".into());
    }
    if publish["with"]
        != json!({
            "ref": "${{ needs.select.outputs.ref }}",
            "feature": "${{ inputs.feature || false }}",
            "feature-product": "${{ inputs.feature-product || '' }}",
            "feature-days": "${{ inputs.feature-days || '14' }}",
            "feature-reason": "${{ inputs.feature-reason || '' }}",
        })
    {
        return Err(format!(
            "publish must take the selected ref: {}",
            publish["with"]
        ));
    }
    Ok(())
}

#[test]
fn a_mixed_release_publishes_its_docs_once_after_cd_succeeds() {
    mixed_release(&workflow()).unwrap();
}

#[test]
fn a_failed_cd_run_publishes_nothing_until_a_rerun_succeeds() {
    failed_cd(&workflow()).unwrap();
}

#[test]
fn an_independent_docs_tag_publishes_only_after_its_release_exists() {
    independent_docs_tag(&workflow()).unwrap();
}

#[test]
fn a_docs_tag_pushed_before_its_release_tag_fails() {
    docs_tag_before_release_tag(&workflow()).unwrap();
}

#[test]
fn a_release_lookup_error_is_not_a_missing_release() {
    lookup_error(&workflow()).unwrap();
}

#[test]
fn a_manual_run_publishes_the_named_ref() {
    manual_run(&workflow()).unwrap();
}

#[test]
fn only_the_selected_ref_reaches_the_publisher() {
    wiring(&workflow()).unwrap();
}

#[test]
fn mutations_expose_each_publication_guard() {
    let workflow = workflow();
    let refused = |result: Result<(), String>, needle: &str| {
        let error = result.expect_err("the mutation went unnoticed");
        assert!(error.contains(needle), "{needle:?} not in: {error}");
    };

    // Without the same-commit rule, an early docs tag asks for the Release
    // CD has not created yet.
    let no_deferral = mutate(
        &workflow,
        r#"if [[ "$release_commit" == "$docs_commit" ]]; then"#,
        "if false; then",
    );
    refused(mixed_release(&no_deferral), "the select step failed");

    // Without the conclusion check, a failed CD run publishes.
    let any_conclusion = mutate(&workflow, r#""$RUN_CONCLUSION" == success && "#, "");
    refused(failed_cd(&any_conclusion), "CD failure from push");

    // Without the event check, a dispatched build-only CD run publishes.
    let any_event = mutate(&workflow, r#""$RUN_EVENT" == push &&"#, "");
    refused(failed_cd(&any_event), "CD success from workflow_dispatch");

    // Without the repository check, a run elsewhere publishes.
    let any_repository = mutate(
        &workflow,
        r#""$RUN_REPOSITORY" == "$GITHUB_REPOSITORY""#,
        "true",
    );
    refused(failed_cd(&any_repository), "someone/toha");

    // Without the Release requirement, an independent docs tag publishes the
    // docs of a version that has no Release.
    let no_release = mutate(
        &workflow,
        r#"lookup="$RUNNER_TEMP/release-lookup""#,
        r#"publish "$DOCS_TAG" mutated; exit 0"#,
    );
    refused(independent_docs_tag(&no_release), "expected a refusal");
    refused(
        docs_tag_before_release_tag(&no_release),
        "expected a refusal",
    );

    // A draft Release is not a published one.
    let drafts = mutate(
        &workflow,
        r#"[[ "$draft" == false ]]"#,
        r#"[[ -n "$draft" ]]"#,
    );
    refused(independent_docs_tag(&drafts), "expected a refusal");

    // A refused lookup must not read as a missing Release.
    let errors_as_missing = mutate(
        &workflow,
        r#"elif ! grep -q 'HTTP 404' "$lookup"; then"#,
        "elif false; then",
    );
    refused(lookup_error(&errors_as_missing), "Could not read");

    // The publisher must take the selected ref, not the triggering one.
    let mut trigger_ref = workflow.clone();
    trigger_ref["jobs"]["publish"]["with"]["ref"] =
        json!("${{ inputs.ref || github.event.workflow_run.head_branch || github.ref_name }}");
    refused(wiring(&trigger_ref), "publish must take the selected ref");
    let mut unconditional = workflow.clone();
    unconditional["jobs"]["publish"]
        .as_object_mut()
        .unwrap()
        .remove("if");
    refused(wiring(&unconditional), "only when select chose a ref");

    // A branch push trigger would publish a plain push to main.
    let mut on_main = workflow.clone();
    on_main["on"]["push"]["branches"] = json!(["main"]);
    refused(wiring(&on_main), "push must trigger only on docs tags");
}

// The docs version check: scripts/release/check-docs-intent.sh, run in a
// repository whose last docs release is toha-docs@0.1.3.

const DOCS_CHECK: &str = include_str!("../scripts/release/check-docs-intent.sh");
const TOHA_ONLY: &str = "---\ntoha: minor\n---\n\nA product change.\n";
const MIXED_INTENT: &str =
    "---\ntoha: minor\ntoha-docs: patch\n---\n\nA product change and its docs.\n";
const DOCS_ONLY_INTENT: &str = "---\ntoha-docs: patch\n---\n\nA docs change.\n";

/// A repository at the docs release toha-docs@0.1.3 of toha 0.5.1, with a
/// page, the docs changelog and no pending intents.
struct Docs {
    dir: TempDir,
}

impl Docs {
    fn released() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let docs = Docs { dir };
        fs::create_dir_all(docs.path().join(".intentional/intents")).unwrap();
        docs.write("docs/user/docs.yml", &docs_yml("0.5.1", "0.1.3"));
        docs.write("docs/user/overview.md", "# Overview\n");
        docs.write("docs/user/CHANGELOG.md", "# Changelog\n");
        git(docs.path(), &["init", "-q", "-b", "main"]);
        git(docs.path(), &["add", "."]);
        git(docs.path(), &["commit", "-q", "-m", "docs 0.1.3"]);
        git(docs.path(), &["tag", "-a", "-m", "docs", "toha-docs@0.1.3"]);
        docs
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, contents: &str) -> &Self {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        self
    }

    fn intent(&self, contents: &str) -> &Self {
        self.write(".intentional/intents/change.md", contents)
    }

    /// The versions `intentional apply` writes for a release.
    fn apply(&self, version: &str, docs_version: &str) -> &Self {
        fs::remove_dir_all(self.path().join(".intentional/intents")).unwrap();
        fs::create_dir_all(self.path().join(".intentional/intents")).unwrap();
        self.write("docs/user/docs.yml", &docs_yml(version, docs_version))
    }

    fn commit(&self) -> &Self {
        git(self.path(), &["add", "-A"]);
        git(self.path(), &["commit", "-q", "-m", "change"]);
        self
    }

    /// Runs `script` as the docs version check from the repository root.
    fn check(&self, script: &str) -> (bool, String) {
        let path = self.dir.path().join(".git/check-docs-intent.sh");
        fs::write(&path, script).unwrap();
        let output = Command::new("bash")
            .arg(&path)
            .current_dir(self.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        (
            output.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    }
}

fn passes(docs: &Docs, script: &str, needle: &str) -> Result<(), String> {
    match docs.check(script) {
        (true, log) if log.contains(needle) => Ok(()),
        (succeeded, log) => Err(format!(
            "expected a pass with {needle:?}, got {succeeded}: {log}"
        )),
    }
}

fn fails(docs: &Docs, script: &str, needles: &[&str]) -> Result<(), String> {
    match docs.check(script) {
        (false, log) if needles.iter().all(|needle| log.contains(needle)) => Ok(()),
        (succeeded, log) => Err(format!(
            "expected a failure naming {needles:?}, got {succeeded}: {log}"
        )),
    }
}

/// A product release that leaves the docs unchanged keeps the docs version:
/// a toha-only intent and the version Intentional writes pass, before and
/// after the release is applied.
fn unchanged_docs(script: &str) -> Result<(), String> {
    let docs = Docs::released();
    passes(&docs, script, "matches toha-docs@0.1.3")?;
    docs.intent(TOHA_ONLY);
    passes(&docs, script, "matches toha-docs@0.1.3")?;
    docs.apply("0.6.0", "0.1.3").commit();
    passes(&docs, script, "matches toha-docs@0.1.3")
}

/// A docs change with a toha-only intent fails, before and after the release
/// is applied: the 0.5.0 release shipped its docs under the docs version of
/// 0.4.2 this way. Naming toha-docs in the intent passes.
fn mixed_release_docs(script: &str) -> Result<(), String> {
    let docs = Docs::released();
    docs.write("docs/user/overview.md", "# Overview\n\nA new option.\n")
        .intent(TOHA_ONLY);
    fails(
        &docs,
        script,
        &[
            "no pending intent releases toha-docs",
            "docs/user/overview.md",
        ],
    )?;
    docs.apply("0.6.0", "0.1.3");
    fails(&docs, script, &["docs/user/overview.md"])?;

    let docs = Docs::released();
    docs.write("docs/user/overview.md", "# Overview\n\nA new option.\n")
        .intent(MIXED_INTENT);
    passes(&docs, script, "releases toha-docs")?;
    // Applied, the release moves the docs version and waits for its tag.
    docs.apply("0.6.0", "0.2.0").commit();
    passes(&docs, script, "waits for its tag toha-docs@0.2.0")
}

/// A docs-only change passes with a toha-docs intent and fails without one.
/// Every published file counts: pages, new files, assets and the content of
/// docs.yml other than the two versions. The docs changelog does not.
fn docs_only_release(script: &str) -> Result<(), String> {
    let docs = Docs::released();
    docs.write("docs/user/overview.md", "# Overview\n\nClearer.\n");
    fails(&docs, script, &["docs/user/overview.md"])?;
    docs.intent(DOCS_ONLY_INTENT);
    passes(&docs, script, "releases toha-docs")?;

    let docs = Docs::released();
    docs.write("docs/user/new-page.md", "# New\n");
    fails(&docs, script, &["docs/user/new-page.md"])?;

    let docs = Docs::released();
    let blurb = docs_yml("0.5.1", "0.1.3").replace("Generate projects", "Generate repositories");
    docs.write("docs/user/docs.yml", &blurb);
    fails(&docs, script, &["docs/user/docs.yml"])?;

    let docs = Docs::released();
    docs.write("docs/user/CHANGELOG.md", "# Changelog\n\n## 0.1.4\n");
    passes(&docs, script, "matches toha-docs@0.1.3")
}

/// Without the docs tags, the check cannot compare and says so.
fn missing_tags(script: &str) -> Result<(), String> {
    let docs = Docs::released();
    git(docs.path(), &["tag", "-d", "toha-docs@0.1.3"]);
    fails(&docs, script, &["Fetch the tags"])
}

#[test]
fn a_product_release_without_docs_changes_keeps_the_docs_version() {
    unchanged_docs(DOCS_CHECK).unwrap();
}

#[test]
fn a_product_release_that_changes_the_docs_needs_a_docs_intent() {
    mixed_release_docs(DOCS_CHECK).unwrap();
}

#[test]
fn a_docs_only_change_needs_a_docs_intent() {
    docs_only_release(DOCS_CHECK).unwrap();
}

#[test]
fn the_docs_check_needs_the_docs_tags() {
    missing_tags(DOCS_CHECK).unwrap();
}

#[test]
fn mutations_expose_each_docs_version_guard() {
    let mutate = |from: &str, to: &str| {
        assert_eq!(
            DOCS_CHECK.matches(from).count(),
            1,
            "mutation target: {from}"
        );
        DOCS_CHECK.replacen(from, to, 1)
    };
    let refused = |result: Result<(), String>, needle: &str| {
        let error = result.expect_err("the mutation went unnoticed");
        assert!(error.contains(needle), "{needle:?} not in: {error}");
    };

    // Counting the versions Intentional writes fails every product release.
    let versions_count = mutate("grep -vE '^    (docs-)?version: '", "grep -vE '^$'");
    refused(unchanged_docs(&versions_count), "expected a pass");

    // A product intent, not only a toha-docs one, lets a docs change through.
    let any_intent = mutate("grep -qE '^toha-docs:'", "grep -qE '^toha'");
    refused(mixed_release_docs(&any_intent), "expected a failure");

    // Without the docs.yml comparison, a changed blurb goes unreleased.
    let no_docs_yml = mutate(r#"    echo "$docs""#, "    :");
    refused(docs_only_release(&no_docs_yml), "docs/user/docs.yml");

    // Without untracked files, a new page goes unreleased.
    let tracked_only = mutate(
        "  git ls-files --others --exclude-standard -- docs/user\n",
        "",
    );
    refused(docs_only_release(&tracked_only), "docs/user/new-page.md");

    // The docs changelog is Intentional's, not a docs change.
    let changelog_counts = mutate(" ':(exclude)docs/user/CHANGELOG.md'", "");
    refused(docs_only_release(&changelog_counts), "expected a pass");

    // Without tags, every comparison would look like an applied release.
    let no_tag_check = mutate(
        r#"if [[ -z "$(git tag --list 'toha-docs@*')" ]]; then"#,
        "if false; then",
    );
    refused(missing_tags(&no_tag_check), "expected a failure");
}
