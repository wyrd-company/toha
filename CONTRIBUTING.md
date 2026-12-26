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
and the [Intentional CLI version the release chain pins](.github/actions/intentional/action.yml) for the `contract-2` release configuration and intents.
Install `vhs` when editing the terminal demo.

[The actionlint configuration](.github/actionlint.yaml) allows GitHub's `queue` key on the workflows that use it until actionlint supports it.

Linux release builds use cargo-zigbuild 0.25.1 and Zig 0.17.1. The [build action](.github/actions/build-release/action.yml) installs Zig from hash-checked [Python requirements](scripts/release/zig-requirements.txt).

```sh
task build
task test
task docs:generate
task docs:captures
task ci
```

`task docs:generate` regenerates the committed CLI, schema, Jinja, and Rust library reference pages (`docs/user/command-line.md`, `docs/user/template-format.md`, `docs/user/jinja-reference.md`, `docs/user/configuration-reference.md`, `docs/user/applied-record.md`, `docs/user/interview-protocol.md`, and `docs/user/rust-library.md`), the downloadable definition copies in `docs/user/definitions/`, and the synced example copies in `docs/user/examples/` from `docs/specifications/`, `docs/examples/`, and `src/`. `cargo test` fails if any generated file drifts or becomes obsolete, if any schema property or CLI definition diverges, if any link or fragment breaks, if any listed asset is unused, or if any published example fails validation.

`task docs:captures` builds the CLI and runs the VHS scripts in `docs/*.tape` to regenerate the terminal recordings and screenshots in `docs/user/assets/` (`demo.gif`, `applied-record.gif`, `document-input.gif`, `first-template.gif`, `install.png`, `templates-management.gif`, `generating-into-subpaths.gif`, `template-hooks.gif`, `template-injection.gif`, and `template-flow.gif`).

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

The [Intentional Release chain](https://intentional.foo/docs/release/release-chain/) starts after CI passes on `main` and pending change intents are present. The Version workflow applies the intents, refreshes both Cargo lockfiles, commits the versions and changelogs, tags the commit, and starts the Release workflow.

The Release workflow builds and smoke tests the tagged files. The tests install and upgrade the Linux packages on clean Debian and Fedora systems and try the AUR package on Arch Linux. It then publishes Toha's archives and Linux packages to GitHub, the `toha` crate to crates.io, and the formula to the `wyrd-company/tools` Homebrew tap. It also publishes the `.deb` and `.rpm` files to the APT and RPM repositories on `repo.wyrd.foo` and the `toha-bin` package to the AUR: it submits them with [that repository's action](https://github.com/wyrd-company/repo.wyrd.foo#submit-linux-packages-from-intentional-release), waits until they download, and installs them from there on clean systems. It also upgrades the APT and RPM packages from an earlier version. The documentation is published after that. Publishing proceeds automatically after the smoke tests pass. To retry a failed release, use **Re-run failed jobs** on the release's run. [Recovery guide](https://intentional.foo/docs/release/recover-standalone/)

The release chain also publishes the documentation. A product release refreshes the Toha page after the GitHub Release, crate, formula and Linux packages are available. A docs-only release publishes its docs tag without rebuilding Toha. Both routes compare the candidate versions with wyrd.foo under a shared publication queue, so a retry or a release that changes both units does not write the same revision twice. To publish a particular ref manually, dispatch **Publish docs** with that ref.

[Release rehearsal](.github/workflows/rehearse.yml) builds and smoke tests archives and the Homebrew formula, and installs the Linux packages on clean Debian and Fedora systems for both architectures, on pull requests from this repository, pushes to `main`, and weekly. It uses the versions in the checked-out manifests, which must be stable versions. The tagged build also verifies the release tag against the Toha manifest.

### Release configuration

The release-chain template owns the generated workflows and [release plan](.github/intentional/plan.json). To change the template answers or upgrade the chain, use `toha apply gh:wyrd-company/intentional-release#templates/release-chain . --update` and commit the result with `.toha.json`. The update keeps this repository's newer Rust and Cargo versions in `build.yml`, `smoke.yml` and `publish-crates-io.yml`; [keep the two in step](https://github.com/wyrd-company/toha/issues/144). Toha owns the build, smoke and formula actions and the docs hooks.

| Credential | Use |
| --- | --- |
| `FORMULAE_PUBLISH_KEY` | SSH deploy key with write access to `wyrd-company/homebrew-tools` |
| `REPO_WYRD_FOO_PUBLISHER_APP_ID` and `REPO_WYRD_FOO_PUBLISHER_PRIVATE_KEY` | GitHub App that submits Linux packages to `repo.wyrd.foo` |
| `WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` and `WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY` | GitHub App that publishes documentation to wyrd.foo |
| crates.io Trusted Publisher | Repository `wyrd-company/toha`, workflow `release.yml`, empty environment |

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
| Docs version check and release hook selection | `test`, `release:check` | Linux `test` job |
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
