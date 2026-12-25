---
title: How Jinja rendering and context work
order: 16
product: toha
relationships:
  describes: toha
  references: template-format
---

Toha uses [MiniJinja](https://docs.rs/minijinja/latest/minijinja/) to render text and evaluate expressions, following the [Jinja template language](https://jinja.palletsprojects.com/en/stable/templates/). This page explains how Toha's variable scopes, expressions, trust snapshots, upgrade built-ins, and file-body partials fit together. For the full lookup tables of case filters, helper functions, and every reserved `toha_` variable, see [Jinja filters, functions, and context](jinja-reference.md).

## Shared variable namespace

Top-level `data` keys, question ids, and computed ids share one flat namespace. Every identifier starts with a lowercase letter or underscore and contains only lowercase letters, digits, or underscores. No two declarations can share a name, and a name introduced in the interview is visible to every later node and to file rendering.

## Text templates and typed expressions

Toha chooses template rendering or expression evaluation based on the field's type:

- **Text templates** use `{{ ... }}` and always render to a string. File contents, path segments, `prompt`, `description`, `placeholder`, `messages`, and hook arguments are text templates.
- **Typed expressions** are evaluated directly without `{{ ... }}` and follow the type required by their field: `when` is evaluated for truthiness; `required` returns a boolean; `validate.min`, `validate.max`, and `loop` bounds return an integer; `options` returns a list of strings; `format` returns the same type as the answer it transforms (a boolean for `confirm`, a list of strings for `multiselect`, or a string for text/select/loop items); `computed` returns any answer value (including strings, booleans, numbers, or lists); and `default` returns the type matching its question. `when`, `computed`, and `format` are always expressions; `required`, `options`, `default` (for non-string answers), and `validate`/`loop` bounds accept either a YAML literal or a quoted expression.

## Context values and trusted environment snapshots

Before the first question, Toha injects seventeen reserved `toha_` variables covering the target directory name, template identity, host OS/architecture, privilege/interactivity flags, and five environment values (`toha_env_user`, `toha_env_hostname`, `toha_env_editor`, `toha_env_shell`, `toha_env_visual`). See [Reserved `toha_` context variables](jinja-reference.md#reserved-toha_-context-variables) for the complete table.

The five `toha_env_` values are the only context values read from the process environment, and Toha captures them only under trust. Before asking a question, `stage` scans every Jinja surface; if any surface references a `toha_env_` variable without `--trust`, `stage` refuses and records nothing until you re-run with `--trust`. Passing `--trust` on `stage` captures all five values once into the staged record, and `continue` replays that snapshot without re-reading the environment so later environment changes cannot alter an in-progress interview. A direct `apply` grants the same access through `--trust` or a matching registry approval.

Staged interviews created before context values existed keep their legacy namespace: none of the seventeen names are injected or reserved.

## Template versions

When a template declares `version`, Toha exposes `toha_template_version` and `toha_previous` on every render surface so authors can detect upgrades and show one-time migration guidance. See [Version built-ins](jinja-reference.md#version-built-ins) for their types and `version_before` semantics.

A fresh apply, a new target seeded by `--like`, and a first `--baseline` with no existing entry have no previous application (`toha_previous.exists` is `false`, `toha_previous.version` is `none`, and `toha_previous.answers` is empty). An update or replacing `--baseline` populates `toha_previous` from the entry it replaces. Use `version_before` instead of string comparison so `"10.0.0"` is not sorted below `"9.0.0"`.

When a template declares `version` for the first time, installations created before `version` was declared have `toha_previous.exists` true and `toha_previous.version` set to `none`, so `version_before` evaluates to `false` for them. To include those earlier unversioned installations in an upgrade check, test for `none` explicitly: `toha_previous.exists and (toha_previous.version is none or (toha_previous.version | version_before("2.0.0")))`.

Plan how long migration output lives: the next update sees the new release as the previous one, so a version-gated block in a generated file disappears or changes on the next update and can conflict with local edits. Prefer `messages.after-apply` for one-time migration instructions and interview answers for content the project keeps.

### Answers from the previous application

`toha_previous.answers` holds the raw answers recorded by the replaced entry before the current run's answers, formatting, configured defaults, or `--reanswer`. Testing `'level' in toha_previous.answers` is true only when the immediately preceding entry recorded `level`, including an explicit `null` for an optional unanswered question. Retired answers and recorded documents stay readable; parts, computed values, hook results, and context values are not in the map.

Whenever a template can read `toha_previous.answers` (or the whole `toha_previous` object), Toha stores a copy of the previous answers in `.toha.json`'s `render_inputs` until the next update replaces the entry so that future updates can reproduce the exact merge base. Reading only `toha_previous.version` or `toha_previous.exists` stores no answers.

### Skipped questions during an update

During an update, a question skipped by `when` reuses its recorded answer once instead of its `default`, and the new entry drops that answer so the following update falls back to the template's default. When a compiled surface can read that skipped question (directly or through a computed value, macro, partial, or alias), Toha saves the replayed value in `render_inputs.skipped` for one update so the next update can reconstruct the merge base. Prefer `toha_previous.answers` in new templates because it makes migration reads explicit without altering interview behavior.

Once a template declares `version`, `toha_template_version` and `toha_previous` are reserved and cannot be reused by `data`, questions, computed nodes, `each` bindings, or hook results.

## Hook results

A hook with an `id` exposes its execution result only to later top-level hooks (`when`, `run[1..]`, `args`, `cwd`) and `messages.after-apply`, never to questions, files, paths, `before-apply`, or interview hooks, because hooks run only after files are written. Hook results exist for one apply only and are never written to `.toha.json`. See [Run hooks and show messages](template-hooks.md) for the workflow and [Hook result variables](jinja-reference.md#hook-result-variables) for the field shapes.

## Partials

Rendered file bodies (source-tree files and `files:` rule sources) can pull in shared files inside the template root with `{% include %}`:

```jinja
{% include "partials/header.txt" %}
# {{ title }}
```

Partials are resolved at template load time so missing files, path escapes (`..`, absolute paths, backslashes, symlinks), cycles, and variable references inside partials are checked before the interview starts. Include paths are always `/`-separated relative to the template root (not the including file). Keep reusable partials outside the template's source directory (for example under `partials/`) so they are not also emitted as output files; see [Supported MiniJinja features and partials](jinja-reference.md#supported-minijinja-features-and-partials) for the full resolution, fallback-list, `ignore missing`, and emission rules.

`template.yml` and files loaded through its YAML `!include` tag are configuration data and never run Jinja `{% include %}` processing. A generated `.yml` file inside the source tree is a file body and does support partials. Download a complete partials example: [template.yml](examples/includes/template.yml), [partials/header.txt](examples/includes/partials/header.txt), [notice.txt](examples/includes/notice.txt), [shared/legal/license.inc](examples/includes/shared/legal/license.inc), and [template/note.txt](examples/includes/template/note.txt).
