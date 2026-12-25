// ---
// relationships:
//   implements: applied-record
// ---
//! Seed defaults from an application of the same source, selected by target.
use crate::{
    Id, RawAnswer,
    applied::{Application, Project, ProjectError},
    interview::ApplicationSeed,
};
use serde_json::Value;

/// Selector identifying a prior application to seed defaults from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LikeSelector {
    /// Target path reference of the prior application.
    Reference(String),
}
/// Seed defaults and metadata extracted from a prior application.
#[derive(Debug, Clone)]
pub struct LikeSeed {
    /// Seed answers and source label passed to the interview engine.
    pub engine: ApplicationSeed,
    /// Canonical target string of the seed application.
    pub id: String,
    /// Human-readable label combining the target and template source.
    pub label: String,
    /// Serialized JSON representation of the seed application.
    pub entry: Value,
}
/// Errors returned when locating a `--like` seed application.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LikeError {
    /// Target is not inside a git repository.
    #[error(
        "the target is not inside a git repository; an application seed requires a recorded application"
    )]
    NoProject,
    /// No recorded application matched `name` at `target`.
    #[error("no application of {name} at target {target}")]
    Missing {
        /// Template source identifier.
        name: String,
        /// Target path that was searched.
        target: String,
    },
    /// Reading the project's applied record failed.
    #[error("{0}")]
    Record(String),
}
/// List all recorded applications in `project` matching `source`.
pub fn candidates(project: &Project, source: &str) -> Result<Vec<Application>, ProjectError> {
    Ok(project
        .applications()?
        .into_iter()
        .filter(|a| a.source() == source)
        .collect())
}
/// Find the recorded application for `source` at `target`, or return a `LikeError`.
pub fn find_required(
    project: Option<&Project>,
    source: &str,
    target: &str,
) -> Result<Application, LikeError> {
    let project = project.ok_or(LikeError::NoProject)?;
    candidates(project, source)
        .map_err(|e| LikeError::Record(e.to_string()))?
        .into_iter()
        .find(|a| a.target().as_str() == target)
        .ok_or_else(|| LikeError::Missing {
            name: source.into(),
            target: target.into(),
        })
}
/// Build a `LikeSeed` from a recorded `Application`.
pub fn seed(application: &Application) -> LikeSeed {
    let target = application.target().to_string();
    LikeSeed {
        engine: ApplicationSeed {
            defaults: application
                .answers
                .iter()
                .filter_map(|(key, value)| {
                    Id::parse(key).ok().map(|id| (id, RawAnswer(value.clone())))
                })
                .collect(),
            from: target.clone(),
        },
        id: target.clone(),
        label: format!("{target} ({})", application.source()),
        entry: application.to_value(),
    }
}
