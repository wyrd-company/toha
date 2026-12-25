// ---
// relationships:
//   implements: architecture
// ---
//! Initializes an apply target as a git repository for a template's `git`
//! question, with an optional `origin` remote.
use crate::staging::CanonicalTarget;
use std::path::Path;

/// The branch `HEAD` names when the configured `init.defaultBranch` is unset or
/// is the outdated `master`.
pub const DEFAULT_BRANCH: &str = "main";
/// The name of the remote a non-empty `git` answer adds.
pub const REMOTE_NAME: &str = "origin";

/// The repository a reached `git` question asks the apply to set up. `remote`
/// is `None` for an empty answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedGit {
    /// Optional `origin` remote URL answered for the `git` question.
    pub remote: Option<String>,
}

/// What the apply did for the `git` question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitSetup {
    /// The target was not inside a repository; the apply initialized one.
    Initialized {
        /// Default branch name configured as `HEAD`.
        branch: String,
        /// Remote URL added as `origin`, if any.
        remote: Option<String>,
    },
    /// The target was already inside a repository; the apply left it as it was.
    Existing,
}

/// The apply's report for the `git` question: the setup, and a warning when the
/// remote could not be inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitReport {
    /// Whether a new repository was initialized or an existing one was kept.
    pub setup: GitSetup,
    /// Non-fatal warning emitted if the remote could not be probed.
    pub warning: Option<String>,
}

impl PlannedGit {
    /// The dry-run line: `git init`, with the remote when one was given.
    pub fn preview_line(&self) -> String {
        match &self.remote {
            None => "git init".to_owned(),
            Some(url) => format!(
                "git init (remote {REMOTE_NAME} {})",
                crate::source::without_userinfo(url)
            ),
        }
    }
}

impl GitReport {
    /// The human lines for an applied report: the warning first, then what the
    /// apply did.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::from_iter(self.warning.clone());
        lines.push(match &self.setup {
            GitSetup::Initialized {
                branch,
                remote: None,
            } => format!("Initialized git repository on branch {branch}"),
            GitSetup::Initialized {
                branch,
                remote: Some(url),
            } => format!(
                "Initialized git repository on branch {branch} with remote {REMOTE_NAME} {}",
                crate::source::without_userinfo(url)
            ),
            GitSetup::Existing => {
                "Target is already inside a git repository; left it unchanged".to_owned()
            }
        });
        lines
    }
}

/// Errors raised while probing or initializing a git repository at the target.
#[derive(Debug, thiserror::Error)]
pub enum GitTargetError {
    /// The configured remote already contains commits or refs.
    #[error(
        "the remote {url} already has history; clone it first, then apply the template into the clone"
    )]
    RemoteHasHistory {
        /// Redacted remote URL.
        url: String,
    },
    /// Checking whether the target resides inside an existing git repository failed.
    #[error("could not check whether {path} is inside a git repository: {message}")]
    Discover {
        /// Target directory path checked.
        path: String,
        /// Underlying discovery error message.
        message: String,
    },
    /// Initializing the git repository or configuring its branch or remote failed.
    #[error("could not initialize a git repository at {path}: {message}")]
    Init {
        /// Target directory path being initialized.
        path: String,
        /// Underlying initialization error message.
        message: String,
    },
    /// The credential resolver refused access to the remote URL.
    #[error("the credential resolver refused the remote {url}: {reason}")]
    CredentialRefused {
        /// Redacted remote URL.
        url: String,
        /// Refusal reason returned by the credential resolver.
        reason: String,
    },
    /// The operation's [stop signal](crate::stop) fired while the remote was
    /// probed.
    #[error("the remote check was stopped")]
    Stopped,
    /// The remote holds a password, which Toha does not accept.
    #[error("{}", crate::source::PASSWORD_REFUSED)]
    RemotePassword,
}

