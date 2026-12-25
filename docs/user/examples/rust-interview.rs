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
