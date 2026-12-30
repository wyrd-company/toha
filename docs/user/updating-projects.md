---
title: Update generated projects
order: 10
product: toha
relationships:
  describes: toha
  references:
    - command-line-interface
    - applied-record
---

Toha writes `.toha.json` at your repository root when an apply writes files.
Commit it with the generated files. It records the template source, revision and
declared version, answers, selected parts, render context and path ownership. Answers are kept as entered, including a user name in a `git` question's URL, so keep tokens out of answers; see [`git`: a repository for the target](template-interviews.md#git-a-repository-for-the-target). Each application has
one entry, identified by its source and repository-relative target. Applying into
`src/example` keeps the record at the repository root.

Set `TOHA_RECORD` to a repository-relative path, such as `.github/toha.json`, to
use another location. Use `/` separators. The path cannot be absolute, contain
`..`, or pass through a symbolic link.

![Apply, inspect and update a recorded application](assets/applied-record.gif)

## Update a project

Start a Git repository, apply a Git template, then commit the files and record:

```sh
git init ./project
toha apply https://example.invalid/templates/note ./project --answers answers.json
git -C ./project add .
git -C ./project commit -m "Generate project"
```

Use your actual template address. The answers document's `template` must match
the formal name shown by Toha.

Update from that template's recorded application:

```sh
toha apply https://example.invalid/templates/note ./project --update
```

Toha renders the recorded revision again as the **merge base** and merges the
new render with your committed files. It uses whole-file base bytes only when
they match the recorded Git object id. It keeps your edits or reports a
conflict. A path whose base bytes cannot be recovered conflicts when the
candidate differs. Hook output uses its recorded local Git object; Toha does
not rerun old hooks.

For a file managed through bounded edits, an edit inside its managed region
refuses the update before any project file, index or record write. This also applies when the template changes only an
unrelated file, removes that region, or supplies a whole file that covers it.
To replace or retract that edited block, retry the same apply command with
`--force`. For a staged update, use `toha apply ./project --force`; the refused
update keeps its stage. Force preserves edits outside the injected block and
does not repair invalid markers or missing anchors. `--dry-run --force` previews
that replacement without writing or granting force to a later apply. Ordinary
whole-file updates still use the three-way merge, and owned JSON values converge
without force.

When a file changes from bounded edits to whole-file ownership, Toha compares
its committed content with previously owned edits removed against the planned
whole-file content with previous and new owned edits removed. Those bytes must
match. An absent committed file contributes empty outside content, so a
committed deletion conflicts with non-empty planned outside content even with
force. If the planned file has no managed blocks or values, its whole content
is compared. A mismatch can occur without an operator change: lines previously
inside a managed block can appear as ordinary text in the planned whole file.
The transition then conflicts, even if the old region is undrifted or you use
`--force`.

To continue, restore or edit the listed project files so their content outside
previously owned edits matches the planned whole-file content outside its owned
edits. Commit those changes, then retry the same apply command. For example, if a formerly managed
line becomes ordinary text in the planned file, retain that line as ordinary
text in the project file by removing its old region markers. Force cannot
resolve this outside-content conflict. Files already owned as whole files
retain their three-way merge.

Commit or discard changes in the target and record before updating. Use
`--answers FILE` to override recorded answers, `--reanswer` to ask again, or
`--dry-run` to preview. If the new revision skips a question you answered, the update uses your recorded answer for that question once, and the new entry drops it; the next update uses the template's default, and a question the template asks again starts from its default. If the recorded answer no longer fits the question, for example text where the question is now a yes-or-no confirm, the update stops with exit status 1 and changes nothing. The error names the recorded answer, the question and the answer it expects, without the value, such as `recorded answer for question "mode": must be true or false for a confirm question`. Supply a value that fits with `--answers` to continue. An unchanged render reports `Already current.` and
leaves your files, index, applied record and refs unchanged. Update preparation
can write internal Git objects. A new update reads current document inputs or
`--input FILE` and keeps whole recorded documents for the merge base. A staged
interview keeps each document it has accepted until that interview completes.

