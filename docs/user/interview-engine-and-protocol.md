---
title: Interview engine, protocol, and library boundaries
order: 32
product: toha
relationships:
  describes: toha
  references:
    - interview-protocol
    - applied-record
---

Toha separates its pure interview and planning core from the drivers that collect input and perform I/O. Terminal prompts, staged agent sessions, one-shot scripts, and Rust library callers all execute the same interview state machine, validation rules, and file planner.

## One state machine across every route

An interview moves forward in batches. A batch contains every active question up to the first unanswered dependency — for example, a later question whose `when` condition, `prompt`, `default`, or `options` reads an earlier answer.

- **Person route (`toha apply <TEMPLATE> <PATH>` or `toha stage <TEMPLATE> <PATH>` without `--async`):** prompts interactively in a terminal. `toha apply` computes the plan before writing and writes files straight after the last answer unless you pass `--dry-run`; `toha stage` saves the staged answers without writing files so you can inspect or apply them later.
- **Agent route (`toha stage --async`, `toha continue <PATH> <FILE>`, `toha apply <PATH>`):** persists progress in a `StagedRecord` and exchanges one batch at a time without prompting.
- **Scripted route (`toha apply <TEMPLATE> <PATH> --answers <FILE>`):** evaluates the interview in one shot, never stages, and prints exactly one JSON result document on standard output.
- **Rust library (`toha` with `default-features = false`):** exposes `Interview`, `operations::Session`, `updates::UpdateSession`, `Plan`, and `catalog::Catalog` directly with caller-owned paths, clocks, and hook runners.

Because every driver uses the same engine, validation errors, skipped-question defaults, flow stops (`stop`, `abort`, `dry-run`, `skip`), and rendered file paths behave identically regardless of how Toha is invoked.

## Why answers documents carry a template identity

External JSON answers documents wrap answers in an envelope naming the exact formal template they answer:

```json
{
  "template": "toha-demo",
  "answers": {
    "title": "Weekly notes",
    "topic": "Planning"
  }
}
```

Download the validated sample document: [answers.json](examples/answers.json).

Before evaluating any answer, Toha compares `template` by exact string equality with the formal name established for the route (`context.template` in a question batch). This prevents a script or agent from accidentally submitting answers drafted for one template or revision to a different template at the same target path. In-memory Rust callers that construct `RawAnswers` directly via `Pending::answer` bypass the JSON envelope because they already hold the loaded `Template`.

Every JSON document Toha emits on the scripted and agent routes (`questions`, `applied`, `planned`, `already-current`, `ended`, `error`) conforms to the schema documented in [Interview protocol](interview-protocol.md).

## Session persistence and worker-thread boundaries

`operations::Session` owns a loaded `Template` and a serializable `StagedRecord`. The record captures the template identity, resolved revision, frozen render instant, captured invocation context, admitted document inputs, and accepted submissions so any later process or request can rebuild the exact same interview state through `Session::resume` without re-reading the environment or live document files.

`Template`, `Session`, `StagedRecord`, and `SessionState` are all `Send` and can move across worker threads. A prepared project update (`updates::Prepared` / `updates::UpdateSession`), however, retains an open `gix` Git repository handle that is not `Send`. Applications using an async runtime construct, drive, and drop the update inside a blocking worker thread (such as `spawn_blocking`) and pass only the owned `StagedRecord` and result structs across thread boundaries.

## Trust, redaction, and cancellation limits

### Hook and environment trust

Toha separates template rendering from side effects and controls environment access and hook execution explicitly. In the CLI, `--trust` grants environment access on `stage` (registry approval does not grant environment values to `stage`), while a direct `apply` accepts either `--trust` or a matching registry approval digest for the template's current hook nodes and executed in-tree scripts to grant both environment access and hook execution. In the Rust library, direct `Interview` and `Plan::apply` callers grant the two controls independently: host environment values (`toha_env_*`) are supplied up front through `EnvironmentSnapshot::Captured` in `InvocationContext` (while `EnvironmentSnapshot::Unavailable` hides them), and `ApplyOptions { trusted: true, .. }` is passed later when applying a built `Plan` to allow template hooks to run. On the update path, `updates::Preparation::finish(trust, ...)` accepts either `trust: true` or a matching registry approval in `PrepareMode::Apply` to grant both environment capture and hook execution, whereas `PrepareMode::Stage` uses the `trust` flag alone. `Plan::build` always computes files, injections, and hooks before anything writes to disk, and `HookRunner` lets library callers replace or inspect process execution explicitly.

### Credential redaction

Toha refuses Git URLs containing embedded passwords before connecting or writing. When a Rust caller supplies short-lived HTTPS credentials through `with_credential_resolver`, Toha scrubs both the raw secret and its standard/URL-safe base64 `username:password` Basic encodings (plain, Rust-escaped, and decimal byte-list forms) from errors and reports, and disables curl verbose HTTP header logging for those connections. A remote that echoes a credential in another encoding falls outside this redaction boundary.

### Stop-signal limits

`with_stop_signal` stops template fetches, schema fetches, remote probes, applies, and updates on the calling thread and returns the operation's `Stopped` error variant without starting further work. Stopping a fetch leaves its destination absent. Stopping a plain `apply` writes no further files, while files it already wrote stay in place; only an update rolls back partially written files. A hook command that is already running finishes before cancellation takes effect. Two transport-level limits remain:

- **Abandoned Git transfers:** Toha's Git library (`gix`) cannot interrupt a transfer waiting on a remote. When stopped, Toha returns immediately to the caller while the background transfer thread (or `ssh` / `git-upload-pack` subprocess) runs until the remote answers, closes the connection, or hits Git's `http.lowSpeedLimit` / `http.lowSpeedTime` limits, after which it cleans up its temporary folder. Releasing the transfer immediately at stop is tracked in [wyrd-company/toha#78](https://github.com/wyrd-company/toha/issues/78).
- **Pending schema host lookups:** A system DNS lookup cannot be interrupted. When a stop arrives during a document schema host lookup (or a target lookup behind a `socks4://` or `socks5://` proxy), a libcurl build that supports quick-exit options (`CURLOPT_QUICK_EXIT` or `CURLMOPT_QUICK_EXIT`) returns within 2 seconds while detached resolver threads (and, behind a SOCKS proxy, one `toha-schema-release` cleanup thread waited on for at most 250 ms) finish when the system resolver returns; a libcurl build lacking both options waits for the lookup to complete. Making the lookup itself stoppable is tracked in [wyrd-company/toha#81](https://github.com/wyrd-company/toha/issues/81).
