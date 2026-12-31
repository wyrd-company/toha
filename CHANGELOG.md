# Changelog

## 0.6.4

### Fixes

- Document that schema compilation checks an `if` subschema even when it has neither `then` nor `else`. Remove an unused `if` or fix invalid patterns and unresolved references within it.

## 0.6.3

### Features

- Scripts can update a project by submitting only the answers it still needs. `toha apply TEMPLATE PATH --update --unanswered-only --answers FILE`, with or without `--dry-run`, reports only the questions that no recorded or supplied answer settles, in a schema that allows no other property. An answer the template rejects is asked again with its reason, and an answer to an unknown or a skipped question is refused before anything is written. Every failure is one JSON `error` document. Rust callers use `UpdateSession::start_unanswered_only`. In every question schema, `pattern` now writes the `\x{2028}` form of a Unicode escape as `\u{2028}`, which JavaScript accepts.

## 0.6.2

### Fixes

- Document every public item of the Rust library, so its API reference on docs.rs explains each type, function, field and error.

## 0.6.1

### Fixes

- Run the Windows release executable without installing the Microsoft Visual C++ Redistributable.

## 0.6.0

### Breaking

- Templates can declare `version`, one full SemVer 2.0.0 version, and read `toha_template_version`, `toha_previous.exists` and `toha_previous.version` with the `version_before` filter to give migration instructions to every existing installation. Updates and baselines that would move an entry to a lower declared version ask for confirmation in a terminal and otherwise require `--allow-downgrade`; Rust callers inspect `version_change()` on `updates::Preparation` and `Prepared`. The applied record gains line 2 with `template_version` and `render_inputs`, written once any entry needs it. Toha 0.5.x cannot read a line 2 record, so upgrade every Toha command line and embedded consumer before a template declares a version.

### Features

- A `git` question's answer is now kept exactly as entered in `.toha.json`, user name and URL spelling included, such as `git@host:path`, `ssh://user@host/path` or `https://name@host/path`. Earlier releases stripped the user name from the record, so an update could not rebuild a file that rendered the answer and a fresh clone reported a conflict. A user name outside SSH can be a token, so Toha now warns before writing, without showing the URL, that storing a token there is insecure; let a Git credential helper supply tokens and passwords. Passwords in git URLs are still refused, and existing records keep their stripped form.
- Template ignore and static globs now support ASCII POSIX classes such as `[[:digit:]]`. Bracket classes no longer match path separators. Use a literal slash between path components, for example `drafts/notes.txt` in place of `drafts[/]notes.txt`. Brace alternations can nest up to 100 levels.
- Templates can read the answers the replaced application recorded through `toha_previous.answers`, for example to give one-time instructions about a setting a new release no longer asks for. A fresh apply, a new `--like` target and a first baseline see an empty map. When an update gives a skipped question its recorded answer, that answer still drives only that one update, and the applied record now keeps it in `render_inputs` for one update, along with any previous answers the template read, so the next update can rebuild the merge base from a fresh clone. Reading only `toha_previous.version` or `toha_previous.exists` keeps no answers. An update whose recorded answer, or `--answers` override, no longer fits a question now names that source, the question and the expected answer instead of calling it a configured default.

### Fixes

- Scripted template updates now include after-apply instructions and executed hook outcomes in the JSON result. Update previews also include interview and before-apply messages. Repeating an already-current update skips the after-apply instructions.
- Document schemas now accept the ECMA-262 escapes `\0` for NUL and `[\b]` for backspace in regular expressions.
- Refresh the locked dependencies of the `toha` binary, including clap 4.6.10. On Windows, when `git` is not on `PATH`, Git discovery now also looks in package-manager, Scoop and MSYS2 locations and in Git for Windows and MSYS2 installations registered in the Windows registry, after the Program Files locations it already checked.
- Skipped interview questions now use their defaults without checking answer constraints. For example, an empty package list works when the template skips npm publishing.

## 0.5.1

### Features

- Library callers can choose the SSH key of one operation's Git connections: `toha::source::with_ssh_key` makes every SSH connection the operation opens on the calling thread (template fetches, commit lookups and the `git` question's remote probe) offer only the named public key from an SSH agent, the one at `SSH_AUTH_SOCK` or a socket that `SshKey::with_agent` names. Operations on other threads, and code after the call, keep offering every agent key. A key the agent does not hold fails the connection with an error that names the key's type and fingerprint, and no other key is tried. So does an SSH configuration that names another identity, which Toha checks with `ssh -G` before it connects. Using Toha from Rust documents the scope and its limits.

## 0.5.0

### Breaking