/// What listing a remote's references found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteState {
    /// The remote answered and holds no reference.
    Empty,
    /// The remote answered and holds at least one reference.
    HasHistory,
    /// The remote did not answer; the message says why, without credentials.
    Unreachable(String),
    /// The operation's credential resolver refused the remote, for this reason.
    Refused(String),
    /// The operation's [stop signal](crate::stop) fired before the remote
    /// answered.
    Stopped,
}

/// The decision taken before the apply writes anything.
#[derive(Debug)]
pub enum Preflight {
    /// The target is inside a repository; nothing will be initialized.
    Existing,
    /// The target will be initialized after the files are written.
    Initialize {
        /// Optional `origin` remote URL to configure.
        remote: Option<String>,
        /// Warning recorded when the remote could not be inspected.
        warning: Option<String>,
    },
}

/// The branch a new repository's `HEAD` names: the configured
/// `init.defaultBranch`, except that an unset or `master` value becomes `main`.
pub fn default_branch(configured: Option<&str>) -> &str {
    match configured.map(str::trim) {
        None | Some("") | Some("master") => DEFAULT_BRANCH,
        Some(name) => name,
    }
}

/// Decide, before any write, what the apply does for `planned`. A target inside
/// a repository is left as it is. Otherwise a remote with history, or a remote
/// the credential resolver refuses, stops the apply; an unreachable remote is a
/// warning, and the apply continues.
pub fn preflight(
    planned: &PlannedGit,
    target: &CanonicalTarget,
) -> Result<Preflight, GitTargetError> {
    preflight_with(planned, target, &probe)
}

pub(crate) fn preflight_with(
    planned: &PlannedGit,
    target: &CanonicalTarget,
    probe: &dyn Fn(&str) -> RemoteState,
) -> Result<Preflight, GitTargetError> {
    refuse_password(planned.remote.as_deref())?;
    if inside_repository(target.as_path())? {
        return Ok(Preflight::Existing);
    }
    let warning = match planned.remote.as_deref() {
        None => None,
        Some(url) => match probe(&probe_location(url, target.as_path())) {
            RemoteState::Empty => None,
            RemoteState::HasHistory => {
                return Err(GitTargetError::RemoteHasHistory {
                    url: crate::source::without_userinfo(url),
                });
            }
            RemoteState::Refused(reason) => {
                return Err(GitTargetError::CredentialRefused {
                    url: crate::source::without_userinfo(url),
                    reason,
                });
            }
            RemoteState::Stopped => return Err(GitTargetError::Stopped),
            RemoteState::Unreachable(message) => Some(format!(
                "warning: could not inspect the remote {}; added it without a history check: {message}",
                crate::source::without_userinfo(url)
            )),
        },
    };
    Ok(Preflight::Initialize {
        remote: planned.remote.clone(),
        warning,
    })
}

/// Carry out a [`preflight`] decision after the files are written: initialize
/// the target, or report that it was already inside a repository.
pub fn set_up(preflight: Preflight, target: &CanonicalTarget) -> Result<GitReport, GitTargetError> {
    Ok(match preflight {
        Preflight::Existing => GitReport {
            setup: GitSetup::Existing,
            warning: None,
        },
        Preflight::Initialize { remote, warning } => GitReport {
            setup: GitSetup::Initialized {
                branch: initialize(target.as_path(), remote.as_deref())?,
                remote,
            },
            warning,
        },
    })
}

