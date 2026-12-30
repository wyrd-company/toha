---
name: toha
description: Use when an agent needs to find, install, interview, or apply a toha template, including a staged interview passed between an agent and a person.
relationships:
  references: command-line-interface
---

# Use toha

1. Resolve the template. `toha templates list --json` shows installed formal names, short names, aliases, and trust. Use an alias, unique short name, formal name, git address (`<repository>[@<ref>][#<path>]`), or local folder. Toha reads a template argument in this order: a value that contains `://` or starts with `git@` is a git URL; `<prefix>:` with a built-in (`gh`, `gl`, `bb`, `cb`, `ge`) or configured host prefix is a git shorthand address; a value that starts with `.`, `/`, `~`, or a Windows drive (`C:\`, `C:/`) is a folder; any other value is an alias, then a short name, then a formal name of an installed template. Add a template with `toha templates add <address>`, optionally `--alias <name>` for one template, or `--trust` to record trust. `templates update` refreshes branch-following installs; `templates remove` uninstalls; `templates alias` manages aliases. If a short name is ambiguous (exit 5), use a formal name or add an alias.
2. Choose the route by caller; the route alone fixes the input and output. A script with every answer uses the scripted route: write the identity envelope `{"template": <formal>, "answers": {...}}` — copy `<formal>` from a batch's `context.template` — and run `toha apply <template> <target> --answers answers.json`. Use `--answers -` to read standard input. It writes exactly one JSON result document to standard output for every outcome — `applied` (exit 0), `planned` (exit 0, or exit 3 when hooks are untrusted on a plain apply; updates preview at exit 0; add `--dry-run` to preview without writing), `questions` (exit 4), or `error` (exit 1, or exit 5 for an ambiguous template). It never stages and refuses, before reading the document, when an interview is staged.
3. An agent gathering answers over time uses the agent route: `toha stage <template> <target> --async` (add a FILE to write the batch to that file and the instructions to standard output). Exit 4 means standard output leads with a question batch and is followed by plain-text instructions, not a failure. Read `schema.properties`, `schema.required`, and `messages`; answer the current batch with an identity envelope `{"template": <formal>, "answers": {...}}` through `toha continue <target> -` on standard input (or `toha continue <target> FILE`). Each accepted step with questions remaining writes the next batch and instructions (exit 4); the completing step writes instructions only, naming `apply <target> --dry-run` and `apply <target>`, and exits 0. If `errors` appears, each entry is a sentence that states the constraint the answer fails; correct those ids and resubmit the whole batch, including the other answers from the rejected document; none of that document was recorded. An error that starts with `value recorded earlier is not allowed:` is for an answer from an earlier, accepted document; include an answer for that question in the next document. Answers for later questions may be supplied early. Repeating a recorded answer is harmless; a different answer for an answered question is an error that names the commands that change it. An answer for a question that a `when` skips is not used, and `messages` holds a warning that starts with `warning: `. See [the tested exchange](references/protocol.md).
4. Apply a complete staged interview with `toha apply <target> --dry-run`, then `toha apply <target>` (the agent route; `apply <target>` never prompts, and reports the current batch with instructions when the interview is incomplete). `toha apply <template> <target>` prompts the remaining questions in a terminal (the person route) and applies. `toha continue <target>` on a complete interview shows the dry-run plan and the apply instructions and exits 0. `toha abort <target>` deletes staged state. Project updates on the person and completed staged-agent routes print prose naming the template, target, merge changes/conflicts, messages, hook failures, and record outcome. A preview says no changes written; an unchanged render says already current. JSON completion is for the scripted `--answers` route. A person can take over with `toha continue <target>` (no answers argument); an agent can resume with `continue <target> -`.

An omitted key in `--answers` or `continue` uses the configured default, then the question default, then an empty answer: `[]` for a looped `text` or `multiselect`, and `none` otherwise. A configured default reaches a question only through a `template-defaults` entry for the selected template's exact formal name; it can be an inline value or `{ preset: name }`. Explicit JSON `null` is an empty answer and skips both defaults; a required question rejects it. Show `messages` and configuration warnings to the caller in order. A batch's `schema` is JSON Schema 2020-12; do not infer answer types from prompt text.

Hooks need registry trust through a name or `--trust` for this run. A folder or address supplied directly needs `--trust`, even when it matches a trusted registry entry. Inspect the plan before granting trust: on the scripted route (`apply TEMPLATE PATH --answers FILE`), untrusted hooks on a plain application make the `planned` document carry `trusted: false` and exit 3 — read it, then rerun with `--trust`. On the person and agent routes, a plain application’s `--dry-run` of untrusted hooks exits 0, prints the plan, and names on standard error the `--trust` command that runs them. Untrusted project updates preview without writing and exit 0: scripted updates return `planned` with `trusted: false`; person and staged-agent updates print completion prose and trust guidance on standard output. `--force` permits overwriting target files; without it a conflict writes nothing.

Configuration files are `$TOHA_CONFIG` (local) and `$TOHA_USER_CONFIG` (user) when set and not empty; an empty value counts as unset. `toha skills view toha --path references/environment.md` lists every environment variable and directory toha reads. `toha skills view toha --path references/protocol.md` prints a tested staged exchange.

| Exit | Action |
| --- | --- |
| 0 | Done; read the scripted result document (`applied` or `planned`), the human-readable apply summary, or the completion instructions. |
| 1 | An error: load, a program the template `requires` is not on `PATH`, missing stage, another template staged, conflict, render, or hook failure. The scripted route reports it as an `error` document carrying `kind`, `message`, and any `commands`; the person and agent routes name the next commands on standard error. |
| 2 | Correct the command syntax (`toha <command> --help`). |
| 3 | Hooks on a plain application (without `--update` or `--baseline`) need trust. The scripted route emits a `planned` document with `trusted: false`; the person and agent routes print the dry run and name the `--trust` command on standard error. Rerun with `--trust` if approved. |
| 4 | A question batch. On the agent routes (`stage --async`, `continue PATH FILE`, `apply PATH`) the batch is followed by instructions on standard output and `apply PATH` never prompts; answer or correct it with `continue PATH FILE`. In a terminal, `continue PATH` (person) prompts the rest. |
| 5 | The template name is ambiguous. The scripted route lists the matches in the `error` document's `commands`; other routes name them on standard error. Run the named command with the intended formal name, or add an alias. |

Use `apply TEMPLATE PATH --update` or `stage TEMPLATE PATH --update` to update
an application's source and target from `.toha.json`. Recorded ordinary answers
replay; document questions use current inputs. `--baseline` re-adopts against
an empty merge base when a recorded revision is unavailable or a folder template
has no reproducible revision. An unchanged update reports `already-current`.
To script updates, probe with `--update --unanswered-only --dry-run --answers FILE`:
exit 4 lists only the open questions, and an answer in FILE to an unknown or
skipped question is an `input` error. Accumulate answers in FILE across probes,
then run the same command without `--dry-run`.
An operator edit inside a managed region refuses updates and previews with no
project writes, including when a revision retracts the region or takes whole-file
ownership. Retry with `--force` only when replacing or retracting that block is
intended. An edit-to-whole transition conflicts on differing outside bytes even
with region force. Edit and commit the project file so its content outside
previously owned edits matches the planned whole file outside its owned edits,
then retry; this mismatch can occur without operator changes. Staged updates
take force on `apply PATH`; trust and saved answers do not grant it. A forced preview does not authorize a later write.

For a template with a `parts: true` question, repeat `--with PART` and
`--without PART` on apply or stage to change its default, seed, or recorded
selection. Do not also answer that question in an answers document. The flags
settle it even with `--reanswer`; without flags, updates replay the recorded
selection. Staging preserves the selection. A removed part deletes unmodified
whole files and conflicts with edited ones; its injections retract through the
ordinary update rules. Completion documents carry `application` with
`prior_revision`, `resolved_revision`, `parts_added`, and `parts_removed`;
completion prose names the same values. Evidence: `tests/parts.rs` and the tested
protocol exchange in `references/protocol.md`.

`TOHA_RECORD` overrides `.toha.json` with a repository-relative record path.
