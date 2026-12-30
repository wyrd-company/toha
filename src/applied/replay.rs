// ---
// relationships:
//   implements: architecture
// ---
//! The update replay adapter.
//!
//! An update does not reuse the staged-replay walk, which treats a rejected
//! recorded answer as fatal, submits recorded batches whole, and cannot override
//! an answer. This adapter drives the unchanged interview engine from the base
//! application's recorded submissions: it turns them into a per-id queue in recorded
//! order (so a looped question replays its values in order), applies the route's
//! overrides first, and for each pending batch takes the next queued value for
//! every question, submitting when every required question has one. A recorded
//! value the new version rejects is removed and the question treated as
//! unanswered, with the rejection kept for the message. At the first batch it
//! cannot complete it hands the batch to the route, whose defaults are the
//! recorded raw values. `--reanswer` skips the auto-submission entirely.

use std::collections::{HashMap, VecDeque};

use indexmap::IndexMap;

use crate::interview::{
    AnswerError, BankSource, CheckError, Completed, Ended, EvalError, Interview, Item, Pending,
    RawAnswer, RawAnswers, Rejections, Seed,
};
use crate::template::{Id, Template};

/// The outcome of driving the interview from recorded submissions.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Replay<'a> {
    /// The interview completed; `submissions` are the raw values actually
    /// submitted, in batch order, for the new application to record.
    Completed {
        completed: Completed,
        submissions: Vec<IndexMap<Id, RawAnswer>>,
    },
    /// The first batch replay could not complete. The route takes over: the
    /// person is prompted with the recorded values as defaults; the script route
    /// reports `questions`; the agent route stages the interview. `submissions`
    /// are the batches auto-submitted before this one, in order, which a staged
    /// update records so a resume replays them.
    Ask {
        pending: Box<Pending<'a>>,
        rejections: Rejections,
        submissions: Vec<IndexMap<Id, RawAnswer>>,
    },
    /// A flow `stop`/`abort` ended the interview.
    Ended(Ended),
}

/// Build the per-id value queue from the base's `recorded` submissions, in
/// recorded order, so a later submission's value for an id queues behind an
/// earlier one (a recording that carries more than one value for an id replays
/// them front to back).
fn build_queue(recorded: &[IndexMap<Id, RawAnswer>]) -> HashMap<Id, VecDeque<RawAnswer>> {
    let mut queue: HashMap<Id, VecDeque<RawAnswer>> = HashMap::new();
    for submission in recorded {
        for (id, raw) in submission {
            queue.entry(id.clone()).or_default().push_back(raw.clone());
        }
    }
    queue
}

/// Consume the queue for a staged submission this template already accepted: pop
/// the front recorded value of each answered id, so a value a staged batch used
/// is not offered again when `drive_from_queue` continues at a later batch. Ids
/// the queue does not hold (unrelated or already drained) are left untouched.
fn consume_staged(
    queue: &mut HashMap<Id, VecDeque<RawAnswer>>,
    staged_sub: &IndexMap<Id, RawAnswer>,
) {
    for id in staged_sub.keys() {
        if let Some(values) = queue.get_mut(id) {
            values.pop_front();
        }
    }
}

/// Drive the interview for an update from the base's `recorded` submissions, with
/// route `overrides` (already verified) applied first. `seed` carries the frozen
/// instant and context; its defaults are set here to the recorded/override
/// values so the route falls back to them.
pub(crate) fn replay<'a>(
    template: &'a Template,
    seed: Seed,
    recorded: &[IndexMap<Id, RawAnswer>],
    overrides: RawAnswers,
    reanswer: bool,
) -> Result<Replay<'a>, EvalError> {
    replay_resume_with_overrides(template, seed, recorded, &[], &overrides, reanswer, false)
}

/// Recorded values with explicit overrides first and configured presets last.
/// Both replay and the uncovered-question projection consume this same queue.
fn update_queue(
    recorded: &[RawAnswers],
    overrides: &RawAnswers,
    presets: &RawAnswers,
) -> HashMap<Id, VecDeque<RawAnswer>> {
    let mut queue = build_queue(recorded);
    for (id, raw) in overrides {
        queue.insert(id.clone(), VecDeque::from([raw.clone()]));
    }
    for (id, raw) in presets {
        queue
            .entry(id.clone())
            .or_insert_with(|| VecDeque::from([raw.clone()]));
    }
    queue
}