/// The location to probe for the remote `url` saved in the repository at
/// `target`. Git resolves a relative local path from the repository's working
/// tree, not from Toha's working directory, so the probe resolves it the same
/// way. Every other URL is probed as written.
fn probe_location(url: &str, target: &Path) -> String {
    let Ok(parsed) = gix::url::parse(gix::bstr::BStr::new(url)) else {
        return url.to_owned();
    };
    if parsed.scheme != gix::url::Scheme::File {
        return url.to_owned();
    }
    let Ok(path) = gix::path::from_bstr(&parsed.path) else {
        return url.to_owned();
    };
    if !path.is_relative() || path.has_root() {
        // Git cannot parse a verbatim `\\?\` drive path; probe its plain form.
        return match without_verbatim(&path) {
            Some(plain) => plain.to_string_lossy().into_owned(),
            None => url.to_owned(),
        };
    }
    // The target may not exist yet, so the leading `..` and `.` steps are
    // resolved lexically; the target is canonical, so no symlink sits above
    // it. The rest is kept as written, so the file system resolves any `..`
    // after a symlink the way git will.
    let mut resolved = without_verbatim(target).unwrap_or_else(|| target.to_path_buf());
    let mut parts = path.components().peekable();
    while let Some(part) = parts.peek() {
        match part {
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            std::path::Component::CurDir => {}
            _ => break,
        }
        parts.next();
    }
    resolved.extend(parts);
    resolved.to_string_lossy().into_owned()
}

