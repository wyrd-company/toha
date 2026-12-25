---
title: How templates are structured
order: 15
product: toha
relationships:
  describes: toha
  references: template-format
---

A Toha template is a directory containing `template.yml` at its root, a source subdirectory of files to render, and any optional support files such as partials, scripts, vendored schemas, or data files. If you want to build and apply one step by step first, follow [Build your first template](first-template.md).

## Template layout

```text
note-template/
├── template.yml
└── template/
    └── note.txt
```

`template.yml` declares the template's identity, optional version, static data, interview nodes, file and directory rules, injections, hooks, and messages. Every field is specified in [Template format](template-format.md).

## Short name, formal name, and description

Every `template.yml` requires `name`. This is the **short name** Toha displays when listing installed templates. It uses lowercase letters and digits separated by single hyphens, such as `meeting-note`.

`description` is optional text summarizing what the template generates:

```yaml
name: meeting-note
description: Create a note with a title and optional summary
```

Toha tracks the template's location as its **formal name**, separately from its short name. See [Manage installed templates](templates-management.md) for formal names, Git addresses, and aliases.

## Template versions

Declaring `version` records which release of a template a project uses. Write one full [SemVer 2.0.0](https://semver.org/spec/v2.0.0.html) version with no leading `v`, range, or wildcard:

```yaml
name: meeting-note
version: 2.1.0
```

Prerelease and build metadata, such as `2.1.0-rc.1` or `2.1.0+build.5`, are preserved verbatim. Toha never infers a version from a Git tag or commit, so a template without `version` has an unknown version even at a tagged commit. Raise `version` explicitly when you publish a change.

Each entry in `.toha.json` records the template's version. An update or baseline that would replace an installed entry with a lower version asks for downgrade confirmation first; see [Update generated projects](updating-projects.md). Templates can also inspect the incoming and previous versions and previous answers to emit migration notices; see [Template versions](template-jinja.md#template-versions) and [Answers from the previous application](template-jinja.md#answers-from-the-previous-application).

Toha 0.5.1 and earlier reject `version` as an unknown field. Upgrade every `toha` CLI and Rust library consumer to 0.6.0 or later before declaring `version`.

## Source directory

By default, Toha renders every file inside the `template/` subdirectory into the target at the same relative path, rendering both path segments and file contents. Set `source` when your files live in another subdirectory relative to the template root:

```yaml
name: meeting-note
source: files
```

`source: .` uses the entire template root while automatically excluding `template.yml` itself. Combine `source: .` with `ignore` to keep support files out of generated projects; see [Generate files and directories](template-files.md).

## Static data and `!include`

Define static variables under `data` when questions or files need constants that do not come from the interview:

```yaml
data:
  category: personal
  priorities: [ low, normal, high ]
```

Each top-level key becomes a Jinja variable sharing the same identifier namespace as question ids and computed ids. Values can be strings, numbers, booleans, arrays, or objects.

For larger data structures, store them in a file inside the template root and load them with the YAML `!include` tag:

```text
note-template/
├── template.yml
├── data/
│   └── priorities.yml
└── template/
    └── note.txt
```

```yaml
data:
  priorities: !include data/priorities.yml
```

The included path is relative to the template root and cannot escape it. `!include` works on any value in `template.yml`, parsing `.yml` and `.yaml` as YAML, `.json` as JSON, and `.toml` as TOML. This is configuration composition and is separate from Jinja's `{% include %}` for file-body partials in [Jinja rendering and context values](template-jinja.md#partials).

## How the authoring pieces fit together

- Collect typed input with [Ask questions in a template](template-interviews.md).
- Add groups, conditions, computed values, messages, and flow gates with [Control interview flow](template-flow.md).
- Render source files, `directories`, `files` loops, and user-editable sections with [Generate files and directories](template-files.md).
- Modify existing files with [Inject into existing files](template-injection.md).
- Run post-apply commands and show messages with [Run hooks and show messages](template-hooks.md).
- Download validated example templates to inspect or run: the starter note ([template.yml](examples/first-template/template.yml), [note.txt](examples/first-template/template/note.txt)), conditional branching ([template.yml](examples/branching/template.yml), [themes.yml](examples/branching/data/themes.yml), [result.txt](examples/branching/template/result.txt)), and generated files ([template.yml](examples/generated-files/template.yml), [task.yml](examples/generated-files/parts/task.yml), [summary.txt](examples/generated-files/template/summary.txt), [banner.txt](examples/generated-files/template/assets/banner.txt)).