/// Resume a staged update: rebuild the adapter from the base's `recorded`
/// submissions, replay the `staged` submissions this template already accepted
/// (popping each answered id from the queue), then continue at the pending batch.
/// The seed carries the frozen instant, context, and configured presets.
pub(crate) fn replay_resume<'a>(
    template: &'a Template,
    seed: Seed,
    recorded: &[RawAnswers],
    staged: &[RawAnswers],
    reanswer: bool,
) -> Result<Replay<'a>, EvalError> {
    replay_resume_with_overrides(
        template,
        seed,
        recorded,
        staged,
        &RawAnswers::new(),
        reanswer,
        false,
    )
}

/// `unanswered_only` asks for every value that fails its question, and keeps
/// `overrides` out of the default bank: a supplied value then only ever answers
/// a question that is reached and accepts it, so it cannot settle a skipped one.
fn replay_resume_with_overrides<'a>(
    template: &'a Template,
    mut seed: Seed,
    recorded: &[RawAnswers],
    staged: &[RawAnswers],
    overrides: &RawAnswers,
    reanswer: bool,
    unanswered_only: bool,
) -> Result<Replay<'a>, EvalError> {
    let mut queue = update_queue(recorded, overrides, &seed.defaults);
    // Keep the same precedence in prompt defaults as in the replay queue, and
    // remember which values came from the record or the caller so a value
    // that does not fit its question names its source.
    let mut sources = IndexMap::new();
    let recorded_source = if unanswered_only {
        BankSource::RecordedOrAsk
    } else {
        BankSource::Recorded
    };
    for submission in recorded {
        seed.defaults.extend(submission.clone());
        sources.extend(submission.keys().map(|id| (id.clone(), recorded_source)));
    }
    if !unanswered_only {
        seed.defaults.extend(overrides.clone());
        sources.extend(
            overrides
                .keys()
                .map(|id| (id.clone(), BankSource::Supplied)),
        );
    }

    let mut interview = Interview::start_update(template, seed, sources)?;
    let mut submissions = Vec::new();
    // Replay the staged submissions already accepted, consuming the queue so a
    // recorded value a staged batch already used is not offered again when
    // `drive_from_queue` continues at a later pending batch.
    for staged_sub in staged {
        // Admission has already supplied these documents to the pure engine.
        // Keep their session record, but do not submit them a second time.
        let replayed: RawAnswers = staged_sub.iter().filter(|(id, _)| {
            !matches!(template.question(id).map(|q| &q.kind), Some(crate::template::QuestionKind::Document { contract }) if contract.admitted().is_some())
        }).map(|(id, raw)| (id.clone(), raw.clone())).collect();
        if !staged_sub.is_empty() && replayed.is_empty() {
            submissions.push(staged_sub.clone());
            continue;
        }
        let pending = match interview {
            Interview::Asking(pending) => pending,
            // A staged submission past completion cannot occur; stop if it does.
            other => {
                interview = other;
                break;
            }
        };
        consume_staged(&mut queue, staged_sub);
        interview = match pending.answer(replayed) {
            Ok(next) => {
                submissions.push(staged_sub.clone());
                next
            }
            Err(AnswerError::Rejected {
                pending,
                rejections,
            }) => {
                return Ok(Replay::Ask {
                    pending: Box::new(pending),
                    rejections,
                    submissions,
                });
            }
            Err(AnswerError::Eval(error)) => return Err(error),
        };
    }
    drive_from_queue(
        interview,
        queue,
        template.part_question().map(|q| &q.id),
        reanswer,
        unanswered_only,
        submissions,
    )
}

