// ---
// relationships:
//   validates: architecture
//   references: publish-docs
// ---
//! Execute the docs release rules against real Git repositories: the docs
//! version check, and Publish docs' revision selection with the CD run list
//! and wyrd.foo's published page stubbed and nothing published.
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::TempDir;

const REPOSITORY: &str = "wyrd-company/toha";
const SELECT_STEP: &str = "Select the docs revision";
const PUBLISHER: &str = "wyrd-company/wyrd.foo/.github/workflows/publish-docs.yml@";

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
const COMMITS: [(&str, &str); 6] = [
    // The current release, with its docs, published on wyrd.foo.
    ("0.5.1", "0.1.3"),
    // A mixed release: a product release that also changes the docs.
    ("0.6.0", "0.2.0"),
    // A docs-only release after it.
    ("0.6.0", "0.2.1"),
    // A product release that leaves the docs unchanged.
    ("0.6.1", "0.2.1"),
    // A later mixed release and a docs-only release after it.
    ("0.7.0", "0.3.0"),
    ("0.7.0", "0.3.1"),
];
const CURRENT: usize = 0;
const MIXED: usize = 1;
const DOCS_ONLY: usize = 2;
const PRODUCT_ONLY: usize = 3;
const NEXT_MIXED: usize = 4;
const NEXT_DOCS_ONLY: usize = 5;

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

