// ---
// relationships:
//   implements:
//     - template-format
//     - template-upgrades
// ---
//! A template's declared release version and the comparison between an
//! installed application and the template that replaces it.
//!
//! `template.yml` may declare `version`, one full SemVer 2.0.0 version. The
//! declaration is the only source of a template version: a Git tag or commit
//! never supplies one. Ordering uses SemVer precedence, so a release outranks
//! its prereleases and two versions that differ only in build metadata compare
//! equal. Equality of the value itself keeps build metadata, so a recorded
//! version and a declaration match only when their strings match.
use std::cmp::Ordering;
use std::fmt;

/// One declared template version: a full SemVer 2.0.0 version.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TemplateVersion(semver::Version);

/// A string that is not one full SemVer 2.0.0 version.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{value:?} is not a full SemVer 2.0.0 version such as \"1.2.0\"; write MAJOR.MINOR.PATCH with no leading v, range or wildcard"
)]
pub struct VersionError {
    value: String,
}

impl TemplateVersion {
    /// Parses one full SemVer 2.0.0 version. A leading `v`, a range, a wildcard,
    /// surrounding whitespace or a partial version is refused.
    pub fn parse(text: &str) -> Result<Self, VersionError> {
        semver::Version::parse(text)
            .map(Self)
            .map_err(|_| VersionError {
                value: text.to_owned(),
            })
    }

    /// Orders two versions by SemVer precedence. Build metadata is ignored, so
    /// `1.0.0+a` and `1.0.0+b` compare equal, and a prerelease sorts before
    /// its release.
    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        self.0.cmp_precedence(&other.0)
    }
}

impl fmt::Display for TemplateVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for TemplateVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TemplateVersion({})", self.0)
    }
}

impl std::str::FromStr for TemplateVersion {
    type Err = VersionError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl serde::Serialize for TemplateVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for TemplateVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// How an incoming template version relates to the installed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum VersionComparison {
    /// At least one side declares no version, so the order is unknown.
    Unknown,
    /// Both versions have the same SemVer precedence.
    Equal,
    /// The incoming version has higher precedence.
    Upgrade,
    /// The incoming version has lower precedence.
    Downgrade,
}

/// The installed and incoming declared versions of one application.
///
/// An update or baseline that replaces an existing entry compares that entry's
/// recorded version with the incoming declaration. A fresh apply and a first
/// adoption have no installed version, so they compare as unknown. The library
/// performs no terminal interaction: a caller inspects this value and decides
/// whether to continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionChange {
    installed: Option<TemplateVersion>,
    incoming: Option<TemplateVersion>,
}

impl VersionChange {
    /// Creates a `VersionChange` comparing an optional `installed` version against an optional `incoming` version.
    pub fn new(installed: Option<TemplateVersion>, incoming: Option<TemplateVersion>) -> Self {
        Self {
            installed,
            incoming,
        }
    }

    /// The version recorded by the application being replaced.
    pub fn installed(&self) -> Option<&TemplateVersion> {
        self.installed.as_ref()
    }

    /// The version the incoming template declares.
    pub fn incoming(&self) -> Option<&TemplateVersion> {
        self.incoming.as_ref()
    }

    /// The SemVer precedence relation of the pair; unknown when either side has
    /// no declared version.
    pub fn comparison(&self) -> VersionComparison {
        match (&self.installed, &self.incoming) {
            (Some(installed), Some(incoming)) => match incoming.cmp_precedence(installed) {
                Ordering::Less => VersionComparison::Downgrade,
                Ordering::Equal => VersionComparison::Equal,
                Ordering::Greater => VersionComparison::Upgrade,
            },
            _ => VersionComparison::Unknown,
        }
    }

    /// Whether the incoming version has lower precedence than the installed one.
    pub fn is_downgrade(&self) -> bool {
        self.comparison() == VersionComparison::Downgrade
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> TemplateVersion {
        TemplateVersion::parse(text).unwrap()
    }

    #[test]
    fn parse_accepts_full_versions_and_keeps_labels() {
        for text in [
            "0.0.0",
            "1.2.3",
            "2.0.0-rc.1",
            "1.0.0+build.5",
            "1.0.0-alpha.1+sha.abc",
        ] {
            assert_eq!(version(text).to_string(), text, "{text} round-trips");
        }
    }

    #[test]
    fn parse_refuses_ranges_prefixes_and_partial_versions() {
        for text in [
            "", "v1.0.0", "1.0", "1", "^1.0.0", "~1.2.3", ">=1.0.0", "1.x", "*", " 1.0.0",
            "1.0.0 ", "01.0.0", "1.0.0-01", "latest",
        ] {
            let error = TemplateVersion::parse(text).unwrap_err();
            assert!(
                error.to_string().contains("SemVer 2.0.0"),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn precedence_ignores_build_metadata_and_orders_prereleases() {
        assert_eq!(
            version("1.0.0+a").cmp_precedence(&version("1.0.0+b")),
            Ordering::Equal
        );
        assert_ne!(version("1.0.0+a"), version("1.0.0+b"));
        assert_eq!(
            version("0.9.0-rc.1").cmp_precedence(&version("0.9.0")),
            Ordering::Less
        );
        assert_eq!(
            version("0.10.0").cmp_precedence(&version("0.9.0")),
            Ordering::Greater
        );
    }

    #[test]
    fn change_classifies_each_pair() {
        let change = |a: Option<&str>, b: Option<&str>| {
            VersionChange::new(a.map(version), b.map(version)).comparison()
        };
        assert_eq!(
            change(Some("2.0.0"), Some("1.4.0")),
            VersionComparison::Downgrade
        );
        assert_eq!(
            change(Some("1.4.0"), Some("2.0.0")),
            VersionComparison::Upgrade
        );
        assert_eq!(
            change(Some("1.0.0+a"), Some("1.0.0+b")),
            VersionComparison::Equal
        );
        assert_eq!(
            change(Some("2.0.0"), Some("2.0.0-rc.1")),
            VersionComparison::Downgrade
        );
        assert_eq!(change(None, Some("1.0.0")), VersionComparison::Unknown);
        assert_eq!(change(Some("1.0.0"), None), VersionComparison::Unknown);
        assert_eq!(change(None, None), VersionComparison::Unknown);
    }

    #[test]
    fn serde_uses_the_string_form() {
        let value = serde_json::to_value(version("1.0.0-rc.1+b")).unwrap();
        assert_eq!(value, serde_json::json!("1.0.0-rc.1+b"));
        let parsed: TemplateVersion = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, version("1.0.0-rc.1+b"));
        assert!(serde_json::from_value::<TemplateVersion>(serde_json::json!("v1.0.0")).is_err());
    }
}
