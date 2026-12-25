---
title: Jinja rendering and context values
order: 16
product: toha
relationships:
  describes: toha
  references: template-format
---

Toha uses [MiniJinja](https://docs.rs/minijinja/latest/minijinja/) to render
text and evaluate expressions. MiniJinja follows the
[Jinja template language](https://jinja.palletsprojects.com/en/stable/templates/).
This page explains the values and additions available inside a Toha template.
The linked language guides cover loops, conditions, filters, and other general
Jinja syntax.

## Where values come from

A template can define static values under `data`:

```yaml
data:
  category: personal
  priorities: [ low, normal, high ]
```

Each top-level key is a Jinja variable. Interview question answers and
computed values also become variables. For example, after asking a question
with `id: title`, a generated file can contain:

```jinja
# {{ title }}
Category: {{ category }}
```

If the answer to `title` is `Weekly notes`, the first line becomes
`# Weekly notes`. `category` comes from `data`.

Top-level `data` keys, question ids, and computed ids share one namespace.
They must each match the same identifier pattern: start with a lowercase
letter or underscore, followed by lowercase letters, digits, or underscores.
No two can have the same name. A name introduced in the interview is available
to later nodes and to file rendering.

## Text templates and typed expressions

Use `{{ ... }}` when a field or file needs text. Toha renders string fields,
file contents, and each file path segment as text:

```yaml
prompt: "File name for {{ title }}"
path: "notes/{{ title | kebab }}.txt"
```

Some fields need a boolean, number, or list instead of text. For those fields,
you can supply a literal value or a quoted Jinja expression that returns the
right type:

```yaml
required: true
when: include_summary
options: "priorities | sort"
```

`when`, `computed`, and `format` are always expressions. Write the expression
directly, without `{{ ... }}`. For example, `when: include_summary` uses a
boolean value, while `prompt: "Summary for {{ title }}"` renders text.

## Case filters

Toha adds six case filters. The input `Weekly Notes` produces these results:

| Filter | Result |
| --- | --- |
| `kebab` | `weekly-notes` |
| `snake` | `weekly_notes` |
| `camel` | `weeklyNotes` |
| `pascal` | `WeeklyNotes` |
| `constant` | `WEEKLY_NOTES` |
| `title` | `Weekly Notes` |

Use them in text templates, expressions, or generated file names. For example,
`{{ title | kebab }}.txt` produces `weekly-notes.txt`.

## JSON and YAML output

`tojson` serializes a value to compact JSON. Pass an indent when you want
formatted JSON. `toyaml` serializes a value as YAML without a leading `---` or
a final document newline, so you can place it inside a larger file.

```jinja
JSON: {{ priorities | tojson }}
YAML:
{{ priorities | toyaml | indent(2) }}
```

Object keys appear in sorted order. If a value itself ends with a newline,
`toyaml` preserves that newline.

## The interview time

`now()` returns the instant captured when the interview started. Use
`dateformat` to format it in that instant's time zone:

```jinja
Created: {{ now() | dateformat }}
Year: {{ now() | dateformat('%Y') }}
```

Without an argument, `dateformat` uses `%Y-%m-%d`. Its format string uses
[strftime syntax](https://docs.rs/jiff/latest/jiff/fmt/strtime/index.html#conversion-specifications).
The same interview instant is used throughout one run, so several calls to
`now()` agree.

## Toha context values

Toha supplies seventeen reserved variables before the first question. Each name
begins with `toha_` and is present at every render surface — questions, computed
values, messages, hooks, file paths, and file bodies. An unavailable value is
Jinja `none` (never undefined). These names are reserved: a `data` key, question
id, computed id, or `each` binding may not reuse one, but other `toha_` names
remain free.

| Name | Type | Value |
| --- | --- | --- |
| `toha_target_name` | string or none | Final component of the target directory; `none` for a filesystem root or non-Unicode name. |
| `toha_template_name` | string | Short name from the selected `template.yml`. |
| `toha_template_formal_name` | string | Stable formal name of the selection, never an alias or short spelling. |
| `toha_template_aliases` | list of strings | Effective aliases of a selected named template in registry order; `[]` for a folder, Git address, or bundled selection. |
| `toha_template_source` | string or none | Source of the selected named entry; `none` when the selection has no registry entry. |
| `toha_host_os` | string | Lowercase OS name from Rust's target vocabulary, such as `linux`. |
| `toha_host_arch` | string | Architecture from Rust's target vocabulary, such as `x86_64`. |
| `toha_host_os_name` | string or none | Linux `/etc/os-release` `NAME`; `none` elsewhere or when unavailable. |
| `toha_host_os_id` | string or none | Linux `/etc/os-release` `ID`; `none` elsewhere or when unavailable. |
| `toha_host_os_id_like` | list of strings | Linux `/etc/os-release` `ID_LIKE`, split on whitespace; `[]` elsewhere or when unavailable. |
| `toha_is_admin` | boolean | Whether the run has effective administrative authority. |
| `toha_is_interactive` | boolean | Whether the originating driver could prompt a human. |
| `toha_env_user` | string or none | Captured user name. |
| `toha_env_hostname` | string or none | Captured host name. |
| `toha_env_editor` | string or none | Captured `EDITOR`. |
| `toha_env_shell` | string or none | Captured `SHELL`. |
| `toha_env_visual` | string or none | Captured `VISUAL`. |

```jinja
{% if toha_is_interactive %}
Preparing {{ toha_template_name }} for {{ toha_target_name }}.
{% endif %}
{% if toha_env_editor is not none %}
editor = {{ toha_env_editor }}
{% endif %}
```

### The trusted environment values

The five `toha_env_` values — user, host name, editor, shell, and visual — are
the only values read from the environment, and only under trust. Before it asks
a question, `stage` analyzes every Jinja surface. If any of them can be
referenced, `stage` records nothing and refuses until you re-run with `--trust`:

```sh
toha stage sample ./output --async
```

Pass `--trust` once to record all five environment values even before a reference exists:

```sh
toha stage sample ./output --async --trust
```

Later batches reuse the recorded decision and values, so `continue` has no trust flag:

```sh
toha continue ./output answers.json
```

`apply` with a template grants the same access through an explicit `--trust` or a
current registry approval that matches the template's reviewed hooks. `continue`
never re-reads the environment: it replays the recorded snapshot, so changing
`EDITOR` or the host between batches does not change a value. A template folder
edited after staging renders its current bytes under the recorded decision: with
no grant a newly added `toha_env_` reference is `none`; with a grant it reads the
recorded value.

A staged interview created before these values existed keeps the earlier
behavior: none of the seventeen names are injected, reserved, or shown by
`debug()`.

## Template versions

Two more variables describe the template's release and the application an
update replaces. They reach the same render surfaces as the context values,
including partials.

| Name | Type | Value |
| --- | --- | --- |
| `toha_template_version` | string or none | The `version` this template declares; `none` when it declares none. |
| `toha_previous` | object | The application this run replaces. `toha_previous.exists` is true when there is one; `toha_previous.version` is its recorded version, or `none`; `toha_previous.answers` is its recorded answer map. |

A fresh apply, a new target seeded by `--like`, and a first `--baseline` with no
existing entry have no previous application: `toha_previous.exists` is false,
`toha_previous.version` is `none` and `toha_previous.answers` is empty. An update reads the entry it merges from. A
`--baseline` that replaces an entry reads that entry, although it does not
reuse its answers. An entry recorded without a version, even one with no
answers, has `exists` true and `version` `none`.

Compare versions with the `version_before` filter. It is true only when the
value has lower SemVer precedence than the threshold, and false for `none`:

```jinja
{% if toha_previous.version | version_before("2.0.0") %}
Run `task migrate` to move settings from the 1.x layout.
{% endif %}
```

This condition matches `1.4.0` and `2.0.0-rc.1`, but not `2.0.0+local`,
`2.0.0` or `10.0.0`. An invalid version string, an undefined value or an invalid
threshold is a template error. Ordinary comparison such as `"10.0.0" <
"9.0.0"` compares text, not versions.

In your first versioned release, reach installations made before you declared
a version with `toha_previous.exists`, because they have no previous version:

```jinja
{% if toha_previous.exists and (toha_previous.version is none or (toha_previous.version | version_before("2.0.0"))) %}
Run `task migrate` to move settings from the 1.x layout.
{% endif %}
```

A fresh apply skips it, because it has no previous application.

Plan how long migration output lives. The next update, even at the same
version, sees this release as the previous one, so the condition becomes false.
A file or line rendered only by such a condition disappears or changes on that
update, and an edit to it conflicts. Use an `after-apply` message for one-time
instructions, and an interview answer for output the project keeps.

### Answers from the previous application

`toha_previous.answers` holds the answers the replaced entry recorded, as they were given: before this run's answers, formatting, configured defaults or `--reanswer`. Use it to give one-time instructions about a setting your template no longer asks for:

```yaml
messages:
  after-apply: "{% if 'level' in toha_previous.answers %}Move off the {{ toha_previous.answers.level or 'unset' }} level.{% endif %}"
```

The test `'level' in toha_previous.answers` is true only when the immediately preceding entry recorded `level`, even as an explicit null, which this example shows as `unset`. It is false for a fresh apply, for an entry whose interview skipped `level`, and for an entry written after an earlier release removed the question, because none of them recorded the key. An optional question that was asked and left without an answer or a default is recorded too, as null, or as an empty list for a `multiselect` or looped `text`, so the test is true; here the message shows `unset`. The update that shows the message writes an entry without `level`, so the next update is silent. A retired answer and a recorded document answer stay readable; parts, computed values, hook results and context values are not in the map. The answers never answer a question, and Jinja text in them is data.

A template that can read `toha_previous.answers`, or the whole `toha_previous` object, keeps a copy of the previous answers in the applied record until the next update replaces the entry, so a later update can rebuild this render. Reading only `toha_previous.version` or `toha_previous.exists` keeps no answers.

### Skipped questions during an update

An update also offers the recorded answers to the interview, so a question that `when` now skips takes the recorded answer instead of its `default` for that one update. The new entry records no answer for the skipped question, so the next update uses the `default`, and turning the question back on asks it afresh with the current default. A fresh apply ignores an answer you supply for a skipped question and warns that it was not used.

When a file, path, message or other template text can read the skipped question, the applied record keeps the replayed value for one update so the next update can rebuild this render. This also covers reads through a computed value, macro, partial or alias. Prefer `toha_previous.answers` in new templates: it states the intent and never changes what the interview asks.

Once a template declares `version`, these two names are reserved: a `data` key,
question id, computed id, `each` binding or hook result may not reuse them. A
template without `version` that already uses either name keeps its own value.

## Hook results

A hook with an `id` adds a variable — its result — to a narrow set of later
surfaces only: a later top-level hook's `when`, `run[1..]`, `args`, or `cwd`,
and `messages.after-apply`. Unlike answers and context values, a hook result is
not available to questions, files, file paths, `before-apply`, or an interview
hook, because it does not exist until the hook runs after files are written.

Its value is the object `{exit_code, stdout, stderr}`, read as `lint.exit_code`,
`version.stdout`, and so on. Each field is `none` until the hook runs; a
producer that never ran leaves all three `none`, so `version.exit_code is none`
tests whether it ran. A stream is present only when the hook declares it in
`capture`.

With `parse: json`, the `id` is the parsed value itself — `pkg.name`, `pkg[0]`,
a scalar, or `none` for JSON `null` — and the execution metadata moves to the
`status-id`, which holds `exit_code`, `stdout`, `stderr`, and `parsed`. See
[Run hooks and show messages](template-hooks.md) for the full rules and
examples.

## Supported Jinja features

Toha includes MiniJinja's built-in filters, tests, and functions, the `tojson`
filter, macros (`{% macro %}` and `{% call %}`), and loop controls
(`{% break %}` and `{% continue %}`). A macro is visible only in the value
that defines it. `{% include %}` is available in rendered **file bodies only**,
described under Partials below. Jinja `import`, `from ... import`, and
`extends` are unavailable everywhere.

## Partials

A rendered file body can pull in another file inside the template root with
`{% include %}`:

```jinja
{% include "partials/frontmatter.md" %}
# {{ title }}
```

The included file is a **partial**. Includes work in rendered file bodies only —
source-tree files and `files:` rule sources. They do nothing in prompts,
defaults, `when`/`computed`/`format`/`options` expressions, target path
segments, apply messages, or hook fields; a `{% include %}` written on one of
those surfaces is reported as unavailable outside file bodies.

The rules an author needs:

- **The name is a `/`-separated path relative to the template root.** It can
  name a root-level file (`"notice.txt"`), a file in any nested directory
  (`"shared/legal/license.inc"`), or a file with any extension. There is no
  required `partials/` prefix or directory allowlist; `partials/` is only a
  convention. The name is the same string in every file that includes it; it is
  not resolved relative to the including file.
- **A partial sees the same variables** — answers, `data`, computed values, and
  the `toha_` context values — as the file that includes it. `with context` and
  `without context` are accepted but change nothing.
- **A partial placed outside the source subdirectory is pulled in but never
  emitted** as its own output file. A partial inside the source subdirectory is
  emitted like any other source file unless an `ignore` glob excludes it.
- **The target is a string literal or an ordered literal list of strings.**
  Computed names, and lists holding a computed or non-string item, are rejected.
  A list selects the first candidate that exists, in author order; an earlier
  missing name is a fallback. If no candidate exists the include fails, unless
  `ignore missing` is present, which renders empty text. An empty list also
  renders empty text. `ignore missing` suppresses only the all-not-found result;
  an escape, symlink, unreadable, non-UTF-8, syntax, nested-include, or cycle
  error still fails.
- **Includes are confined to the template root.** Absolute names, `..`
  traversal, backslash separators, and symlinked partials are refused. A partial
  may itself include others; a cycle is reported by name.
- **Includes resolve when the template loads**, so a missing partial, an escape,
  or a variable reached only through a partial is reported before the interview
  begins.

`template.yml` and every document loaded through its YAML `!include` tag receive **no** Jinja include processing: they are configuration, parsed as data, never a render surface. A file's role — body or configuration — follows how it is referenced, not its extension, so a generated `.yml` or `.yaml` file in the source tree (or named as a `files:` `source:`) is a file body and does get includes. Naming a configuration document as a partial target simply inlines its literal bytes; it does not parse or process it. Toha's YAML `!include` tag is a separate feature for composing configuration data and is unchanged.

Download a complete partials example: [template.yml](examples/includes/template.yml), [partials/header.txt](examples/includes/partials/header.txt), [notice.txt](examples/includes/notice.txt), [shared/legal/license.inc](examples/includes/shared/legal/license.inc), and [template/note.txt](examples/includes/template/note.txt).