/// Stands in for the GitHub API with the real CLI's 404 and 403 messages:
/// the CD runs that succeeded for a release tag, from `cd-runs`; wyrd.foo's
/// toha page, from `site`; and the GitHub Release, from `releases`, which only
/// the selector before review round 1 reads.
const GH: &str = r#"#!/bin/bash
set -euo pipefail
printf '%s\n' "$*" >> "$FIXTURE/gh-calls"
denied() { echo '{"message":"Forbidden","status":"403"}'; echo 'gh: Forbidden (HTTP 403)' >&2; exit 1; }
missing() { echo '{"message":"Not Found","status":"404"}'; echo 'gh: Not Found (HTTP 404)' >&2; exit 1; }
runs="repos/$GITHUB_REPOSITORY/actions/workflows/cd.yml/runs?event=push&status=success&branch="
site="repos/wyrd-company/wyrd.foo/contents/content/toha/tool.yaml?ref=main"
release="repos/$GITHUB_REPOSITORY/releases/tags/"
if [[ $# == 4 && $1 == api && $2 == "$runs"* && $3 == --jq && $4 == '.workflow_runs[].head_sha' ]]; then
  version="${2#"$runs"}"
  if grep -q "^$version - denied$" "$FIXTURE/cd-runs"; then denied; fi
  awk -v version="$version" '$1 == version && $3 == "success" { print $2 }' "$FIXTURE/cd-runs"
elif [[ $# == 4 && $1 == api && $2 == "$site" && $3 == --jq && $4 == .content ]]; then
  [[ -e "$FIXTURE/site" ]] || missing
  if [[ "$(cat "$FIXTURE/site")" == denied ]]; then denied; fi
  base64 < "$FIXTURE/site"
elif [[ $# == 4 && $1 == api && $2 == "$release"* && $3 == --jq && $4 == .draft ]]; then
  grep -qx "${2#"$release"}" "$FIXTURE/releases" || missing
  echo false
else
  echo "unexpected gh call: $*" >&2
  exit 2
fi
"#;

/// The state of a release's CD run.
#[derive(Clone, Copy)]
enum Cd {
    /// Building: no GitHub Release yet.
    Building,
    /// The release job made the GitHub Release; the channel jobs still run.
    Releasing,
    /// A channel job failed after the GitHub Release was made.
    Failed,
    /// Every job succeeded.
    Succeeded,
}

/// A repository with the fixture history, its CD runs, its GitHub Releases
/// and the versions wyrd.foo shows.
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
        fs::write(dir.path().join("cd-runs"), "").unwrap();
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

    /// The current release: 0.5.1 and its docs 0.1.3 are released and published.
    fn released() -> Self {
        let fixture = Fixture::new();
        fixture
            .tag("0.5.1", CURRENT)
            .tag("toha-docs@0.1.3", CURRENT)
            .cd("0.5.1", CURRENT, Cd::Succeeded)
            .site("0.5.1", "0.1.3");
        fixture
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

    fn replace_line(&self, file: &str, key: &str, line: Option<String>) {
        let path = self.dir.path().join(file);
        let mut lines: String = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter(|existing| existing.split(' ').next() != Some(key))
            .map(|existing| format!("{existing}\n"))
            .collect();
        if let Some(line) = line {
            lines.push_str(&format!("{line}\n"));
        }
        fs::write(path, lines).unwrap();
    }

    /// Sets the state of the CD run for release tag `version`, built at `commit`.
    fn cd(&self, version: &str, commit: usize, state: Cd) -> &Self {
        let (conclusion, release) = match state {
            Cd::Building => ("in_progress", false),
            Cd::Releasing => ("in_progress", true),
            Cd::Failed => ("failure", true),
            Cd::Succeeded => ("success", true),
        };
        let sha = &self.commits[commit];
        self.replace_line(
            "cd-runs",
            version,
            Some(format!("{version} {sha} {conclusion}")),
        );
        self.replace_line("releases", version, release.then(|| version.to_owned()));
        self
    }

    /// Makes the CD run list refuse requests for `version`.
    fn cd_denied(&self, version: &str) -> &Self {
        self.replace_line("cd-runs", version, Some(format!("{version} - denied")));
        self
    }

    /// Sets the versions on wyrd.foo's toha page.
    fn site(&self, version: &str, docs_version: &str) -> &Self {
        fs::write(
            self.dir.path().join("site"),
            format!("name: toha\nversion: {version}\ndocs-version: {docs_version}\n"),
        )
        .unwrap();
        self
    }

    fn site_state(&self, state: Option<&str>) -> &Self {
        let path = self.dir.path().join("site");
        match state {
            Some(state) => fs::write(path, state).unwrap(),
            None => fs::remove_file(path).unwrap(),
        }
        self
    }

    /// The versions wyrd.foo shows, if any.
    fn published(&self) -> Option<(String, String)> {
        let site = fs::read_to_string(self.dir.path().join("site")).ok()?;
        let value = |key: &str| {
            site.lines()
                .find_map(|line| line.strip_prefix(key))
                .map(str::to_owned)
        };
        Some((value("version: ")?, value("docs-version: ")?))
    }

    /// The commit and the versions of `docs/user/docs.yml` at a ref.
    fn revision(&self, reference: &str) -> (String, (String, String)) {
        let commit = git(
            &self.repo(),
            &["rev-parse", &format!("{reference}^{{commit}}")],
        );
        let docs = git(
            &self.repo(),
            &["show", &format!("{reference}:docs/user/docs.yml")],
        );
        let value = |key: &str| {
            docs.lines()
                .find_map(|line| line.strip_prefix(key))
                .unwrap()
                .to_owned()
        };
        (
            commit,
            (value("    version: "), value("    docs-version: ")),
        )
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

    /// Runs one whole Publish docs run: the select step, then, when it picks a
    /// ref, the publisher's write of that revision's versions to wyrd.foo.
    /// The workflow's concurrency group runs these one at a time.
    fn run(&self, workflow: &Value, event: &[(&str, &str)]) -> Selection {
        let selection = self.select(workflow, event);
        if let Ok(Some(reference)) = selection.published() {
            self.write(reference);
        }
        selection
    }

    /// The publisher's write: wyrd.foo now shows the versions at `reference`.
    fn write(&self, reference: &str) -> (String, String) {
        let (version, docs_version) = self.revision(reference).1;
        self.site(&version, &docs_version);
        (version, docs_version)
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

    /// The run published nothing, and its summary says why with `needle`.
    fn held(&self, needle: &str) -> Result<(), String> {
        if let Some(refusal) = self.outputs.get("refusal") {
            return Err(format!("expected no refusal, got: {refusal}"));
        }
        if let Some(reference) = self.published()? {
            return Err(format!(
                "expected no publication, got {reference}: {}",
                self.log
            ));
        }
        if !self.summary.contains(needle) {
            return Err(format!(
                "the summary does not say {needle:?}: {}",
                self.summary
            ));
        }
        Ok(())
    }

    /// The run did not publish its own trigger's revision, and its summary
    /// says why with `needle`; it may still publish the newest released one.
    fn held_back(&self, needle: &str) -> Result<(), String> {
        if let Some(refusal) = self.outputs.get("refusal") {
            return Err(format!("expected no refusal, got: {refusal}"));
        }
        self.published()?;
        if !self.summary.contains(needle) {
            return Err(format!(
                "the summary does not say {needle:?}: {}",
                self.summary
            ));
        }
        Ok(())
    }

    /// The select step refused the trigger's own revision with a message
    /// naming `needle`, for the refuse job to fail the run after the publish
    /// job. The step still reconciled, so it may publish another revision.
    fn refused(&self, needle: &str) -> Result<(), String> {
        self.published()?;
        match self.outputs.get("refusal") {
            Some(refusal) if refusal.contains(needle) => Ok(()),
            Some(refusal) => Err(format!("the refusal does not name {needle:?}: {refusal}")),
            None => Err(format!(
                "expected a refusal, got {:?}: {}",
                self.outputs, self.log
            )),
        }
    }

    /// The select step failed with an error naming `needle`, so nothing publishes.
    fn failed(&self, needle: &str) -> Result<(), String> {
        if self.succeeded
            || self
                .outputs
                .get("publish")
                .is_some_and(|value| value == "true")
        {
            return Err(format!(
                "expected a failure, got {:?}: {}",
                self.outputs, self.log
            ));
        }
        if !self.log.contains("::error::") || !self.log.contains(needle) {
            return Err(format!(
                "the failure does not name {needle:?}: {}",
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

fn cd_succeeded(tag: &str) -> [(&'static str, &str); 5] {
    cd_completed(tag, "success", "push", REPOSITORY)
}

fn versions(version: &str, docs_version: &str) -> Option<(String, String)> {
    Some((version.to_owned(), docs_version.to_owned()))
}

fn expect_site(
    fixture: &Fixture,
    want: Option<(String, String)>,
    context: &str,
) -> Result<(), String> {
    let site = fixture.published();
    if site != want {
        return Err(format!(
            "{context}: wyrd.foo shows {site:?}, expected {want:?}"
        ));
    }
    Ok(())
}

/// A mixed release pushes `0.6.0` and `toha-docs@0.2.0` on one commit. The
/// docs-tag run starts while CD builds and while its channel jobs run after
/// the Release exists. Neither publishes, and neither waits for a Release.
/// The successful CD run publishes that commit, once; a late docs-tag run
/// then finds it published.
fn mixed_release(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .cd("0.6.0", MIXED, Cd::Building);
    for state in [Cd::Building, Cd::Releasing] {
        fixture.cd("0.6.0", MIXED, state);
        fixture
            .run(workflow, &push("toha-docs@0.2.0"))
            .held("These docs publish when the CD run for 0.6.0 succeeds")?;
        expect_site(&fixture, versions("0.5.1", "0.1.3"), "an early docs tag")?;
    }

    fixture.cd("0.6.0", MIXED, Cd::Succeeded);
    let cd = fixture.run(workflow, &cd_succeeded("0.6.0"));
    let Some(reference) = cd.published()? else {
        return Err(format!("a successful CD run published nothing: {cd:?}"));
    };
    if fixture.revision(reference) != fixture.revision("toha-docs@0.2.0") {
        return Err(format!(
            "CD published {reference}, not the docs tag's revision: {:?}",
            fixture.revision(reference)
        ));
    }
    expect_site(&fixture, versions("0.6.0", "0.2.0"), "after CD")?;

    fixture
        .run(workflow, &push("toha-docs@0.2.0"))
        .held("wyrd.foo already shows docs 0.2.0 for toha 0.6.0")?;
    expect_site(&fixture, versions("0.6.0", "0.2.0"), "a late docs tag")
}

/// A CD run that fails, is cancelled, was started by hand or ran in another
/// repository releases nothing, so its completion publishes nothing, and the
/// docs tag on its commit waits. A successful re-run publishes the release.
fn failed_cd(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .cd("0.6.0", MIXED, Cd::Failed);
    for (conclusion, event, repository) in [
        ("failure", "push", REPOSITORY),
        ("cancelled", "push", REPOSITORY),
        ("success", "workflow_dispatch", REPOSITORY),
        ("success", "push", "someone/toha"),
    ] {
        fixture
            .run(
                workflow,
                &cd_completed("0.6.0", conclusion, event, repository),
            )
            .held("released nothing")
            .map_err(|error| format!("CD {conclusion} from {event} in {repository}: {error}"))?;
    }
    fixture
        .run(workflow, &push("toha-docs@0.2.0"))
        .held("These docs publish when the CD run for 0.6.0 succeeds")?;
    expect_site(
        &fixture,
        versions("0.5.1", "0.1.3"),
        "after a failed CD run",
    )?;

    fixture.cd("0.6.0", MIXED, Cd::Succeeded);
    let rerun = fixture.run(workflow, &cd_succeeded("0.6.0"));
    if rerun.published()?.is_none() {
        return Err(format!("a successful re-run published nothing: {rerun:?}"));
    }
    expect_site(
        &fixture,
        versions("0.6.0", "0.2.0"),
        "after a successful re-run",
    )
}

/// A docs-only release tags `toha-docs@0.2.1` on a later commit whose docs
/// still name toha 0.6.0. Until a CD run for the `0.6.0` tag's commit has
/// succeeded, the run is refused at once: while CD builds, after it has made the
/// GitHub Release but its channel jobs still run, after it failed, and when
/// only a run for another commit succeeded. Each refused run still
/// reconciles. Once CD succeeds, its own run publishes the docs tag.
fn independent_docs_tag(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY);
    for (state, commit, context) in [
        (Cd::Building, MIXED, "while CD builds"),
        (
            Cd::Releasing,
            MIXED,
            "after the Release, while CD's channel jobs run",
        ),
        (Cd::Failed, MIXED, "after CD failed"),
        (
            Cd::Succeeded,
            CURRENT,
            "after CD succeeded for another commit",
        ),
    ] {
        fixture.cd("0.6.0", commit, state);
        fixture
            .run(workflow, &push("toha-docs@0.2.1"))
            .refused("after the CD run for 0.6.0 succeeds")
            .map_err(|error| format!("{context}: {error}"))?;
        expect_site(&fixture, versions("0.5.1", "0.1.3"), context)?;
    }

    // Once CD for 0.6.0 succeeds, its own run publishes the refused tag,
    // the newest released revision, and a re-run of the tag finds it out.
    fixture.cd("0.6.0", MIXED, Cd::Succeeded);
    let cd = fixture.run(workflow, &cd_succeeded("0.6.0"));
    if cd.published()? != Some("toha-docs@0.2.1") {
        return Err(format!(
            "CD for 0.6.0 did not publish the refused docs tag: {cd:?}"
        ));
    }
    expect_site(&fixture, versions("0.6.0", "0.2.1"), "after CD succeeded")?;
    fixture
        .run(workflow, &push("toha-docs@0.2.1"))
        .held("wyrd.foo already shows docs 0.2.1 for toha 0.6.0")
}

/// Once docs 0.2.1 are published, a delayed or re-run CD completion for
/// 0.6.0 or 0.5.1, and a late run for the older docs tag, publish nothing.
fn stale_publication(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY)
        .cd("0.6.0", MIXED, Cd::Succeeded)
        .site("0.6.0", "0.2.1");
    for (event, context) in [
        (
            cd_succeeded("0.6.0").to_vec(),
            "a delayed CD completion for 0.6.0",
        ),
        (cd_succeeded("0.6.0").to_vec(), "a re-run of CD for 0.6.0"),
        (cd_succeeded("0.5.1").to_vec(), "a re-run of CD for 0.5.1"),
        (
            push("toha-docs@0.2.0").to_vec(),
            "a late run for toha-docs@0.2.0",
        ),
    ] {
        fixture
            .run(workflow, &event)
            .held("wyrd.foo already shows docs 0.2.1 for toha 0.6.0")
            .map_err(|error| format!("{context}: {error}"))?;
        expect_site(&fixture, versions("0.6.0", "0.2.1"), context)?;
    }
    Ok(())
}

/// Publish docs runs for a mixed release and a docs-only release overlap in
/// every order. Run one at a time, as the workflow's concurrency group runs
/// them, the published versions never go back and end at the newest docs. A
/// queued run that a newer one replaced never runs; any one run alone still
/// publishes the newest docs.
fn overlapping_runs(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY)
        .cd("0.6.0", MIXED, Cd::Succeeded);
    let events: [(&str, Vec<(&str, &str)>); 4] = [
        ("CD for 0.6.0", cd_succeeded("0.6.0").to_vec()),
        ("toha-docs@0.2.0", push("toha-docs@0.2.0").to_vec()),
        ("toha-docs@0.2.1", push("toha-docs@0.2.1").to_vec()),
        ("CD re-run for 0.6.0", cd_succeeded("0.6.0").to_vec()),
    ];
    let newest = versions("0.6.0", "0.2.1");
    let key = |site: &Option<(String, String)>| {
        site.as_ref().map(|(version, docs_version)| {
            let parse = |text: &str| -> Vec<u64> {
                text.split('.').map(|part| part.parse().unwrap()).collect()
            };
            (parse(version), parse(docs_version))
        })
    };
    fn permutations(rest: Vec<usize>) -> Vec<Vec<usize>> {
        if rest.is_empty() {
            return vec![vec![]];
        }
        let mut orders = Vec::new();
        for (at, first) in rest.iter().enumerate() {
            let mut others = rest.clone();
            others.remove(at);
            for mut order in permutations(others) {
                order.insert(0, *first);
                orders.push(order);
            }
        }
        orders
    }
    let mut orders = permutations((0..events.len()).collect());
    orders.extend((0..events.len()).map(|index| vec![index]));
    for order in orders {
        fixture.site("0.5.1", "0.1.3");
        let names: Vec<&str> = order.iter().map(|index| events[*index].0).collect();
        for index in &order {
            let before = key(&fixture.published());
            fixture
                .run(workflow, &events[*index].1)
                .published()
                .map_err(|error| format!("{names:?}: {error}"))?;
            if key(&fixture.published()) < before {
                return Err(format!(
                    "{names:?}: {} moved wyrd.foo back to {:?}",
                    events[*index].0,
                    fixture.published()
                ));
            }
        }
        if fixture.published() != newest {
            return Err(format!(
                "{names:?}: wyrd.foo ends at {:?}",
                fixture.published()
            ));
        }
    }
    Ok(())
}

/// A queued run can still be lost: cancelled by hand, or turned away while
/// the queue is full. Here the lost run was the successful CD run for
/// 0.6.0, and each other automatic trigger runs instead: a failed, cancelled,
/// hand-started or foreign CD run, an early docs tag of the unreleased 0.7.0
/// and an independent docs tag of 0.7.0. That run alone must still bring
/// wyrd.foo to the newest released revision, 0.6.0 with docs 0.2.0.
fn replaced_queued_run(workflow: &Value) -> Result<(), String> {
    let replacements: [(&str, Vec<(&str, &str)>); 6] = [
        (
            "a failed CD run for 0.7.0",
            cd_completed("0.7.0", "failure", "push", REPOSITORY).to_vec(),
        ),
        (
            "a cancelled CD run for 0.7.0",
            cd_completed("0.7.0", "cancelled", "push", REPOSITORY).to_vec(),
        ),
        (
            "a hand-started CD run",
            cd_completed("main", "success", "workflow_dispatch", REPOSITORY).to_vec(),
        ),
        (
            "a CD run in another repository",
            cd_completed("0.7.0", "success", "push", "someone/toha").to_vec(),
        ),
        ("an early toha-docs@0.3.0", push("toha-docs@0.3.0").to_vec()),
        (
            "an independent toha-docs@0.3.1",
            push("toha-docs@0.3.1").to_vec(),
        ),
    ];
    let mut failures = Vec::new();
    for (context, event) in replacements {
        let fixture = Fixture::released();
        fixture
            .tag("0.6.0", MIXED)
            .tag("toha-docs@0.2.0", MIXED)
            .cd("0.6.0", MIXED, Cd::Succeeded)
            .tag("0.7.0", NEXT_MIXED)
            .tag("toha-docs@0.3.0", NEXT_MIXED)
            .tag("toha-docs@0.3.1", NEXT_DOCS_ONLY)
            .cd("0.7.0", NEXT_MIXED, Cd::Building);
        let run = fixture.run(workflow, &event);
        if fixture.published() != versions("0.6.0", "0.2.0") {
            failures.push(format!(
                "{context} replaced the queued CD publication of 0.6.0, and wyrd.foo still shows {:?}: {}",
                fixture.published(),
                run.log.trim()
            ));
            continue;
        }
        let own = match context {
            "an early toha-docs@0.3.0" => {
                run.held_back("These docs publish when the CD run for 0.7.0 succeeds")
            }
            "an independent toha-docs@0.3.1" => run.refused("after the CD run for 0.7.0 succeeds"),
            _ => run.held_back("released nothing"),
        };
        if let Err(error) = own {
            failures.push(format!("{context}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// A product release that leaves the docs unchanged publishes its tag: the
/// docs version stays and the toha version moves.
fn product_only_release(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY)
        .cd("0.6.0", MIXED, Cd::Succeeded)
        .site("0.6.0", "0.2.1")
        .tag("0.6.1", PRODUCT_ONLY)
        .cd("0.6.1", PRODUCT_ONLY, Cd::Succeeded);
    let cd = fixture.run(workflow, &cd_succeeded("0.6.1"));
    if cd.published()? != Some("0.6.1") {
        return Err(format!("CD for 0.6.1 did not publish 0.6.1: {cd:?}"));
    }
    expect_site(&fixture, versions("0.6.1", "0.2.1"), "after CD for 0.6.1")
}

/// A docs tag pushed before the release tag of its commit has no released
/// toha version and no release tag on its commit, so it fails rather than
/// publishing the docs of an unreleased version.
fn docs_tag_before_release_tag(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture.tag("toha-docs@0.2.0", MIXED);
    fixture
        .run(workflow, &push("toha-docs@0.2.0"))
        .refused("no successful CD run for release tag 0.6.0")
}

/// A refused lookup is never read as "not released" or "not published";
/// before the first publication, wyrd.foo has no toha page.
fn lookup_errors(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.1", DOCS_ONLY)
        .cd_denied("0.6.0");
    let run = fixture.run(workflow, &push("toha-docs@0.2.1"));
    run.failed("Could not read the CD runs for 0.6.0")?;
    if !run.log.contains("HTTP 403") {
        return Err(format!("the refusal hides the lookup error: {}", run.log));
    }

    fixture
        .cd("0.6.0", MIXED, Cd::Succeeded)
        .site_state(Some("denied"));
    let run = fixture.run(workflow, &push("toha-docs@0.2.1"));
    run.failed("Could not read the published toha docs")?;
    if !run.log.contains("HTTP 403") {
        return Err(format!("the refusal hides the lookup error: {}", run.log));
    }

    fixture.site_state(None);
    let first = fixture.run(workflow, &push("toha-docs@0.2.1"));
    if first.published()? != Some("toha-docs@0.2.1") {
        return Err(format!(
            "the first publication published nothing: {first:?}"
        ));
    }
    Ok(())
}

/// A manual run publishes the tag or commit it names, without checks, even
/// A manual run publishes the tag or commit it names, once, without checks
/// or lookups: whether wyrd.foo shows newer docs or lags the newest
/// released revision, the run's only publication is the named ref.
fn manual_run(workflow: &Value) -> Result<(), String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .cd("0.6.0", MIXED, Cd::Succeeded);
    let commit = fixture.commits[DOCS_ONLY].clone();
    for (site, reference) in [
        (("0.6.0", "0.2.1"), "toha-docs@0.1.3"),
        (("0.6.0", "0.2.1"), "0.5.1"),
        (("0.5.1", "0.1.3"), "main"),
        (("0.5.1", "0.1.3"), commit.as_str()),
    ] {
        fixture.site(site.0, site.1);
        let run = fixture.run(
            workflow,
            &[
                ("EVENT_NAME", "workflow_dispatch"),
                ("DISPATCH_REF", reference),
            ],
        );
        if run.published()? != Some(reference) || !run.gh_calls.is_empty() || run.outputs.len() != 2
        {
            return Err(format!("a manual run for {reference}: {run:?}"));
        }
        expect_site(&fixture, Some(fixture.revision(reference).1), reference)?;
    }
    Ok(())
}

/// The triggers, the concurrency group and the wiring between the select job
/// and the publisher.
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
    // Every run, manual or automatic, waits in one group held from selection
    // through publication, so the wyrd.foo publisher's per-repository queue
    // never holds two toha publications; queue: max keeps up to 100 waiting
    // runs instead of cancelling all but one.
    if workflow["concurrency"]
        != json!({"group": "publish-toha-docs", "cancel-in-progress": false, "queue": "max"})
    {
        return Err(format!(
            "every run must wait in one queue: {}",
            workflow["concurrency"]
        ));
    }

    let jobs: Vec<&String> = workflow["jobs"].as_object().unwrap().keys().collect();
    if jobs != ["publish", "refuse", "select"] {
        return Err(format!("unexpected jobs: {jobs:?}"));
    }
    let select = &workflow["jobs"]["select"];
    if select.get("if").is_some()
        || select["permissions"] != json!({"contents": "read", "actions": "read"})
    {
        return Err("select runs for every trigger and reads contents and CD runs".into());
    }
    if select["outputs"]
        != json!({
            "publish": "${{ steps.select.outputs.publish }}",
            "ref": "${{ steps.select.outputs.ref }}",
            "refusal": "${{ steps.select.outputs.refusal }}",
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
        || checkout["if"] != "github.event_name != 'workflow_dispatch'"
        || checkout["with"] != json!({"fetch-depth": 0, "persist-credentials": false})
    {
        return Err("automatic runs check out every tag; a manual run checks out nothing".into());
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
        || publish["permissions"] != json!({"contents": "read"})
    {
        return Err("publish must run the publisher only when select chose a ref".into());
    }
    let revision = publish["uses"]
        .as_str()
        .and_then(|action| action.strip_prefix(PUBLISHER))
        .unwrap_or_default();
    if revision.len() != 40 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("publish must pin the wyrd.foo publisher to a full commit SHA".into());
    }
    // A manual run's ref and feature settings reach the publisher once, here.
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
    // The refusal fails the run after the publish job, whether it published or not.
    let refuse = &workflow["jobs"]["refuse"];
    if refuse["needs"] != json!(["select", "publish"])
        || refuse["if"] != "${{ !cancelled() && needs.select.outputs.refusal != '' }}"
        || refuse["permissions"] != json!({})
        || refuse["steps"]
            != json!([{
                "name": "Refuse a docs tag of an unreleased version",
                "env": {"REFUSAL": "${{ needs.select.outputs.refusal }}"},
                "run": "echo \"::error::$REFUSAL\"\nexit 1\n",
            }])
    {
        return Err("a refusal must fail the run after the publish job".into());
    }
    Ok(())
}

// The two queues a publication passes through, as GitHub documents them.
// A concurrency group runs one holder at a time. With the default
// `queue: single` it keeps one pending entry, which a new entry cancels; with
// `queue: max` it keeps up to 100 pending entries and starts them first in,
// first out, and cancels any entry that arrives while 100 wait. Publish docs'
// own group, as the workflow names it, holds a whole run. The wyrd.foo
// publisher's group, `publish-docs-${{ github.repository }}` with the default
// queue in the pinned reusable workflow, holds each publish job; the called
// workflow inherits the caller's repository, so every toha publish job shares
// it.

const GITHUB_MAX_PENDING: usize = 100;

struct Group {
    capacity: usize,
    holder: Option<usize>,
    pending: std::collections::VecDeque<usize>,
}

impl Group {
    fn new(capacity: usize) -> Self {
        Group {
            capacity,
            holder: None,
            pending: Default::default(),
        }
    }

    /// Whether `entry` holds the group now, and the entry the request
    /// cancelled: the old pending entry of a single queue, or `entry` itself
    /// when a full queue turns it away.
    fn request(&mut self, entry: usize) -> (bool, Option<usize>) {
        if self.holder.is_none() {
            self.holder = Some(entry);
            return (true, None);
        }
        if self.capacity == 1 {
            let cancelled = self.pending.pop_front();
            self.pending.push_back(entry);
            return (false, cancelled);
        }
        if self.pending.len() == self.capacity {
            return (false, Some(entry));
        }
        self.pending.push_back(entry);
        (false, None)
    }

    /// Releases the group; the first pending entry, if any, holds it next.
    fn release(&mut self) -> Option<usize> {
        self.holder = self.pending.pop_front();
        self.holder
    }
}

/// A trigger in a queue scenario: when it arrives, what it is, how long its
/// publish job holds the publisher, and the CD run that succeeded just before it.
#[derive(Clone)]
struct Arrival {
    at: u32,
    name: String,
    event: Vec<(&'static str, String)>,
    publish_ticks: u32,
    before: Option<(&'static str, usize)>,
}

impl Arrival {
    fn manual(&self) -> bool {
        self.event[0].1 == "workflow_dispatch"
    }
}

fn manual_arrival(at: u32, name: &str, reference: &str, publish_ticks: u32) -> Arrival {
    Arrival {
        at,
        name: name.into(),
        event: vec![
            ("EVENT_NAME", "workflow_dispatch".into()),
            ("DISPATCH_REF", reference.into()),
        ],
        publish_ticks,
        before: None,
    }
}

fn cd_arrival(at: u32, name: &str, tag: &'static str, conclusion: &str, commit: usize) -> Arrival {
    Arrival {
        at,
        name: name.into(),
        event: cd_completed(tag, conclusion, "push", REPOSITORY)
            .iter()
            .map(|(key, value)| (*key, (*value).to_owned()))
            .collect(),
        publish_ticks: 1,
        before: (conclusion == "success").then_some((tag, commit)),
    }
}

fn docs_tag_arrival(at: u32, tag: &str) -> Arrival {
    Arrival {
        at,
        name: tag.into(),
        event: vec![("EVENT_NAME", "push".into()), ("DOCS_TAG", tag.into())],
        publish_ticks: 1,
        before: None,
    }
}

#[derive(Debug)]
struct Write {
    run: String,
    manual: bool,
    reference: String,
    before: Option<(String, String)>,
    after: (String, String),
}

#[derive(Debug, Default)]
struct Queues {
    writes: Vec<Write>,
    /// Runs cancelled waiting for Publish docs' own group.
    cancelled_runs: Vec<String>,
    /// Publish jobs cancelled waiting for the publisher's group.
    cancelled_publications: Vec<String>,
}

fn version_key(versions: &(String, String)) -> (Vec<u64>, Vec<u64>) {
    let parse =
        |text: &str| -> Vec<u64> { text.split('.').map(|part| part.parse().unwrap()).collect() };
    (parse(&versions.0), parse(&versions.1))
}

/// Publish docs' own group for a run and how many runs it keeps waiting.
fn outer_group(workflow: &Value, manual: bool, run: usize) -> Option<(String, usize)> {
    let concurrency = &workflow["concurrency"];
    let capacity = match &concurrency["queue"] {
        Value::Null => 1,
        Value::String(queue) if queue == "single" => 1,
        Value::String(queue) if queue == "max" => GITHUB_MAX_PENDING,
        other => panic!("unmodelled queue: {other}"),
    };
    let group = match &concurrency["group"] {
        Value::Null => return None,
        Value::String(group) if !group.contains("${{") => group.clone(),
        Value::String(group)
            if group.contains("format('publish-toha-docs-{0}', github.run_id)") =>
        {
            if manual {
                format!("publish-toha-docs-{run}")
            } else {
                "publish-toha-docs".into()
            }
        }
        other => panic!("unmodelled concurrency group: {other}"),
    };
    Some((group, capacity))
}

enum Phase {
    Queued,
    Select,
    Publish {
        reference: Option<String>,
        remaining: Option<u32>,
    },
    Done,
}

/// Runs the arrivals through both queues, one tick at a time, with the
/// workflow's own select step choosing what each run publishes.
fn queues(workflow: &Value, fixture: &Fixture, arrivals: &[Arrival]) -> Queues {
    const PUBLISHER_GROUP: &str = "publish-docs-wyrd-company/toha";
    const WAITING: u32 = u32::MAX;
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    groups.insert(PUBLISHER_GROUP.into(), Group::new(1));
    let mut phases: Vec<Option<Phase>> = arrivals.iter().map(|_| None).collect();
    let mut result = Queues::default();
    let mut finished = 0;
    let release_outer =
        |groups: &mut BTreeMap<String, Group>, phases: &mut Vec<Option<Phase>>, run: usize| {
            if let Some((group, _)) = outer_group(workflow, arrivals[run].manual(), run)
                && let Some(next) = groups.get_mut(&group).unwrap().release()
            {
                phases[next] = Some(Phase::Select);
            }
        };
    for tick in 0..5000 {
        for (run, arrival) in arrivals.iter().enumerate() {
            if arrival.at != tick {
                continue;
            }
            if let Some((tag, commit)) = arrival.before {
                fixture.cd(tag, commit, Cd::Succeeded);
            }
            phases[run] = Some(match outer_group(workflow, arrival.manual(), run) {
                None => Phase::Select,
                Some((group, capacity)) => {
                    let (holds, cancelled) = groups
                        .entry(group)
                        .or_insert_with(|| Group::new(capacity))
                        .request(run);
                    if let Some(cancelled) = cancelled {
                        result.cancelled_runs.push(arrivals[cancelled].name.clone());
                        phases[cancelled] = Some(Phase::Done);
                        finished += 1;
                    }
                    if cancelled == Some(run) {
                        Phase::Done
                    } else if holds {
                        Phase::Select
                    } else {
                        Phase::Queued
                    }
                }
            });
        }
        for run in 0..arrivals.len() {
            let arrival = &arrivals[run];
            match phases[run].take() {
                Some(Phase::Select) => {
                    let event: Vec<(&str, &str)> = arrival
                        .event
                        .iter()
                        .map(|(key, value)| (*key, value.as_str()))
                        .collect();
                    let selection = fixture.select(workflow, &event);
                    let reference = selection.published().ok().flatten().map(str::to_owned);
                    phases[run] = Some(Phase::Publish {
                        reference,
                        remaining: None,
                    });
                }
                Some(Phase::Publish {
                    reference: None, ..
                }) => {
                    phases[run] = Some(Phase::Done);
                    finished += 1;
                    release_outer(&mut groups, &mut phases, run);
                }
                Some(Phase::Publish {
                    reference: Some(reference),
                    remaining: None,
                }) => {
                    let (holds, cancelled) = groups.get_mut(PUBLISHER_GROUP).unwrap().request(run);
                    if let Some(cancelled) = cancelled {
                        result
                            .cancelled_publications
                            .push(format!("{}: its publish job", arrivals[cancelled].name));
                        phases[cancelled] = Some(Phase::Done);
                        finished += 1;
                        release_outer(&mut groups, &mut phases, cancelled);
                    }
                    let remaining = if holds {
                        arrival.publish_ticks
                    } else {
                        WAITING
                    };
                    phases[run] = Some(Phase::Publish {
                        reference: Some(reference),
                        remaining: Some(remaining),
                    });
                }
                Some(Phase::Publish {
                    reference: Some(reference),
                    remaining: Some(1),
                }) => {
                    let before = fixture.published();
                    let after = fixture.write(&reference);
                    result.writes.push(Write {
                        run: arrival.name.clone(),
                        manual: arrival.manual(),
                        reference,
                        before,
                        after,
                    });
                    if let Some(next) = groups.get_mut(PUBLISHER_GROUP).unwrap().release()
                        && let Some(Phase::Publish { reference, .. }) = phases[next].take()
                    {
                        phases[next] = Some(Phase::Publish {
                            reference,
                            remaining: Some(arrivals[next].publish_ticks),
                        });
                    }
                    phases[run] = Some(Phase::Done);
                    finished += 1;
                    release_outer(&mut groups, &mut phases, run);
                }
                Some(Phase::Publish {
                    reference,
                    remaining: Some(remaining),
                }) => {
                    let remaining = if remaining == WAITING {
                        WAITING
                    } else {
                        remaining - 1
                    };
                    phases[run] = Some(Phase::Publish {
                        reference,
                        remaining: Some(remaining),
                    });
                }
                other => phases[run] = other,
            }
        }
        if finished == arrivals.len() {
            return result;
        }
    }
    panic!("the queue scenario did not finish: {result:?}");
}

/// Runs the arrivals one at a time, in arrival order, each alone.
fn one_at_a_time(
    workflow: &Value,
    fixture: &Fixture,
    arrivals: &[Arrival],
) -> Vec<(String, String)> {
    let mut order: Vec<&Arrival> = arrivals.iter().collect();
    order.sort_by_key(|arrival| arrival.at);
    let mut writes = Vec::new();
    for arrival in order {
        if let Some((tag, commit)) = arrival.before {
            fixture.cd(tag, commit, Cd::Succeeded);
        }
        let event: Vec<(&str, &str)> = arrival
            .event
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        if let Ok(Some(reference)) = fixture.run(workflow, &event).published() {
            writes.push((arrival.name.clone(), reference.to_owned()));
        }
    }
    writes
}

impl Queues {
    /// Neither queue cancelled anything.
    fn nothing_cancelled(&self) -> Result<(), String> {
        if self.cancelled_runs.is_empty() && self.cancelled_publications.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "cancelled runs {:?} and publish jobs {:?}: {self:?}",
                self.cancelled_runs, self.cancelled_publications
            ))
        }
    }

    /// No automatic write moved wyrd.foo back.
    fn no_stale_automatic_write(&self) -> Result<(), String> {
        for write in self.writes.iter().filter(|write| !write.manual) {
            if write
                .before
                .as_ref()
                .is_some_and(|before| version_key(&write.after) < version_key(before))
            {
                return Err(format!(
                    "{} wrote {} over newer docs {:?}: {self:?}",
                    write.run, write.reference, write.before
                ));
            }
        }
        Ok(())
    }

    /// `run` wrote `versions`.
    fn wrote(&self, run: &str, versions: Option<(String, String)>) -> Result<(), String> {
        if self
            .writes
            .iter()
            .any(|write| write.run == run && Some(&write.after) == versions.as_ref())
        {
            Ok(())
        } else {
            Err(format!("{run} did not write {versions:?}: {self:?}"))
        }
    }

    /// Each manual run wrote exactly once, the ref it named.
    fn manual_runs_wrote_once(&self, arrivals: &[Arrival]) -> Result<(), String> {
        for arrival in arrivals.iter().filter(|arrival| arrival.manual()) {
            let writes: Vec<&Write> = self
                .writes
                .iter()
                .filter(|write| write.run == arrival.name)
                .collect();
            if writes.len() != 1 || writes[0].reference != arrival.event[1].1 {
                return Err(format!(
                    "{} wrote {writes:?}, not its ref once: {self:?}",
                    arrival.name
                ));
            }
        }
        Ok(())
    }
}

/// The review's first overlap: a manual publication of 0.5.1 holds the
/// publisher, CD for 0.6.0 succeeds and queues, and a second manual run of
/// 0.5.1 arrives. Each run waits its turn: the CD run publishes 0.6.0, and
/// each manual run publishes its ref once.
fn manual_then_cd_then_manual(workflow: &Value) -> Result<Queues, String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .cd("0.6.0", MIXED, Cd::Building);
    let arrivals = [
        manual_arrival(0, "manual 0.5.1", "0.5.1", 4),
        cd_arrival(1, "CD for 0.6.0", "0.6.0", "success", MIXED),
        manual_arrival(2, "manual 0.5.1 again", "0.5.1", 1),
    ];
    let queues = queues(workflow, &fixture, &arrivals);
    queues.nothing_cancelled()?;
    queues.wrote("CD for 0.6.0", versions("0.6.0", "0.2.0"))?;
    queues.manual_runs_wrote_once(&arrivals)?;
    queues.no_stale_automatic_write()?;
    Ok(queues)
}

/// The review's second overlap: a manual run publishes a commit with docs
/// 0.2.1, newer than any release, and CD for 0.6.0 (docs 0.2.0) completes at
/// the same time. In either dispatch order the automatic run never writes
/// 0.2.0 over 0.2.1, and wyrd.foo ends at the manual commit.
fn manual_commit_and_cd(workflow: &Value) -> Result<Queues, String> {
    let mut last = None;
    for manual_first in [true, false] {
        let fixture = Fixture::released();
        fixture
            .tag("0.6.0", MIXED)
            .tag("toha-docs@0.2.0", MIXED)
            .cd("0.6.0", MIXED, Cd::Building);
        let commit = fixture.commits[DOCS_ONLY].clone();
        let manual = manual_arrival(0, "manual commit with docs 0.2.1", &commit, 3);
        let cd = cd_arrival(0, "CD for 0.6.0", "0.6.0", "success", MIXED);
        let arrivals = if manual_first {
            [manual, cd]
        } else {
            [cd, manual]
        };
        let queues = queues(workflow, &fixture, &arrivals);
        let order = if manual_first {
            "manual first"
        } else {
            "CD first"
        };
        queues
            .nothing_cancelled()
            .map_err(|error| format!("{order}: {error}"))?;
        queues
            .no_stale_automatic_write()
            .map_err(|error| format!("{order}: {error}"))?;
        queues
            .manual_runs_wrote_once(&arrivals)
            .map_err(|error| format!("{order}: {error}"))?;
        expect_site(&fixture, versions("0.6.0", "0.2.1"), order)?;
        last = Some(queues);
    }
    Ok(last.unwrap())
}

/// A manual run waiting behind a running publication stays queued when a
/// third run arrives, and then publishes its ref once.
fn queued_manual_run_kept(workflow: &Value) -> Result<Queues, String> {
    let fixture = Fixture::released();
    fixture
        .tag("0.6.0", MIXED)
        .tag("toha-docs@0.2.0", MIXED)
        .cd("0.6.0", MIXED, Cd::Building);
    let mut cd = cd_arrival(0, "CD for 0.6.0", "0.6.0", "success", MIXED);
    cd.publish_ticks = 3;
    let arrivals = [
        cd,
        manual_arrival(1, "manual feature of 0.6.0", "0.6.0", 1),
        cd_arrival(2, "a failed CD run", "0.7.0", "failure", NEXT_MIXED),
    ];
    let queues = queues(workflow, &fixture, &arrivals);
    queues.nothing_cancelled()?;
    queues.manual_runs_wrote_once(&arrivals)?;
    queues.wrote("CD for 0.6.0", versions("0.6.0", "0.2.0"))?;
    Ok(queues)
}

/// The queue's capacity: while one run publishes, 100 more wait, and the
/// next one is cancelled. The 100 waiting runs each publish once.
fn beyond_queue_capacity(workflow: &Value) -> Result<Queues, String> {
    let fixture = Fixture::released();
    let mut arrivals = vec![manual_arrival(0, "manual 0", "0.5.1", 3)];
    for index in 1..=GITHUB_MAX_PENDING + 1 {
        arrivals.push(manual_arrival(1, &format!("manual {index}"), "0.5.1", 1));
    }
    let queues = queues(workflow, &fixture, &arrivals);
    let beyond = format!("manual {}", GITHUB_MAX_PENDING + 1);
    if queues.cancelled_runs != [beyond.clone()] || !queues.cancelled_publications.is_empty() {
        return Err(format!(
            "expected only {beyond} to be cancelled: {:?}",
            queues.cancelled_runs
        ));
    }
    queues.manual_runs_wrote_once(&arrivals[..=GITHUB_MAX_PENDING])?;
    Ok(queues)
}

/// Four triggers arrive one tick apart in every order: CD for 0.6.0, the
/// docs-only tag toha-docs@0.2.1, a manual run of 0.5.1 that holds the
/// publisher for three ticks, and a second manual run of 0.5.1. Both queues
/// cancel nothing, runs write in arrival order and end where running each
/// trigger alone in that order ends, no automatic write goes back, each
/// manual run writes once, and the newest released docs, 0.6.0 with 0.2.1,
/// are written.
fn every_arrival_order(workflow: &Value) -> Result<(), String> {
    fn permutations(rest: Vec<usize>) -> Vec<Vec<usize>> {
        if rest.is_empty() {
            return vec![vec![]];
        }
        let mut orders = Vec::new();
        for (at, first) in rest.iter().enumerate() {
            let mut others = rest.clone();
            others.remove(at);
            for mut order in permutations(others) {
                order.insert(0, *first);
                orders.push(order);
            }
        }
        orders
    }
    let history = || {
        let fixture = Fixture::released();
        fixture
            .tag("0.6.0", MIXED)
            .tag("toha-docs@0.2.0", MIXED)
            .tag("toha-docs@0.2.1", DOCS_ONLY)
            .cd("0.6.0", MIXED, Cd::Building);
        fixture
    };
    for order in permutations(vec![0, 1, 2, 3]) {
        let mut arrivals = vec![
            cd_arrival(0, "CD for 0.6.0", "0.6.0", "success", MIXED),
            docs_tag_arrival(0, "toha-docs@0.2.1"),
            manual_arrival(0, "manual 0.5.1", "0.5.1", 3),
            manual_arrival(0, "manual 0.5.1 again", "0.5.1", 1),
        ];
        for (tick, index) in order.iter().enumerate() {
            arrivals[*index].at = tick as u32;
        }
        let names: Vec<&str> = order
            .iter()
            .map(|index| arrivals[*index].name.as_str())
            .collect();
        let fixture = history();
        let queues = queues(workflow, &fixture, &arrivals);
        let context = |error: String| format!("{names:?}: {error}");
        queues.nothing_cancelled().map_err(context)?;
        queues.no_stale_automatic_write().map_err(context)?;
        queues.manual_runs_wrote_once(&arrivals).map_err(context)?;
        if !queues
            .writes
            .iter()
            .any(|write| write.after == ("0.6.0".into(), "0.2.1".into()))
        {
            return Err(context(format!(
                "nothing wrote docs 0.2.1 for 0.6.0: {queues:?}"
            )));
        }
        // Runs write in the order they arrived, and the docs end where running
        // each trigger alone in arrival order leaves them. A queued run selects
        // when its turn comes, so it may publish more than it would have on
        // arrival, never less.
        let arrived: Vec<&str> = order
            .iter()
            .map(|index| arrivals[*index].name.as_str())
            .collect();
        let writers: Vec<&str> = queues
            .writes
            .iter()
            .map(|write| write.run.as_str())
            .collect();
        if !writers.windows(2).all(|pair| {
            arrived.iter().position(|name| *name == pair[0])
                <= arrived.iter().position(|name| *name == pair[1])
        }) {
            return Err(context(format!(
                "runs wrote out of arrival order: {writers:?}"
            )));
        }
        let queued_end = fixture.published();
        let alone = history();
        one_at_a_time(workflow, &alone, &arrivals);
        if queued_end != alone.published() {
            return Err(context(format!(
                "queued runs end at {queued_end:?}, one at a time at {:?}",
                alone.published()
            )));
        }
    }
    Ok(())
}

#[test]
fn a_manual_run_never_displaces_a_queued_automatic_publication() {
    manual_then_cd_then_manual(&workflow()).unwrap();
}

#[test]
fn an_automatic_selection_never_writes_after_newer_manual_docs() {
    manual_commit_and_cd(&workflow()).unwrap();
}

#[test]
fn a_queued_manual_run_stays_queued_and_publishes_once() {
    queued_manual_run_kept(&workflow()).unwrap();
}

#[test]
fn a_run_beyond_the_queue_capacity_is_cancelled() {
    beyond_queue_capacity(&workflow()).unwrap();
}

#[test]
fn every_arrival_order_runs_one_at_a_time_and_keeps_the_newest_docs() {
    every_arrival_order(&workflow()).unwrap();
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
fn an_independent_docs_tag_waits_for_a_successful_cd_run_of_its_release() {
    independent_docs_tag(&workflow()).unwrap();
}

#[test]
fn a_delayed_or_rerun_cd_publication_never_replaces_newer_docs() {
    stale_publication(&workflow()).unwrap();
}

#[test]
fn overlapping_runs_in_any_order_end_at_the_newest_docs() {
    overlapping_runs(&workflow()).unwrap();
}

#[test]
fn a_run_that_replaces_a_queued_publication_publishes_it() {
    replaced_queued_run(&workflow()).unwrap();
}

#[test]
fn a_product_release_without_docs_changes_publishes_its_tag() {
    product_only_release(&workflow()).unwrap();
}

#[test]
fn a_docs_tag_pushed_before_its_release_tag_fails() {
    docs_tag_before_release_tag(&workflow()).unwrap();
}

#[test]
fn a_lookup_error_is_neither_unreleased_nor_unpublished() {
    lookup_errors(&workflow()).unwrap();
}

#[test]
fn a_manual_run_publishes_the_named_ref() {
    manual_run(&workflow()).unwrap();
}

/// actionlint 1.7.12 does not know `queue`; the repository ignores exactly
/// that diagnostic, for exactly the Publish docs workflow.
fn actionlint_exception(config: &Value) -> Result<(), String> {
    if *config
        != json!({"paths": {".github/workflows/publish-docs.yml": {"ignore": [
            "^unexpected key \"queue\" for \"concurrency\" section\\. expected one of \"cancel-in-progress\", \"group\"$"
        ]}}})
    {
        return Err(format!("unexpected actionlint exception: {config}"));
    }
    Ok(())
}

#[test]
fn actionlint_ignores_only_the_queue_diagnostic_in_publish_docs() {
    let config: Value = serde_norway::from_str(include_str!("../.github/actionlint.yaml")).unwrap();
    actionlint_exception(&config).unwrap();
    let mut wider = config.clone();
    wider["paths"] =
        json!({".github/workflows/*.yml": config["paths"][".github/workflows/publish-docs.yml"]});
    assert!(actionlint_exception(&wider).is_err());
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

    // Without the same-commit rule, an early docs tag of a mixed release is refused.
    let no_deferral = mutate(
        &workflow,
        r#"elif [[ "$(git rev-parse -q --verify "refs/tags/$version^{commit}" || true)" == "$docs_commit" ]]; then"#,
        "elif false; then",
    );
    refused(mixed_release(&no_deferral), "expected no refusal");

    // Without the conclusion, event or repository check, a CD run that
    // released nothing reaches the newest-release selection.
    for check in [
        r#""$RUN_CONCLUSION" == success && "#,
        r#""$RUN_EVENT" == push &&"#,
    ] {
        refused(failed_cd(&mutate(&workflow, check, "")), "released nothing");
    }
    let any_repository = mutate(
        &workflow,
        r#""$RUN_REPOSITORY" == "$GITHUB_REPOSITORY""#,
        "true",
    );
    refused(failed_cd(&any_repository), "someone/toha");

    // A CD run that has not succeeded for the release tag's commit does not
    // release it: not one still running, not a failed one, not one for
    // another commit.
    let any_run = mutate(
        &workflow,
        r#"grep -qx "$commit" "$RUNNER_TEMP/cd-runs""#,
        "true",
    );
    refused(independent_docs_tag(&any_run), "while CD builds");
    let any_commit = mutate(
        &workflow,
        r#"grep -qx "$commit" "$RUNNER_TEMP/cd-runs""#,
        r#"grep -q . "$RUNNER_TEMP/cd-runs""#,
    );
    refused(independent_docs_tag(&any_commit), "for another commit");

    // Without the comparison with wyrd.foo, a delayed CD run republishes.
    let no_comparison = mutate(
        &workflow,
        r#"if [[ -n "$site_version" ]] &&"#,
        "if false &&",
    );
    refused(stale_publication(&no_comparison), "expected no publication");

    // Publishing the trigger's own revision lets a delayed CD run write older docs.
    let own_revision = mutate(
        &workflow,
        r#"publish_newest "The CD run for release tag $RUN_TAG succeeded.""#,
        r#"publish "$RUN_TAG" "mutated""#,
    );
    refused(stale_publication(&own_revision), "a delayed CD completion");
    refused(overlapping_runs(&own_revision), "moved wyrd.foo back");

    // Picking the oldest released revision publishes stale docs.
    let oldest = mutate(
        &workflow,
        "sort -k1,1Vr -k2,2Vr -k3,3",
        "sort -k1,1V -k2,2V -k3,3",
    );
    refused(product_only_release(&oldest), "did not publish 0.6.1");

    // A refused read of wyrd.foo must not read as "nothing published".
    let errors_as_missing = mutate(
        &workflow,
        r#"elif ! grep -q 'HTTP 404' "$RUNNER_TEMP/site-lookup"; then"#,
        "elif false; then",
    );
    refused(lookup_errors(&errors_as_missing), "expected a failure");

    // A run that holds or refuses without reconciling loses the queued
    // publication it replaced.
    let failed_cd_holds = mutate(
        &workflow,
        r#"publish_newest "The CD run (event $RUN_EVENT, conclusion $RUN_CONCLUSION) released nothing.""#,
        r#"hold "the CD run released nothing.""#,
    );
    refused(
        replaced_queued_run(&failed_cd_holds),
        "a failed CD run for 0.7.0 replaced",
    );
    let early_tag_holds = mutate(
        &workflow,
        r#"publish_newest "$DOCS_TAG is on the commit of release tag $version." \"#,
        r#"hold "$DOCS_TAG is on the commit of release tag $version." \"#,
    );
    refused(
        replaced_queued_run(&early_tag_holds),
        "an early toha-docs@0.3.0 replaced",
    );
    let refusal_only = mutate(
        &workflow,
        r#"publish_newest "Meanwhile this run keeps wyrd.foo at the newest released revision.""#,
        ":",
    );
    refused(
        replaced_queued_run(&refusal_only),
        "an independent toha-docs@0.3.1 replaced",
    );

    // Without queue: max, GitHub keeps one waiting run: a third run cancels
    // a queued manual run, and a manual run cancels a queued CD publication.
    let mut single = workflow.clone();
    single["concurrency"]
        .as_object_mut()
        .unwrap()
        .remove("queue");
    refused(wiring(&single), "every run must wait in one queue");
    refused(
        queued_manual_run_kept(&single).map(|_| ()),
        "cancelled runs [\"manual feature of 0.6.0\"]",
    );
    refused(
        manual_then_cd_then_manual(&single).map(|_| ()),
        "CD for 0.6.0",
    );
    refused(
        beyond_queue_capacity(&single).map(|_| ()),
        "expected only manual 101",
    );

    // Without the group, or with manual runs in a group of their own, manual
    // and automatic publish jobs meet in the publisher's single queue.
    let mut unserialized = workflow.clone();
    unserialized.as_object_mut().unwrap().remove("concurrency");
    let mut manual_apart = workflow.clone();
    manual_apart["concurrency"]["group"] = json!(
        "${{ github.event_name == 'workflow_dispatch' && format('publish-toha-docs-{0}', github.run_id) || 'publish-toha-docs' }}"
    );
    for apart in [&unserialized, &manual_apart] {
        refused(wiring(apart), "every run must wait in one queue");
        refused(
            manual_then_cd_then_manual(apart).map(|_| ()),
            "publish jobs [\"CD for 0.6.0: its publish job\"]",
        );
        refused(
            manual_commit_and_cd(apart).map(|_| ()),
            "CD for 0.6.0 wrote 0.6.0 over newer docs",
        );
    }

    // Without the freshness check against wyrd.foo, a queued CD run writes
    // older docs after a newer manual publication.
    let no_freshness = mutate(
        &workflow,
        r#"if [[ -n "$site_version" ]] &&"#,
        "if false &&",
    );
    refused(
        manual_commit_and_cd(&no_freshness).map(|_| ()),
        "CD for 0.6.0 wrote 0.6.0 over newer docs",
    );

    // A manual run's ref and feature settings must reach the publisher.
    let mut unfeatured = workflow.clone();
    unfeatured["jobs"]["publish"]["with"]
        .as_object_mut()
        .unwrap()
        .remove("feature");
    refused(wiring(&unfeatured), "publish must take the selected ref");

    // A refuse job that needs the publish job to succeed loses the refusal
    // whenever nothing was published.
    let mut refusal_after_success = workflow.clone();
    refusal_after_success["jobs"]["refuse"]["if"] = json!("needs.select.outputs.refusal != ''");
    refused(
        wiring(&refusal_after_success),
        "a refusal must fail the run",
    );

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

    let mut floating_publisher = workflow.clone();
    floating_publisher["jobs"]["publish"]["uses"] = json!(format!("{PUBLISHER}v2"));
    refused(wiring(&floating_publisher), "full commit SHA");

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
