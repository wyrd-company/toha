// ---
// relationships:
//   validates: architecture
//   references: publish-docs
// ---
//! Test the release hook's selection and the docs intent check without publishing.
#![cfg(target_os = "linux")]

use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::TempDir;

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

fn select(version: &str, docs_version: &str, released: bool, site: &str) -> (bool, bool, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("docs/user")).unwrap();
    fs::write(
        root.join("docs/user/docs.yml"),
        docs_yml(version, docs_version),
    )
    .unwrap();
    let gh = root.join("gh");
    fs::write(
        &gh,
        r#"#!/bin/bash
set -euo pipefail
case "$1" in
  release) [[ "$2" == view && "$3" == "$VERSION" ]]; echo "$DRAFT" ;;
  api)
    [[ "$2" == 'repos/wyrd-company/wyrd.foo/contents/content/toha/tool.yaml?ref=main' ]]
    case "$SITE" in
      missing) echo 'HTTP 404' >&2; exit 1 ;;
      error) echo 'HTTP 403' >&2; exit 1 ;;
      *) printf '%s\n' "$SITE" | base64 ;;
    esac
    ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    let output_path = root.join("output");
    let output = Command::new("bash")
        .args(["-c", include_str!("../scripts/release/select-docs.sh")])
        .current_dir(root)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .env("GITHUB_OUTPUT", &output_path)
        .env("GITHUB_REPOSITORY", "wyrd-company/toha")
        .env("VERSION", version)
        .env("DRAFT", if released { "false" } else { "true" })
        .env("SITE", site)
        .output()
        .unwrap();
    (
        output.status.success(),
        fs::read_to_string(output_path).unwrap_or_default() == "publish=true\n",
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[test]
fn release_docs_publish_new_versions_and_skip_equal_or_older_retries() {
    let current = "version: 0.6.1\ndocs-version: 0.1.4";
    for (version, docs_version, publish) in [
        ("0.6.2", "0.1.4", true),
        ("0.6.1", "0.1.5", true),
        ("0.6.1", "0.1.4", false),
        ("0.6.1", "0.1.3", false),
        ("0.6.0", "0.1.5", false),
    ] {
        let (success, selected, log) = select(version, docs_version, true, current);
        assert!(success, "{log}");
        assert_eq!(selected, publish, "{version}, {docs_version}");
    }
}

#[test]
fn release_docs_need_public_product_assets_and_a_valid_site_lookup() {
    let (success, selected, log) = select("0.6.1", "0.1.4", false, "missing");
    assert!(!success && !selected, "{log}");
    assert!(log.contains("must have a public GitHub Release"), "{log}");

    let (success, selected, log) = select("0.6.1", "0.1.4", true, "missing");
    assert!(success && selected, "{log}");
    let (success, selected, log) = select("0.6.1", "0.1.4", true, "error");
    assert!(!success && !selected, "{log}");
    assert!(log.contains("HTTP 403"), "{log}");
}

#[test]
fn docs_hooks_publish_their_unit_tag_through_the_pinned_workflow() {
    let docs: Value =
        serde_norway::from_str(include_str!("../.github/workflows/publish-docs.yml")).unwrap();
    let release: Value =
        serde_norway::from_str(include_str!("../.github/workflows/release.yml")).unwrap();
    assert!(docs["on"].get("workflow_call").is_some());
    assert!(docs["on"].get("workflow_dispatch").is_some());
    assert_eq!(docs["on"].as_object().unwrap().len(), 2);
    assert_eq!(docs["concurrency"]["queue"], "max");
    assert_eq!(release["name"], "Release");
    assert_eq!(docs["jobs"]["select"]["if"], "github.workflow == 'Release'");
    assert_eq!(docs["jobs"]["publish"]["with"]["ref"], "${{ inputs.ref }}");
    let pinned = docs["jobs"]["publish"]["uses"]
        .as_str()
        .unwrap()
        .strip_prefix("wyrd-company/wyrd.foo/.github/workflows/publish-docs.yml@")
        .unwrap();
    assert_eq!(pinned.len(), 40);
    assert!(pinned.bytes().all(|byte| byte.is_ascii_hexdigit()));
    for (hook, unit) in [("hook-product-page", "toha"), ("hook-docs", "toha-docs")] {
        assert_eq!(
            release["jobs"][hook]["uses"],
            "./.github/workflows/publish-docs.yml"
        );
        assert_eq!(
            release["jobs"][hook]["with"]["ref"],
            format!("${{{{ fromJSON(needs.claim.outputs.tags)['{unit}'] }}}}")
        );
    }
}
