# Changelog

## 0.1.8

### Fixes

- Document that schema compilation checks an `if` subschema even when it has neither `then` nor `else`. Remove an unused `if` or fix invalid patterns and unresolved references within it.

## 0.1.7

### Features

- Scripts can update a project by submitting only the answers it still needs. `toha apply TEMPLATE PATH --update --unanswered-only --answers FILE`, with or without `--dry-run`, reports only the questions that no recorded or supplied answer settles, in a schema that allows no other property. An answer the template rejects is asked again with its reason, and an answer to an unknown or a skipped question is refused before anything is written. Every failure is one JSON `error` document. Rust callers use `UpdateSession::start_unanswered_only`. In every question schema, `pattern` now writes the `\x{2028}` form of a Unicode escape as `\u{2028}`, which JavaScript accepts.

## 0.1.6

### Fixes

- Add missing descriptions to published schema and Rust library reference documentation.

## 0.1.5

### Features

- Bring published user documentation into compliance with the user documentation standard.

## 0.1.4

### Features

- Templates can declare `version`, one full SemVer 2.0.0 version, and read `toha_template_version`, `toha_previous.exists` and `toha_previous.version` with the `version_before` filter to give migration instructions to every existing installation. Updates and baselines that would move an entry to a lower declared version ask for confirmation in a terminal and otherwise require `--allow-downgrade`; Rust callers inspect `version_change()` on `updates::Preparation` and `Prepared`. The applied record gains line 2 with `template_version` and `render_inputs`, written once any entry needs it. Toha 0.5.x cannot read a line 2 record, so upgrade every Toha command line and embedded consumer before a template declares a version.
- A `git` question's answer is now kept exactly as entered in `.toha.json`, user name and URL spelling included, such as `git@host:path`, `ssh://user@host/path` or `https://name@host/path`. Earlier releases stripped the user name from the record, so an update could not rebuild a file that rendered the answer and a fresh clone reported a conflict. A user name outside SSH can be a token, so Toha now warns before writing, without showing the URL, that storing a token there is insecure; let a Git credential helper supply tokens and passwords. Passwords in git URLs are still refused, and existing records keep their stripped form.
- Templates can read the answers the replaced application recorded through `toha_previous.answers`, for example to give one-time instructions about a setting a new release no longer asks for. A fresh apply, a new `--like` target and a first baseline see an empty map. When an update gives a skipped question its recorded answer, that answer still drives only that one update, and the applied record now keeps it in `render_inputs` for one update, along with any previous answers the template read, so the next update can rebuild the merge base from a fresh clone. Reading only `toha_previous.version` or `toha_previous.exists` keeps no answers. An update whose recorded answer, or `--answers` override, no longer fits a question now names that source, the question and the expected answer instead of calling it a configured default.

### Fixes

- Document schemas now accept the ECMA-262 escapes `\0` for NUL and `[\b]` for backspace in regular expressions.
- Template ignore and static globs now support ASCII POSIX classes such as `[[:digit:]]`. Bracket classes no longer match path separators. Use a literal slash between path components, for example `drafts/notes.txt` in place of `drafts[/]notes.txt`. Brace alternations can nest up to 100 levels.
- Skipped interview questions now use their defaults without checking answer constraints. For example, an empty package list works when the template skips npm publishing.

## 0.1.3

### Fixes

- Library callers can choose the SSH key of one operation's Git connections: `toha::source::with_ssh_key` makes every SSH connection the operation opens on the calling thread (template fetches, commit lookups and the `git` question's remote probe) offer only the named public key from an SSH agent, the one at `SSH_AUTH_SOCK` or a socket that `SshKey::with_agent` names. Operations on other threads, and code after the call, keep offering every agent key. A key the agent does not hold fails the connection with an error that names the key's type and fingerprint, and no other key is tried. So does an SSH configuration that names another identity, which Toha checks with `ssh -G` before it connects. Using Toha from Rust documents the scope and its limits.

## 0.1.2

### Fixes

- Explain that Toha refuses a git address, configured host or `git` answer that holds a password, and that a Git credential helper supplies it instead.

## 0.1.1

### Fixes

- Give the Rust library guide its own Library navigation section.
- Clarify explicit HEAD-branch selection inside and outside a credential resolver scope and document the thread-scoped resolver input.