- A library caller's stop signal (`toha::stop`) now also ends a template load that is fetching an HTTPS document schema: the stop aborts the fetch and closes its connection within a fraction of a second (Toha checks the signal at least every 100 ms), even while the endpoint sends nothing. `LoadError` gains a `stopped` field that marks such a load. Update preparation reports it as `UpdateError::Stopped`, and `catalog::add` and `catalog::trust` report it as `CatalogError::Stopped`; `catalog::list` and the trust check at the end of `catalog::update` report a stopped load as not trusted, as they report any load failure. Without a stop signal, a schema fetch behaves as before. Limit: a name lookup can't be interrupted. A stop can arrive while a lookup is still pending: the schema host's, or the target's that curl looks up itself behind a `socks4://` or `socks5://` proxy. Then curl's resolver threads for it are detached, and behind such a proxy a `toha-schema-release` thread finishes releasing curl's handles. They hold no connection and end when the system resolver returns (wyrd-company/toha#81). With a libcurl that supports neither quick-exit option, the stop waits for the lookup (wyrd-company/toha#77).
- Upgrade the public Rust API to jiff 1 and gix 0.90. Callers must replace jiff::Zoned with jiff::ZonedDateTime and use gix 0.90 types. Refresh dependencies and release tools, make the tagver build dependency optional for library consumers, and retain MiniJinja 2 rendering semantics; protect credentials in escaped Git error diagnostics.
- Let a library caller stop a template fetch, a remote probe, an apply or an update with a stop signal (`toha::stop`) (wyrd-company/toha#66). A stopped call returns the new `Stopped` variant of its error and writes no further file, and a fetch held by a remote that sends nothing returns at once. Limit: gix cannot interrupt a waiting transfer, so the transfer a stop abandons keeps its Toha thread, gix's curl thread and the connection over HTTP(S), or its Toha thread and the `ssh` or `git-upload-pack` process over SSH and `file://`, until the remote answers or closes, or Git's `http.lowSpeedLimit` ends an HTTP(S) transfer; it then writes nothing more and removes its folder (wyrd-company/toha#78). `SourceError`, `ResolveError`, `CatalogError`, `UpdateError`, `ApplyError`, `MergeError`, `GitTargetError` and `RemoteState` gain a `Stopped` variant.

### Fixes

- Move environment variable reference from help to configuration documentation (wyrd-company/toha#65)
- Fix update sessions repeating a batch when all its defaults are accepted (wyrd-company/toha#67).

## 0.4.2

### Features

- Refuse a git URL that holds a password, such as `https://user:password@host/repo.git`, as git does with `transfer.credentialsInUrl=die`. A command-line argument, template address, configured host, answers document `template` or `git` question answer that holds one is refused before Toha fetches, records or shows it, and the refusal names no part of the URL. A Git credential helper, or a library caller's credential resolver, supplies the password instead. A user name alone, as in `ssh://git@host/repo.git`, is still accepted. This is a breaking change for anyone who put a password in a template address or a `git` answer.

## 0.4.1

### Features

- Preserve named user sections inside generated files on apply and update.
- Create empty directories from rendered template paths with optional each and
  when rules. Preserve existing directories and their contents, preview missing
  directories, and create them during apply, baseline and update.

### Fixes

- Allow applying templates into unborn worktrees of bare repositories and honor their working-tree attributes.
- Validate the locked public-library consumer in hosted CI and document refreshing both release lockfiles.

## 0.4.0

### Features

- Select template parts with --with and --without on apply, stage, and update; report revision and part changes.
- Library callers can run an operation with a credential resolver that answers the HTTPS Git remotes it connects to, scoped to the challenging origin and repository, without a credential helper process or a file on disk.
- Expose template resolution, catalog, session and update operations to embedded Rust callers. Preserve rejected update inputs across requests and replay recorded optional empty answers.
- Record template applications in committed `.toha.json` files with a published schema.
  
  Removed: `init`, `snapshots list`, `snapshots clean`, `--from` (use `--update`), and `--like latest` or snapshot ids (use an application target). Remove old `refs/toha/` refs with Git.
- Accept JSON documents as interview answers with schema URI validation, vendored schemas, default files, and --input overrides.

### Fixes

- Remove internal test names from the updating projects guide.
- Ask newly introduced part questions on updates, validate part flags before prompting, and preserve dangling operator links at occupied paths.
- Protect recorded managed regions through update transitions with explicit region force, and refuse whole-file takeovers that replace unowned content.
- Preserve hook symlinks and operator files during template updates, including transaction rollback.
- Clarify applied-record guides, part update commits, and explicit Git cleanup of snapshot refs.
- Clarify how updates ask first-added part questions and how part flags change their defaults.
- Keep the Basic encoding of a supplied HTTPS credential out of library errors when a remote sends it back, as Toha already does for the password.
- Merge template updates correctly when automatic line-ending conversion is in effect and the repository already holds CRLF content. Preserve operator content edits and Git attributes. Refuse templates that overwrite the applied record on Windows.
  
  Keep read-only comparison and in-memory merge-input normalization independent of safecrlf check-in checks while retaining the repository policy for candidate admission. Update preparation can write internal Git objects.

## 0.3.0

### Features

- A `git` question initializes the target as a git repository with an optional `origin` remote. Toha names the branch `main` when `init.defaultBranch` is unset or `master`, and stops before writing when the remote already has history so you can clone it first.
- Templates can list the programs their hooks need in `requires`; Toha confirms each is on PATH before the interview starts and names any that are missing.

### Fixes

- Generate Homebrew formulae that pass strict audit and style checks.
- Fetch HTTPS templates with platform certificate roots when Git has no explicit CA bundle.
- Build Linux release binaries with a glibc 2.17 floor so they run on older supported distributions.

## 0.2.0

### Features

- Try Toha with the bundled `toha-demo` template from any working directory,
  offline and without installing a template. The demo supports preview, apply,
  staged interviews, and project snapshots.
- Give scripts, agents, and people explicit interview routes: one-shot `--answers`
  returns one JSON result, while staged agents receive question batches and
  next-command instructions and people receive prompts. External answers documents
  require a `template` identity and an `answers` object; mismatches are rejected
  before evaluation. Incomplete submissions report the remaining questions and
  recovery commands.
- Review a template's executable hook content before granting trust. Approval is
  bound to the reviewed content, and changes to hook declarations or referenced
  in-template scripts require renewed approval before execution.
- Grant or revoke hook trust for installed templates with `templates trust` and
  `templates untrust`, without reinstalling, fetching, or changing the installed
  revision.
- Control interviews with conditional `flow` nodes that stop, abort and discard
  staged state, preview without applying, or skip the remaining interview or
  current group. Flow actions work across interactive, scripted, staged, and crate
  callers.
- Reuse file-body fragments with Jinja `{% include %}` in generated files,
  `files:` sources, and injection source files. Includes support nesting, ordered
  fallback targets, and `ignore missing`, with all paths confined to the template
  root.
- Use an opted-in hook result in later hooks and after-apply messages through its
  exit code and captured stdout or stderr. Hooks can parse stdout as JSON and
  explicitly tolerate nonzero exits, so later hooks can respond to earlier results
  without exposing captured output in generated files.
- Expose reserved `toha_` Jinja values for the selected template, target basename,
  host platform, and execution context. Trusted templates can also read the
  supported user, hostname, editor, shell, and visual environment values; staged
  interviews preserve the captured context.
- Record rendered files and their answers as Git snapshots after applies into
  clean, committed repositories. List and remove snapshots with `snapshots list`
  and `snapshots clean`, and use `init` to configure a remote fetch refspec for
  sharing snapshots across clones. The Rust crate exposes snapshot capture,
  lookup, and merge APIs.
- Update existing projects with `apply --from`: replay saved answers and merge
  template changes three-way while preserving operator edits. Use `--baseline` to
  adopt an existing project, `--reanswer` to revisit answers, and staged commands
  to continue an update. Previews leave the project unchanged; human and
  staged-agent completion summaries report merge actions, conflicts, messages, and
  snapshot outcomes.
- Seed repeated template applications with `apply --like` or `stage --like`,
  selecting a prior snapshot of the same template as the defaults for a new
  target. Explicit answers override snapshot defaults, which override configured
  and template defaults; staged interviews retain the selected snapshot.
- Report template render faults with their source file, field, and expression.
  Configured-default errors retain the winning mapping and preset locations
  through prompts and staged recovery, so callers can identify and replace the
  rejected value.
- Edit typed values at declared paths in existing JSON, JSONC, and JSON5 files
  while preserving unrelated values and formatting, including supported comments
  and trailing commas. Project updates remove retired owned values and preserve
  files after ownership is released. Building the crate requires Rust 1.88 or
  later.
- Configure independent defaults for each template through `template-defaults`
  mappings keyed by formal name, with reusable values in named `presets`. System,
  user, and local layers merge per template and question. Replace question-id-only
  `defaults` configuration with explicit template mappings.
- Inject content into existing text files with checksum-marked regions placed at
  an anchor or the end of the file. Repeated applies update only the managed
  region, preserve surrounding content, and report operator edits inside the
  region before replacement. Project updates retract removed regions and preserve
  files after ownership is released.

### Fixes

- Remove redundant trailing separators from existing-directory targets so staged
  state, protocol context, and file planning use the same identity. Preserve
  resume and abort of 0.1.0 staged records. Rust target-consuming APIs use
  `CanonicalTarget` from `canonical_target` in place of raw paths.
- Validate early answers according to whether their questions remain active, are
  skipped, or are not yet resolved. Omit errors for questions proven skipped even
  when another answer fails, and keep rejected submissions atomic without leaking
  messages, warnings, or hook effects.
- Allow `--help`, `--version`, `skills list`, and `skills view` to run when
  neither `HOME` nor `USERPROFILE` is set.
- Report template-authored defaults that violate question constraints as template
  faults instead of caller answer rejections. Check skipped-question defaults
  against ready constraints without evaluating unavailable dependencies or prompt
  fields.
- Resolve native Windows absolute template paths, including canonical
  extended-length paths, as folders while preserving lookup of installed templates
  by their registered formal names.

## 0.1.0

### Features

- Generate projects and files from templates through an interview that people or agents can answer.