/// Drive `interview` from the value `queue`, auto-submitting each batch when every
/// required question has a queued value and handing the first batch it cannot
/// complete (or, under `reanswer`, every batch) to the route. Under
/// `unanswered_only` a batch with a rejected value is not complete either, even
/// when its question is optional. `submissions` accumulates the batches submitted, in order.
fn drive_from_queue<'a>(
    mut interview: Interview<'a>,
    mut queue: HashMap<Id, VecDeque<RawAnswer>>,
    part_question: Option<&Id>,
    reanswer: bool,
    unanswered_only: bool,
    mut submissions: Vec<IndexMap<Id, RawAnswer>>,
) -> Result<Replay<'a>, EvalError> {
    loop {
        let pending = match interview {
            Interview::Complete(completed) => {
                return Ok(Replay::Completed {
                    completed,
                    submissions,
                });
            }
            Interview::Ended(ended) => return Ok(Replay::Ended(ended)),
            Interview::Asking(pending) => pending,
        };

        // `--reanswer` offers every batch to the route with the recorded defaults.
        if reanswer {
            return Ok(Replay::Ask {
                pending: Box::new(pending),
                rejections: Vec::new(),
                submissions,
            });
        }

        // A part question needs an explicit selection, including an empty one.
        // Do not accept its default merely because it is optional and absent
        // from the recorded revision.
        let prompts: Vec<(Id, bool)> = pending
            .batch()
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Prompt(prompt) => Some((
                    prompt.id.clone(),
                    prompt.constraints.required || part_question == Some(&prompt.id),
                )),
                Item::Message(_) => None,
            })
            .collect();

        let mut raw: RawAnswers = IndexMap::new();
        let mut rejections = Rejections::new();
        let mut complete = true;
        for (id, required) in &prompts {
            match queue.get(id).and_then(|values| values.front()).cloned() {
                Some(value) => match pending.check(id, value.clone()) {
                    Ok(_) => {
                        raw.insert(id.clone(), value);
                    }
                    Err(CheckError::Rejected(rejection)) => {
                        rejections.push(rejection);
                        if let Some(values) = queue.get_mut(id) {
                            values.pop_front();
                        }
                        if *required || unanswered_only {
                            complete = false;
                        }
                    }
                    Err(CheckError::Eval(error)) => return Err(error),
                },
                None => {
                    if *required {
                        complete = false;
                    }
                }
            }
        }

        if !complete {
            return Ok(Replay::Ask {
                pending: Box::new(pending),
                rejections,
                submissions,
            });
        }

        // Consume the queued values this batch used, then submit it. The batch is
        // recorded only once the engine accepts it.
        for id in raw.keys() {
            if let Some(values) = queue.get_mut(id) {
                values.pop_front();
            }
        }
        match pending.answer(raw.clone()) {
            Ok(next) => {
                submissions.push(raw);
                interview = next;
            }
            Err(AnswerError::Rejected {
                pending,
                rejections,
            }) => {
                return Ok(Replay::Ask {
                    pending: Box::new(pending),
                    rejections,
                    submissions,
                });
            }
            Err(AnswerError::Eval(error)) => return Err(error),
        }
    }
}

/// The outcome of driving an update interview, for a crate caller and the
/// command driver: the three cases of the crate-private adapter, carried over
/// already-public interview types. The adapter itself (`Replay`, `replay`)
/// stays crate-private; this is the seam a driver consumes.
#[allow(clippy::large_enum_variant)]
pub enum UpdateDrive<'a> {
    /// The interview completed; `submissions` are the raw values actually
    /// submitted, in batch order, for the new application to record.
    Completed {
        /// The completed interview outputs.
        completed: Completed,
        /// The raw answer batches submitted, in order.
        submissions: Vec<IndexMap<Id, RawAnswer>>,
    },
    /// The first batch the replay could not complete. The route takes over: the
    /// person is prompted with the recorded values as defaults; the script route
    /// reports `questions`; the agent route stages the interview. `submissions`
    /// are the batches submitted before this one, which a staged update records.
    Ask {
        /// The pending question batch waiting for answers.
        pending: Pending<'a>,
        /// Validation rejections from replayed recorded answers.
        rejections: Rejections,
        /// The batches submitted before this one, which a staged update records.
        submissions: Vec<IndexMap<Id, RawAnswer>>,
    },
    /// A flow `stop`/`abort` ended the interview.
    Ended(Ended),
}