Updates compare historical line endings under current Git attributes. Read-only
comparison hashes normalized bytes without storing a comparison blob. Comparison
and in-memory merge-input normalization skip the `core.safecrlf` check-in check;
candidate capture and the write transaction retain the repository policy.

An agent can stage the update:

```sh
toha stage https://example.invalid/templates/note ./project --update --async
toha continue ./project answers.json
toha apply ./project
```

Staging keeps a copy of the entry. If the entry changes, stage the update again.
When two branches update one application, both change the same record entry.
Resolve a merge conflict by keeping one entry that describes the applied result.

## Update from a script

A script that updates many projects, or a form that asks a person for the missing answers, needs only the questions the update cannot settle itself. Probe with `--unanswered-only`:

```sh
toha apply https://example.invalid/templates/note ./project --update --unanswered-only --dry-run --answers answers.json
```

Start with an answers document that has an empty `answers` object. The exit status and the JSON result on standard output tell you what to do next:

| Exit status | `status` | Next step |
| --- | --- | --- |
| 0 | `already-current` | Nothing. |
| 0 | `planned` with `trusted: true` | Run the same command without `--dry-run`, and check that it reports `applied` or `already-current`. |
| 0 | `planned` with `trusted: false` | Stop. The template has hooks you have not trusted, so the command without `--dry-run` reports the same and changes nothing. [Review the hooks](template-hooks.md), then trust the template or add `--trust`. |
| 4 | `questions` | Add an answer for each question in `schema` to the document and probe again. Keep the earlier answers. |
| 1, 2 or 5 | `error` | Read `message`. Nothing was written. |

`schema` lists only open questions and sets `additionalProperties` to `false`. A question appears again with a sentence in `errors` when the template rejects its answer, whether you supplied it or an earlier update recorded it. That includes an invalid document answer, even when `--input` or the default file also provides the document. Answering one question can open another, so repeat until you get `planned`. When every open question is optional, the update takes the defaults and does not ask, with two exceptions: an optional answer the template rejects needs a correction, or `null` to leave it empty, and a question that a new template version adds for its parts needs a selection, which can be an empty list.

Toha refuses an answers document that answers an unknown question, or one the update skips, with an `error` of kind `input` that names the questions. Remove those answers and retry. Recorded answers to skipped questions need no change.

## Move to an older template version

When the template declares a lower version than the entry records, the update
or baseline is a downgrade. Toha checks this once it has selected the entry
and, for `--update`, rebuilt the merge base from the recorded revision, which
renders the old template without running hooks. The check comes before the new
template's questions, render, hooks or any stage, so `--dry-run` checks it too.
An upgrade, the same version or a template without a version proceeds as
usual.

In a terminal, Toha shows both versions and asks you to confirm; the default
is no:

```sh
toha apply https://example.invalid/templates/note ./project --update
```

Declining prints `Template downgrade declined.` and changes nothing.

Scripts and stages never prompt. Confirm the downgrade with
`--allow-downgrade`:

```sh
toha apply https://example.invalid/templates/note ./project --update --answers answers.json --allow-downgrade
```

Without the flag, `--answers` returns an `error` document of kind `input` that
names both versions and the command to retry. A stage records the confirmation
with both versions:

```sh
toha stage https://example.invalid/templates/note ./project --update --async --allow-downgrade
toha continue ./project answers.json
toha apply ./project
```

`continue` and `apply` never ask again, but they compare the versions again
each time. If the new template's `version` changes after you stage, for example
because you edited a folder template, a change that is still a downgrade needs
a new confirmation: abort and stage again with `--allow-downgrade`. A change to
the same or a higher version needs none. If the installed entry changes, the
stage no longer matches the record and you stage again, as for any staged
update. Confirming a downgrade does not skip trust, conflict or drift checks.

## Keep every reader on Toha 0.6.0 or later

