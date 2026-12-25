---
title: Run an interview from Rust
order: 30
product: toha
relationships:
  describes: toha
---

In this tutorial, we build a small Rust program that embeds the `toha` library without CLI dependencies, loads a template, answers a two-batch interview using an identity-bearing JSON answers document, plans the output, and writes the generated file.

## 1. Download the example template

We will run our Rust program against the published `first-template` example. Create a folder named `first-template/template` and download [template.yml](examples/first-template/template.yml) into `first-template/template.yml` and [note.txt](examples/first-template/template/note.txt) into `first-template/template/note.txt`.

## 2. Create the Rust crate

Create a new Cargo package next to `first-template`:

```sh
cargo new toha-consumer
cd toha-consumer
cargo add toha --no-default-features
cargo add serde_json
```

Using `--no-default-features` disables the CLI feature (`clap`, `inquire`, `tagver`) so the crate pulls in only the library engine.

## 3. Drive the interview and apply the plan

Replace `src/main.rs` with the code below, or download [rust-interview.rs](examples/rust-interview.rs):

```rust
use std::path::PathBuf;
use toha::context::{
    EnvironmentSnapshot, ExecutionFacts, HostFacts, InvocationContext, SelectedTemplate,
};
use toha::hook::ProcessRunner;
use toha::protocol::{self, DocumentStep};
use toha::staging::canonical_target;
use toha::{Applied, ApplyOptions, Interview, Plan, Seed, Template};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let template_arg = args.next().unwrap_or_else(|| "./first-template".to_owned());
    let target_arg = args.next().unwrap_or_else(|| "./notes".to_owned());

    let template_root = PathBuf::from(template_arg).canonicalize()?;
    let template = Template::load(&template_root)?;
    let formal = template_root
        .to_str()
        .ok_or("template path is not valid UTF-8")?;
    let target = canonical_target(&PathBuf::from(target_arg))?;

    let seed = Seed {
        now: "2026-01-01T00:00:00Z[UTC]".parse()?,
        defaults: Default::default(),
        context: InvocationContext::new(
            target.clone(),
            SelectedTemplate::new(formal.to_owned(), template.name.clone(), Vec::new(), None),
            HostFacts::capture(),
            ExecutionFacts::new(false, false),
            EnvironmentSnapshot::Unavailable,
        )?,
    };

    let Interview::Asking(pending) = Interview::start(&template, seed)? else {
        return Err("expected interview questions".into());
    };

    // Submit the first batch as an identity-bearing JSON answers document.
    let answers = serde_json::json!({
        "template": formal,
        "answers": {
            "title": "Weekly notes",
            "topic": "Planning",
            "include_summary": true
        }
    })
    .to_string();

    let DocumentStep::Accepted { interview, .. } =
        protocol::answer_document_once(formal, pending, &answers)?
    else {
        return Err("first answers batch was rejected".into());
    };

    // The conditional summary question unlocks in the second batch.
    let Interview::Asking(pending) = interview else {
        return Err("expected summary follow-up batch".into());
    };

    let follow_up = serde_json::json!({
        "template": formal,
        "answers": {
            "summary": "Review roadmap and release status."
        }
    })
    .to_string();

    let DocumentStep::Accepted { interview, .. } =
        protocol::answer_document_once(formal, pending, &follow_up)?
    else {
        return Err("follow-up answers batch was rejected".into());
    };

    let Interview::Complete(done) = interview else {
        return Err("expected completed interview".into());
    };

    let plan = Plan::build(&template, &done, &target)?;
    println!("Planned {} file(s).", plan.files.len());

    let Applied::Written { files, .. } =
        plan.apply(&target, ApplyOptions::default(), &ProcessRunner)?
    else {
        return Err("template hooks require trust".into());
    };

    for path in files {
        println!("wrote {path}");
    }
    Ok(())
}
```

Notice how each call maps directly to the public API in [Rust library](rust-library.md): `Template::load` parses and validates `template.yml`, `Interview::start` returns the first batch of questions, `protocol::answer_document_once` checks the template identity before evaluating answers, `Plan::build` computes every file in memory, and `Plan::apply` writes them to disk.

## 4. Run the program and verify the output

Now run the binary, pointing it at `../first-template` and a fresh `./notes` output directory:

```sh
cargo run -- ../first-template ./notes
```

Cargo compiles the crate and prints:

```text
Planned 1 file(s).
wrote note.txt
```

Inspect the generated file:

```sh
cat ./notes/note.txt
```

```text
# Weekly notes

Topic: Planning

## Summary

Review roadmap and release status.
```

Because `include_summary` was `true` in the first batch, Toha unlocked `summary` in a second batch and rendered the `## Summary` section in `note.txt`.

## What we built and next steps

We built a standalone Rust consumer using `toha` with `default-features = false`, drove a conditional multi-batch interview through the identity-bearing protocol envelope, and applied the computed plan to disk.

- Follow [Integrate Toha in Rust applications](using-toha-from-rust.md) to save and resume sessions, run project updates on worker threads, supply HTTPS credentials or scoped SSH keys, and stop long-running operations.
- Read [Interview engine, protocol, and library boundaries](interview-engine-and-protocol.md) to understand why Toha separates the pure interview state machine from I/O drivers.
- Look up every public module, type, and method in [Rust library](rust-library.md) and the JSON document shapes in [Interview protocol](interview-protocol.md).