/// `path` without a Windows verbatim drive prefix (`\\?\C:\...` becomes
/// `C:\...`, and the slash form `//?/C:/...` of a `file:` URL becomes
/// `C:/...`), or `None` when it has none. A canonical Windows path carries the
/// prefix, and git URL parsing rejects it.
fn without_verbatim(path: &Path) -> Option<std::path::PathBuf> {
    let text = path.to_str()?;
    let rest = text
        .strip_prefix(r"\\?\")
        .or_else(|| text.strip_prefix("//?/"))?;
    let bytes = rest.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        .then(|| std::path::PathBuf::from(rest))
}

/// Whether `path`, or its nearest existing ancestor, is inside a git repository.
fn inside_repository(path: &Path) -> Result<bool, GitTargetError> {
    let start = path
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(path)
        .to_path_buf();
    match gix::discover(&start) {
        Ok(_) => Ok(true),
        Err(err)
            if matches!(
                err.downcast_any_ref::<gix::discover::upwards::Error>(),
                Some(
                    gix::discover::upwards::Error::NoGitRepository { .. }
                        | gix::discover::upwards::Error::NoGitRepositoryWithinCeiling { .. }
                        | gix::discover::upwards::Error::NoGitRepositoryWithinFs { .. },
                )
            ) =>
        {
            Ok(false)
        }
        Err(err) => Err(GitTargetError::Discover {
            path: path.display().to_string(),
            message: err.to_string(),
        }),
    }
}

/// List the references of the repository at `url`.
///
/// Inside [`with_stop_signal`](crate::stop::with_stop_signal) the listing runs
/// on a thread Toha starts, and a stopped probe returns
/// [`RemoteState::Stopped`] at once, even while the remote sends nothing. The
/// abandoned listing keeps its thread and connection until the remote acts;
/// see the limit in [`with_stop_signal`](crate::stop::with_stop_signal).
pub fn probe(url: &str) -> RemoteState {
    let url = url.to_owned();
    crate::stop::run(move |_| {
        let supplied = crate::source::Supplied::default();
        match list_refs(&url, &supplied) {
            Ok(0) => RemoteState::Empty,
            Ok(_) => RemoteState::HasHistory,
            Err(message) => match supplied.refusal() {
                Some(reason) => RemoteState::Refused(reason),
                None => RemoteState::Unreachable(
                    supplied.message(crate::source::redacted(&message, &url)),
                ),
            },
        }
    })
    .unwrap_or(RemoteState::Stopped)
}

fn list_refs(url: &str, supplied: &crate::source::Supplied) -> Result<usize, String> {
    if crate::source::has_password(url) {
        return Err(crate::source::PASSWORD_REFUSED.to_owned());
    }
    // A remote needs a repository to belong to; a throwaway bare one holds it.
    let scratch = tempfile::tempdir().map_err(|e| format!("{e:#}"))?;
    let mut repo = gix::init_bare(scratch.path()).map_err(|e| format!("{e:#}"))?;
    let ssh_key = crate::source::ssh_key_for_remote(&repo, url)?;
    let _offer = match &ssh_key {
        Some(held) => {
            let offer = held.offer(&repo)?;
            repo.config_snapshot_mut()
                .append_config(&offer.overrides, gix::config::Source::Api)
                .map_err(|e| format!("{e:#}"))?;
            Some(offer)
        }
        None => None,
    };
    let remote = repo
        .remote_at(url)
        .map_err(|e| format!("{e:#}"))?
        .with_refspecs(["+refs/*:refs/probe/*"], gix::remote::Direction::Fetch)
        .map_err(|e| format!("{e:#}"))?;
    let mut connection = remote
        .connect(gix::remote::Direction::Fetch)
        .map_err(|e| format!("{e:#}"))?;
    let mut roots = None;
    crate::source::prepare_connection(&mut connection, &mut roots, supplied)
        .map_err(|e| format!("{e:#}"))?;
    let (map, _) = connection
        .ref_map(
            gix::progress::Discard,
            gix::remote::ref_map::Options {
                prefix_from_spec_as_filter_on_remote: false,
                ..Default::default()
            },
        )
        .map_err(|e| format!("{e:#}"))?;
    // An empty repository still advertises its unborn `HEAD`; only a reference
    // that names an object is history.
    Ok(map
        .remote_refs
        .iter()
        .filter(|r| !matches!(r, gix::protocol::handshake::Ref::Unborn { .. }))
        .count())
}

/// Initialize `target` as a repository whose `HEAD` names [`default_branch`],
/// and add `remote` as `origin` when given. Returns the branch.
pub fn initialize(target: &Path, remote: Option<&str>) -> Result<String, GitTargetError> {
    refuse_password(remote)?;
    let fail = |message: String| GitTargetError::Init {
        path: target.display().to_string(),
        message,
    };
    let repo = gix::init(target).map_err(|e| fail(e.to_string()))?;
    let configured = repo
        .config_snapshot()
        .string("init.defaultBranch")
        .map(|v| v.to_string());
    let branch = default_branch(configured.as_deref()).to_owned();
    set_head(&repo, &branch).map_err(fail)?;
    if let Some(url) = remote {
        add_remote(&repo, url).map_err(|message| fail(crate::source::redacted(&message, url)))?;
    }
    Ok(branch)
}

/// Refuse a `remote` that holds a password before anything reads or writes it.
fn refuse_password(remote: Option<&str>) -> Result<(), GitTargetError> {
    match remote {
        Some(url) if crate::source::has_password(url) => Err(GitTargetError::RemotePassword),
        _ => Ok(()),
    }
}

fn set_head(repo: &gix::Repository, branch: &str) -> Result<(), String> {
    use gix::refs::{
        FullName, Target,
        transaction::{Change, LogChange, PreviousValue, RefEdit},
    };
    let referent = FullName::try_from(format!("refs/heads/{branch}"))
        .map_err(|e| format!("invalid branch name {branch:?}: {e}"))?;
    let head = FullName::try_from("HEAD").map_err(|e| e.to_string())?;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange::default(),
            expected: PreviousValue::Any,
            new: Target::Symbolic(referent),
        },
        name: head,
        deref: false,
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Write `remote "origin"` to the local config as `git remote add` does.
fn add_remote(repo: &gix::Repository, url: &str) -> Result<(), String> {
    // Parse first, so an invalid URL is named before the config changes.
    repo.remote_at(url).map_err(|e| e.to_string())?;
    let path = repo.common_dir().join("config");
    let mut file =
        gix::config::File::from_path_no_includes(path.clone(), gix::config::Source::Local)
            .map_err(|e| e.to_string())?;
    {
        let mut section = file
            .section_mut_or_create_new("remote", Some(REMOTE_NAME.into()))
            .map_err(|e| e.to_string())?;
        section.push("url", url).map_err(|e| e.to_string())?;
        section
            .push(
                "fetch",
                format!("+refs/heads/*:refs/remotes/{REMOTE_NAME}/*").as_str(),
            )
            .map_err(|e| e.to_string())?;
    }
    let mut out = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    file.write_to(&mut out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