When any entry records a version, its template reads `toha_template_version`
or `toha_previous`, or an update keeps a skipped answer for the next update, Toha writes `.toha.json` with the line 2 schema, which
adds `template_version` and `render_inputs`. The line applies to the whole
file, so every target in the repository then needs Toha 0.6.0 or later, even
targets whose templates declare no version. Toha 0.5.x reports
`applied record fails its schema at /$schema` for such a file; upgrade Toha and
retry with the record unchanged.

`render_inputs` keeps what an update needs to render the previous result again,
such as the previous version or answers the template read, or the recorded answer a skipped question used. Toha replaces it on each update, so it never holds more than the previous application.
A folder template has no revision to render again, so its entries keep no
`render_inputs`.

## Add or remove parts

A template can mark one `multiselect` question with `parts: true`. Its options
name the parts. The template uses that answer in file bodies, paths, conditions,
injections and hooks. For example:

```yaml
interview:
  - id: targets
    type: multiselect
    parts: true
    prompt: Select parts
    options: [core, extra]
    default: [core]
```

Add or remove parts with repeatable flags:

```sh
toha apply https://example.invalid/templates/note ./project --update --with extra
git -C ./project add .
git -C ./project commit -m "Add extra part"
toha apply https://example.invalid/templates/note ./project --update --without extra
```

On a fresh apply, the flags change the question's default; `--like` uses the
seed application's parts. On an update, they change the recorded selection when
the applied revision had a part question. Without flags, updates replay that
selection, including an empty selection. A part question first added by the new
revision is asked; `--with` and `--without` change its default instead.
`--reanswer` asks the part question again unless a part flag settles it. Do not
also answer that question in an answers document when a part flag is present.

Selections render in option order. Unknown parts, a part named by both flags,
and flags on a template without a part question are usage errors. The settled
answer must meet the question's required, minimum and maximum constraints.

Removing a part deletes its unmodified whole files. An edited file has a
modify/delete conflict. Shared files merge through the same three-way update;
injections retract their owned content and then release the path. Commit the
result and `.toha.json`. Scripted results include `application.parts_added` and
`application.parts_removed`, plus `prior_revision` and `resolved_revision`.
Person summaries show the same information. Staging preserves the flags and
the selection they change.

## Re-baseline an application

Use `--baseline` to adopt a project against an empty merge base:

```sh
toha apply ./note-template ./project --baseline --answers answers.json
```

Use this command when there is no applied record, when the recorded revision is
unavailable, or when an unversioned folder template cannot be rendered again.
A baseline that replaces an entry does not reuse its answers, even for a skipped question, but the template
sees that entry's version and answers as `toha_previous.version` and `toha_previous.answers`, and a lower incoming
version needs confirmation as described above. Replace a folder template's
entry this way.
A repository with old snapshot refs also re-baselines this way. Toha does not
read or migrate those refs. Resolve any conflicts, commit the re-baselined files
and record, and check the result before removing old refs.

Inspect the old refs with Git:

```sh
git -C ./project for-each-ref --format='%(refname)' refs/toha/snapshots/
```

To remove one, pass its full name from that list to Git:

```sh
git -C ./project update-ref -d refs/toha/snapshots/<id>
```

Replace `<id>` with the actual ref suffix. This deletes that local ref; it does
not remove a ref from a remote repository.

## Seed another application

`--like` selects the target of an application of the same source:

```sh
toha apply ./note-template ./project/src/second --like src/first --answers answers.json
```

A bare `--like` in a terminal lists applications to choose from; see [Generate into project subpaths](generating-into-subpaths.md) for the full `--like` workflow. Read or edit `.toha.json` directly to inspect or remove entries. For the complete field specification, see [Applied record](applied-record.md) or download the schemas ([line 1](definitions/applied-record.1.schema.yml) and [line 2](definitions/applied-record.2.schema.yml)) and a sample [answers.json](examples/answers.json) document. Validate a record against the line its `$schema` names.
