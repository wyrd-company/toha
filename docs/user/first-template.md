---
title: Build your first template
order: 2
product: toha
relationships:
  describes: toha
  references:
    - template-format
    - command-line-interface
---

In this tutorial, we build a small note template, preview and apply it inside a Git repository, edit the generated file, and update the project without losing our edit.

![Creating a project from the first template and updating it](assets/first-template.gif)

Before we start, make sure `toha` and `git` are installed. If you have not installed Toha yet, follow [Install Toha](install.md).

## 1. Create the template folder

We start with a template folder named `first-template` containing a `template.yml` definition and one file inside `template/`. Download the ready-made files ([template.yml](examples/first-template/template.yml) and [note.txt](examples/first-template/template/note.txt)) into this layout, or create them with the commands below:

```sh
mkdir -p first-template/template
```

Save this in `first-template/template.yml`:

```yaml
name: note
version: 1.0.0
description: Create a titled note with an optional summary

interview:
  - id: title
    type: text
    prompt: Note title
    required: true
    validate:
      min: 3
      max: 80

  - id: topic
    type: text
    prompt: Topic
    default: General

  - id: include_summary
    type: confirm
    prompt: Include a summary?
    default: false

  - id: summary
    type: multiline
    prompt: Summary
    when: include_summary
```

Now save this in `first-template/template/note.txt`:

```jinja
# {{ title }}

Topic: {{ topic }}
{% if include_summary %}

## Summary

{{ summary }}
{% endif %}
```

Each `{{ ... }}` placeholder reads the answer to the matching question `id` in `template.yml`. To see how `template.yml` fields and Jinja syntax fit together, read [How templates are structured](templates.md).

## 2. Put the template in a Git repository

Toha updates projects by re-rendering the exact template commit recorded in `.toha.json`. Let us put `first-template` in a local Git repository so we can update our generated project later:

```sh
git -C first-template init -b main
git -C first-template add .
git -C first-template commit -m "Initial note template"
```

## 3. Preview and apply the template

Now let us create a target Git repository named `notes` and preview what Toha will write without changing any files:

```sh
mkdir notes
git -C notes init -b main
toha apply "file://$PWD/first-template" ./notes --dry-run
```

At the prompts, enter `Weekly notes` for **Note title**, `Planning` for **Topic**, and `n` for **Include a summary?**. Toha prints the resolved revision summary and the planned file without writing it (your local commit hash will differ):

```text
Prior revision: unversioned
Resolved revision: <commit-hash>
Parts added: none
Parts removed: none
create note.txt
```

Because `--dry-run` does not write files or save answers, let us now run the real apply and enter the same answers:

```sh
toha apply "file://$PWD/first-template" ./notes
```

Toha writes `notes/note.txt` and records the application in `notes/.toha.json`:

```text
note.txt
Prior revision: unversioned
Resolved revision: <commit-hash>
Parts added: none
Parts removed: none
saved applied record .toha.json
```

Let us inspect the generated file:

```sh
cat notes/note.txt
```

```text
# Weekly notes

Topic: Planning
```

## 4. Commit the project and make a local edit

Commit both the generated file and `.toha.json` so Toha has a clean starting point for updates:

```sh
git -C notes add .
git -C notes commit -m "Apply note template"
```

Now add a line of our own to `notes/note.txt` and commit that edit:

```sh
printf "\nAction items:\n- Share roadmap\n" >> notes/note.txt
git -C notes add note.txt
git -C notes commit -m "Add local action items"
```

## 5. Update the template and keep our edit

Suppose we improve the template by raising its version to `1.1.0` and adding a status line at the top of `note.txt`. Update `first-template/template.yml` so `version:` is `1.1.0`, and update `first-template/template/note.txt`:

```jinja
# {{ title }}

Status: Active
Topic: {{ topic }}
{% if include_summary %}

## Summary

{{ summary }}
{% endif %}
```

Commit the template change:

```sh
git -C first-template add .
git -C first-template commit -m "Add status line"
```

Now run `--update` on `notes`:

```sh
toha apply "file://$PWD/first-template" ./notes --update
```

Toha replays our recorded answers (`Weekly notes`, `Planning`, `false`), merges the new template revision with our committed file, and updates `.toha.json`. Inspect `notes/note.txt`:

```sh
cat notes/note.txt
```

```text
# Weekly notes

Status: Active
Topic: Planning


Action items:
- Share roadmap
```

Notice that Toha added `Status: Active` from version `1.1.0` while keeping our `Action items` section intact.

## What we built and next steps

We created a versioned Toha template, previewed and applied it into a Git repository, committed a local edit, and updated the project cleanly with `--update`.

- Read [How templates are structured](templates.md) to understand template layout, static data, and `!include`.
- Follow [Ask questions in a template](template-interviews.md) to add choice, document, and repository questions.
- Follow [Update generated projects](updating-projects.md) for parts, downgrades, and re-baselining.
- Look up every CLI flag and exit code in [Command line](command-line.md) and every `template.yml` field in [Template format](template-format.md).
