---
title: How Toha works
order: 1
product: toha
relationships:
  describes: toha
---

Toha generates and updates projects and files from templates through a single interview engine shared by terminal users, scripts, agents, and Rust library callers. A template declares questions in `template.yml`, renders file paths and contents with Jinja, computes a file plan before writing (previewable with `--dry-run` or `stage`), and records each application in `.toha.json` so later updates keep your edits.

![Toha terminal demo showing interactive and staged interviews](assets/demo.gif)

## One interview across four routes

Every caller runs the same validation, conditional branching, and planning rules:

- **Interactive terminal:** `toha apply <TEMPLATE> <PATH>` prompts in the terminal and writes files after completion.
- **Staged agent sessions:** `toha stage <TEMPLATE> <PATH> --async` emits one batch of questions as JSON Schema, `toha continue` submits answers step by step, and `toha apply <PATH>` writes the finished result.
- **One-shot scripts:** `toha apply <TEMPLATE> <PATH> --answers <FILE>` evaluates the interview without staging and writes one JSON result document to standard output.
- **Rust library:** `toha` with `default-features = false` embeds the interview engine, file planner, and update workflow directly in another program.

## Plan before writing and explicit trust

Toha computes the full file, injection, and hook plan in memory before writing to disk. A plain `apply` never overwrites an existing whole file without `--force` (`--update` merges template changes into existing files, and `inject` rules edit only their owned regions), and template hooks never run unless you explicitly pass `--trust` for one run or approve the template's executable surface in your user registry.

The binary ships an offline bundled template named `toha-demo` so you can preview or apply a template with nothing installed. `toha-demo` is a reserved fallback name: installing or aliasing another template as `toha-demo` takes precedence. Toha also embeds agent guidance readable with `toha skills list` and `toha skills view <name>`.

## Where to go next

- Follow [Install Toha](install.md) to install the CLI or add the Rust crate.
- Walk through [Build your first template](first-template.md) to create, apply, and update a template end to end.
- Read [How templates are structured](templates.md) to understand `template.yml`, static data, and versioning.
- Follow [Run an interview from Rust](rust-library-tutorial.md) to embed the Rust library.
- Look up every command and flag in [Command line](command-line.md).
