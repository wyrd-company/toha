---
relationships:
  implements: architecture
---

# Contributing to Toha

Open an issue to report a defect or propose a change. State the observed
behavior, expected behavior, and a small reproduction. For a pull request,
link the issue when one exists and explain the user-visible change and how you
tested it.

Use Rust stable (minimum supported version 1.88) and [Task](https://taskfile.dev).
Install `actionlint` for GitHub workflow validation, `ryl` for YAML validation,
and Intentional 0.4.1 for the `contract-2` release configuration and intents.
Install `vhs` when editing the terminal demo.

actionlint 1.7.12 does not know the `queue` key of a workflow's `concurrency` section, which GitHub documents. [`.github/actionlint.yaml`](.github/actionlint.yaml) ignores exactly that diagnostic for `.github/workflows/publish-docs.yml`; remove the entry once the actionlint that CI installs accepts the key.

Linux release builds require `cargo-zigbuild` 0.25.1 and Zig 0.17.1. Install `cargo-zigbuild` with `cargo install --locked cargo-zigbuild --version 0.25.1` and put the Zig executable on `PATH`. The CD workflow installs Zig from [`scripts/release/zig-requirements.txt`](scripts/release/zig-requirements.txt) in a Python virtual environment with wheel hash verification.

```sh
task build
task test
task ci
```

Tests use templates and answers under `tests/fixtures/`. Add or update a fixture
when behavior changes, and run `task ci` before sending a pull request.

A user-visible change carries one Change Intent in `.intentional/intents/`.
Create it with `intentional add --release-unit toha:minor --message "..."` or
use the bump that fits the change. Run `intentional status` and
`intentional check`. Do not apply an intent in a feature pull request; applying
it is a release operation.

The public docs in `docs/user/` are their own release unit, `toha-docs`, so the docs footer on wyrd.foo says which docs version describes which toha version. A change to anything published from `docs/user/`, including `docs.yml` content other than its two versions, carries an intent that names `toha-docs`:

- A change to toha and its docs names both units in one intent, for example `intentional add --release-unit toha:minor --release-unit toha-docs:patch --message "..."`. The docs version moves with the release.
- A change to the docs alone names only `toha-docs`, so the docs release without a new toha version.
- A change to toha that leaves `docs/user/` unchanged names only `toha`, and the docs version stays.

`task release:check` runs `scripts/release/check-docs-intent.sh`, which fails when `docs/user/` differs from the tag of its current docs version and no pending intent names `toha-docs`. The versions Intentional writes into `docs.yml` and the docs changelog do not count as changes.

## Releases

A pushed stable SemVer tag that matches the `Cargo.toml` version runs the CD
workflow. The workflow builds the release binaries, creates the GitHub Release,
and then publishes to these channels:

- crates.io: the `toha` crate
- Homebrew: the `wyrd-company/tools` tap
- APT and RPM: `repo.wyrd.foo`
- Documentation: `wyrd.foo/docs/toha`, through the Publish docs workflow after
  the CD workflow succeeds

A run started by hand builds the binaries and publishes nothing.

### Publishing the docs

The Publish docs workflow publishes `docs/user/` to `wyrd.foo/docs/toha`. The wyrd.foo publisher reads the toha `version` in `docs/user/docs.yml` at the ref it publishes and needs that version's GitHub Release, which the CD workflow creates. A toha version counts as released once a CD run from a push of its release tag has succeeded for the tag's commit. The GitHub Release alone is not enough: CD makes it before its crates.io, Homebrew and package jobs finish.

A manual run publishes the tag or commit it names, without checks. Every other run reconciles: it publishes the newest released revision when that is newer than the toha and docs versions on wyrd.foo's toha page, and publishes nothing otherwise. The newest released revision is the release or docs tag whose `docs.yml` names the highest toha version and then the highest docs version, among the tags whose toha version is released. What each trigger adds:

| Trigger | Its own revision |
| --- | --- |
| A manual run | Published, without checks |
| The CD workflow succeeds for a pushed release tag | Released, so it is a candidate for the newest released revision |
| The CD workflow fails, is cancelled, or was started by hand | Not released |
| A pushed `toha-docs@<docs-version>` tag whose toha version is released | A candidate for the newest released revision |
| A pushed `toha-docs@<docs-version>` tag on the commit of a release tag that is not released yet | Not released; that commit publishes when its CD run succeeds |
| A pushed `toha-docs@<docs-version>` tag whose toha version is not released, on any other commit | Refused: the run fails after reconciling, and the tag's docs publish with the first run after its version's CD run succeeds |
| A push to `main` | No run |

So a delayed or re-run CD run never replaces newer docs. Every run, manual or automatic, waits in one concurrency group, `publish-toha-docs`, held from the comparison through its publication. That keeps two toha publications out of the wyrd.foo publisher's own queue, which all of a repository's publications share, and no run writes between another run's comparison and its write. With `queue: max`, the group keeps up to 100 runs waiting and starts them first in, first out, by when each began to wait. While 100 runs wait, GitHub cancels any further run. A cancelled manual run must be dispatched again; a cancelled automatic run's publication comes with the next run that reconciles, or a manual run.

The run's summary names the ref it published, or why it published nothing. Check what wyrd.foo shows once the site has deployed; the docs footer names both versions:

```sh
curl -fsSL https://wyrd.foo/docs/toha/overview | grep -oE '(Docs|for toha) [0-9]+\.[0-9]+\.[0-9]+'
```

It prints `Docs <docs-version>` and `for toha <version>`.

#### A product release

When a product release also releases the docs, `intentional tag` creates the bare `<version>` tag and `toha-docs@<docs-version>` on the same commit. Push both tags in one push:

```sh
git push origin <version> toha-docs@<docs-version>
```

The docs tag's run publishes nothing and says that the CD run for `<version>` publishes these docs. When CD succeeds, Publish docs publishes the docs at `<version>`, which is the docs tag's commit. When CD fails, nothing publishes until a re-run of CD succeeds. A docs tag pushed before its release tag finds no release tag on its commit and no released toha version, so its run fails; the release's CD run still publishes the docs. A product release that leaves the docs unchanged has only the `<version>` tag, and its CD run publishes the docs with the new toha version.

#### An independent docs release

A release with intents that name only `toha-docs` moves only `docs-version`, and `intentional tag` creates only `toha-docs@<docs-version>`. Its `docs.yml` still names the current toha version, `<version>`. Push its tag only after the CD run for `<version>` has succeeded, which also means the GitHub Release `<version>` exists:

```sh
gh run list --repo wyrd-company/toha --workflow cd.yml --branch <version> --event push \
  --json status,conclusion,headSha
gh release view <version> --repo wyrd-company/toha --json tagName,isDraft,publishedAt
git push origin toha-docs@<docs-version>
```

`gh run list` shows a `completed` run with conclusion `success` whose `headSha` is the commit of the `<version>` tag (`git rev-parse '<version>^{commit}'`), and `gh release view` shows the Release with `"isDraft":false`. Before CD has succeeded, the docs run fails at once instead of waiting, and the first Publish docs run after CD for `<version>` succeeds publishes the docs tag. A manual run of Publish docs for `toha-docs@<docs-version>` publishes the same docs without these checks.

### Preparing a release

Prepare the release on the integration branch and hand the built package to
acceptance. Each step names the tool that owns it; see
[`Taskfile.yml`](Taskfile.yml), [`.intentional/config.yml`](.intentional/config.yml),
[`.github/workflows/cd.yml`](.github/workflows/cd.yml), and
[`scripts/release/nfpm.yml`](scripts/release/nfpm.yml) for their definitions.

1. Seal the plan and keep its bytes unchanged. `intentional plan` reports
   `<version>` for release unit `toha`, and `<docs-version>` for `toha-docs`
   when the release changes `docs/user/`:

   ```sh
   intentional plan > release-plan.json
   ```

2. Apply the release and refresh both lockfiles. `intentional apply` writes
   `Cargo.toml`, `CHANGELOG.md` and the versions in `docs/user/docs.yml`, writes
   `docs/user/CHANGELOG.md` when the plan releases `toha-docs`, and consumes the
   intents. Refresh the `toha` path-package entry in both the root and
   independent consumer lockfiles that Intentional does not project:

   ```sh
   intentional apply --dry-run
   intentional apply
   cargo update -p toha
   cargo update --manifest-path tests/consumer/Cargo.toml -p toha
   git diff -- Cargo.lock tests/consumer/Cargo.lock
   ```

   Check that both lockfile diffs contain only the expected package-version
   bookkeeping. Investigate dependency graph changes before continuing.

3. Commit the applied release as one commit: `Cargo.toml`, `Cargo.lock`,
   `tests/consumer/Cargo.lock`, `CHANGELOG.md`, `docs/user/docs.yml`,
   `docs/user/CHANGELOG.md` when the plan releases `toha-docs`, and the consumed
   intent deletions. `git status` then shows only the sealed
   `release-plan.json`. When a docs release leaves its docs changelog out of the
   commit, the tag dry run on that commit fails with `applied release does not
   match recovered release plan`.

4. Validate the applied commit. `intentional status` reports no pending intents,
   tag authority at the previous version, and manifest drift at the new version;
   `task ci` runs `fmt-check`, `lint`, `test`, and `release:check`; the tag dry
   run proposes the bare `<version>` annotated tag, and
   `toha-docs@<docs-version>` when the plan releases the docs, without creating
   them:

   ```sh
   intentional status
   intentional check
   task ci
   intentional tag --plan release-plan.json --dry-run
   ```

5. Build the host Linux x86_64 package with the same steps the CD build job runs:

   ```sh
   LIBCURL_NO_PKG_CONFIG=1 LIBZ_SYS_STATIC=1 \
     cargo zigbuild --release --locked --target x86_64-unknown-linux-gnu.2.17
   mkdir -p stage dist
   cp target/x86_64-unknown-linux-gnu/release/toha LICENSE README.md stage/
   tar -C stage -czf dist/toha_<version>_linux_x86_64.tar.gz .
   cp stage/toha ./toha
   RELEASE_VERSION=<version> PACKAGE_ARCH=amd64 nfpm package \
     --config scripts/release/nfpm.yml --packager deb \
     --target dist/toha_<version>_linux_x86_64.deb
   RELEASE_VERSION=<version> PACKAGE_ARCH=amd64 nfpm package \
     --config scripts/release/nfpm.yml --packager rpm \
     --target dist/toha_<version>_linux_x86_64.rpm
   ```

6. Retain the handoff in a durable location outside the working tree and record
   checksums, so it survives working-tree cleanup:

   ```sh
   cp release-plan.json dist/toha_<version>_* <durable-dir>/
   (cd <durable-dir> && sha256sum toha_* > SHA256SUMS && sha256sum -c SHA256SUMS)
   ```

   The retained handoff holds the sealed `release-plan.json`, the three package
   files (`toha_<version>_linux_x86_64.tar.gz`, `.deb`, and `.rpm`), and
   `SHA256SUMS`. Remove the generated `dist/`, `stage/`, and repository-root
   `toha` from the working tree. Then stop.

Only Bob creates the release tags, after acceptance and the merge. On the merged commit he runs `intentional tag --plan release-plan.json --dry-run`, then the same command without `--dry-run`, confirms the annotated bare `<version>` tag and any `toha-docs@<docs-version>` tag, and pushes them in one push, as [A product release](#a-product-release) shows. The `<version>` tag push triggers the CD workflow.

A release requires these repository secrets. The CD workflow names each
missing secret before it builds.

| Secret | Use |
| --- | --- |
| `FORMULAE_PUBLISH_KEY` | SSH deploy key with write access to `wyrd-company/homebrew-tools` |
| `REPO_WYRD_FOO_PUBLISHER_APP_ID` | Client ID of the `repo.wyrd.foo` publisher GitHub App |
| `REPO_WYRD_FOO_PUBLISHER_PRIVATE_KEY` | Private key of the `repo.wyrd.foo` publisher GitHub App |
| `WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` | App ID of the documentation publisher GitHub App |
| `WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY` | Private key of the documentation publisher GitHub App |

crates.io publication uses
[Trusted Publishing](https://crates.io/docs/trusted-publishing) and needs no
repository secret. The `toha` crate accepts new versions only through Trusted
Publishing, from repository `wyrd-company/toha` and workflow `cd.yml` with no
environment. The `crates` job exchanges the run's GitHub OIDC token for a
temporary crates.io token with the pinned `rust-lang/crates-io-auth-action`,
right before publication. Only the publication step receives the token, and the
action revokes it when the job ends. A rejected exchange stops the job before
publication; there is no stored-token fallback.

Keep the auth action pinned to a full commit SHA and its version comment set to
the matching upstream release tag. Renovate uses that comment for digest
lookups. This action publishes full version tags such as `v1.0.6`.

The GitHub Release, crates.io, and Homebrew steps can run again for the same
tag. Each leaves a channel that already holds the same release unchanged and
fails when the channel holds different content for that version. The crates.io
step authenticates before it reads the index, so a run that finds matching
package bytes also needs a successful exchange.
Same-tag retries reject formula bytes that differ from the tap. Publish formula
corrections with the next product release.

### Release validation coverage

`task ci` is the local gate for an applied release. Hosted CI divides the checks
between Linux jobs and keeps the minimum-Rust, macOS, and Windows root suites.

| Contract | Local gate | Hosted CI |
| --- | --- | --- |
| Root and consumer formatting | `fmt-check` | Linux `test` job |
| Root lint and tests, including release artifact contracts | `lint`, `test` | Linux `test` job |
| Public library without CLI features, with a consistent consumer lockfile | `test:consumer` through `test` | Linux `test` job: `cargo run --locked --manifest-path tests/consumer/Cargo.toml` |
| Credential redaction without CLI features | `test:redaction` through `test` | Linux `test` job |
| Workflow syntax, YAML, and release intent configuration | `release:check` | Linux `release-config` job |
| A pending `toha-docs` intent for changed public docs | `release:check` | Linux `release-config` job |
| Docs version check and Publish docs revision selection | `test`, `release:check` | Linux `test` job |
| Crate builds from its published files | `release:check` publish dry run | Linux `test` job publish dry run |

The independent consumer is outside the root Cargo package. Root tests and
`cargo metadata --no-deps` do not establish its lockfile consistency. The locked
consumer run rejects a stale path-package version before compilation; it also
executes public library operations when the lockfile is consistent. Hosted CI
runs this check once, and runs the publish dry run once. Local `release:check`
explicitly repeats the release artifact contract and docs publication tests so
it can run alone; hosted root tests already include them.

Local HTTPS and Unix SSH transport fixtures are available through
`task test:network`; hosted CI runs them on Linux and macOS, with HTTPS coverage
on Windows. Building the host packages and acceptance remain separate release
steps.
