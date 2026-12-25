// ---
// relationships:
//   implements: architecture
// ---
//! Committed applied records and three-way template updates.
//!
//! The record validates at its JSON boundary. Whole-file and hook ownership
//! retains object ids and modes; base reconstruction verifies rendered bytes
//! against those ids before the merge engine uses them.
pub(crate) mod capture;
mod merge;
pub(crate) mod project;
mod record;
mod replay;

pub use capture::CaptureInputs;
pub(crate) use merge::merge_apply_reported_with_force;
pub use merge::{
    Action, Base, Change, ConflictKind, MergeError, MergeOptions, Merged, RecordInputs,
    UpdateReport, merge_apply, merge_apply_reported,
};
pub use project::{Cleanliness, Project, ProjectError};
pub use record::{
    Application, AppliedRecord, CommitId, ContentDigest, FrozenNow, Origin, PathOwnership,
    RecordError, RepoPath, Revision, SCHEMA, SCHEMA_2, SCHEMA_ID, SCHEMA_ID_2, source_identity,
};
pub use replay::{UpdateDrive, drive_update, drive_update_resume};

/// Whether an apply wrote its repository's record.
#[derive(Debug)]
pub enum RecordOutcome {
    /// The applied record was written at the given repository-relative path.
    Written(String),
    /// No applied record was written because the target is not inside a git repository.
    NotGit,
    /// No applied record was written because no record identity was attached to the plan.
    Internal,
}

/// Validates and returns the repository-relative applied record path under `root`.
pub fn validate_record_path(root: &std::path::Path) -> Result<String, ProjectError> {
    project::record_relative(root)
}

pub(crate) use replay::{covered_answers, drive_update_resume_with_overrides};