/// Drive an update interview from a base application's `recorded` submissions, with
/// the route's `overrides` applied first and `reanswer` handing every batch to
/// the route. This is the driver-facing seam over the crate-private replay
/// adapter: it keeps the adapter's queue mechanics internal and returns the
/// typed outcome the person, script, and agent routes branch on.
pub fn drive_update<'a>(
    template: &'a Template,
    seed: Seed,
    recorded: &[IndexMap<Id, RawAnswer>],
    overrides: RawAnswers,
    reanswer: bool,
) -> Result<UpdateDrive<'a>, EvalError> {
    Ok(
        match replay(template, seed, recorded, overrides, reanswer)? {
            Replay::Completed {
                completed,
                submissions,
            } => UpdateDrive::Completed {
                completed,
                submissions,
            },
            Replay::Ask {
                pending,
                rejections,
                submissions,
            } => UpdateDrive::Ask {
                pending: *pending,
                rejections,
                submissions,
            },
            Replay::Ended(ended) => UpdateDrive::Ended(ended),
        },
    )
}

/// Resume a staged update interview: rebuild the adapter from the base's
/// `recorded` submissions, replay the `staged` submissions already accepted, and
/// continue at the pending batch. The driver-facing seam for `continue PATH` and
/// `apply PATH` on an update record.
pub fn drive_update_resume<'a>(
    template: &'a Template,
    seed: Seed,
    recorded: &[IndexMap<Id, RawAnswer>],
    staged: &[IndexMap<Id, RawAnswer>],
    reanswer: bool,
) -> Result<UpdateDrive<'a>, EvalError> {
    into_update_drive(replay_resume(template, seed, recorded, staged, reanswer))
}

pub(crate) fn drive_update_resume_with_overrides<'a>(
    template: &'a Template,
    seed: Seed,
    recorded: &[RawAnswers],
    staged: &[RawAnswers],
    overrides: &RawAnswers,
    reanswer: bool,
    unanswered_only: bool,
) -> Result<UpdateDrive<'a>, EvalError> {
    into_update_drive(replay_resume_with_overrides(
        template,
        seed,
        recorded,
        staged,
        overrides,
        reanswer,
        unanswered_only,
    ))
}

fn into_update_drive(result: Result<Replay<'_>, EvalError>) -> Result<UpdateDrive<'_>, EvalError> {
    Ok(match result? {
        Replay::Completed {
            completed,
            submissions,
        } => UpdateDrive::Completed {
            completed,
            submissions,
        },
        Replay::Ask {
            pending,
            rejections,
            submissions,
        } => UpdateDrive::Ask {
            pending: *pending,
            rejections,
            submissions,
        },
        Replay::Ended(ended) => UpdateDrive::Ended(ended),
    })
}

#[cfg(test)]
mod tests;

/// Recorded values that can settle the current batch. The owned application
/// driver uses this view to omit covered form fields while using this same
/// queue and validator to submit their values beside a caller's new answers.
pub(crate) fn covered_answers(
    pending: &Pending<'_>,
    recorded: &[RawAnswers],
    accepted: &[RawAnswers],
    overrides: &RawAnswers,
    presets: &RawAnswers,
    reanswer: bool,
) -> Result<RawAnswers, EvalError> {
    if reanswer {
        return Ok(RawAnswers::new());
    }
    let mut queue = update_queue(recorded, overrides, presets);
    for submission in accepted {
        consume_staged(&mut queue, submission);
    }
    let mut covered = RawAnswers::new();
    for item in &pending.batch().items {
        let Item::Prompt(prompt) = item else {
            continue;
        };
        let Some(raw) = queue
            .get(&prompt.id)
            .and_then(|values| values.front())
            .cloned()
        else {
            continue;
        };
        match pending.check(&prompt.id, raw.clone()) {
            Ok(_) => {
                covered.insert(prompt.id.clone(), raw);
            }
            Err(CheckError::Rejected(_)) => {}
            Err(CheckError::Eval(error)) => return Err(error),
        }
    }
    Ok(covered)
}
