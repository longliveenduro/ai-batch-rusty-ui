//! Einheitliche Versionsauflösung (Single Source of Truth aus Git-Tag und Manifest).
//!
//! Dieses Modul nutzt ausschließlich `std`, damit es ohne Code-Duplikation sowohl
//! in `crates/aibui-core/build.rs` als auch zur Laufzeit in `aibui-core`
//! eingebunden werden kann.

use std::cmp::Ordering;

/// Zentrale Anwendungsversion für UI (`app_info`), HTTP-`User-Agent` und Logging.
pub const APP_VERSION: &str = match option_env!("AIBUI_APP_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// Zerlegte, strikt validierte SemVer-2.0.0-Version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
    pub raw: String,
}

fn is_canonical_digits(part: &str) -> bool {
    let valid_lead = matches!(part.as_bytes(), [b'0'] | [b'1'..=b'9', ..]);
    valid_lead && part.bytes().all(|b| b.is_ascii_digit())
}

fn parse_numeric_core_part(part: &str) -> Option<u64> {
    is_canonical_digits(part)
        .then(|| part.parse().ok())
        .flatten()
}

fn is_valid_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn are_valid_dot_identifiers(value: &str) -> bool {
    !value.is_empty()
        && value
            .split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(is_valid_ident_char))
}

fn split_core_and_prerelease(without_build: &str) -> (&str, Option<&str>) {
    match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    }
}

fn split_build_metadata(raw: &str) -> Option<&str> {
    match raw.split_once('+') {
        Some((before, build)) => are_valid_dot_identifiers(build).then_some(before),
        None => Some(raw),
    }
}

fn parse_core_triple(core: &str) -> Option<(u64, u64, u64)> {
    let mut parts = core.split('.');
    let major = parse_numeric_core_part(parts.next()?)?;
    let minor = parse_numeric_core_part(parts.next()?)?;
    let patch = parse_numeric_core_part(parts.next()?)?;
    parts.next().is_none().then_some((major, minor, patch))
}

/// Parst eine strikte SemVer-2.0.0-Version (ohne führendes `v`).
pub fn parse_semver(input: &str) -> Option<SemVer> {
    let raw = input.trim();
    let without_build = split_build_metadata(raw)?;
    let (core, pre_opt) = split_core_and_prerelease(without_build);
    if let Some(pre) = pre_opt
        && !are_valid_dot_identifiers(pre)
    {
        return None;
    }
    let (major, minor, patch) = parse_core_triple(core)?;
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease: pre_opt.map(ToOwned::to_owned),
        raw: raw.to_string(),
    })
}

fn is_numeric_segment(seg: &str) -> bool {
    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit())
}

fn compare_prerelease_segment(a: &str, b: &str) -> Ordering {
    match (is_numeric_segment(a), is_numeric_segment(b)) {
        (true, true) => {
            let na = a.parse::<u128>().unwrap_or(0);
            let nb = b.parse::<u128>().unwrap_or(0);
            na.cmp(&nb).then_with(|| a.cmp(b))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

fn compare_prerelease_parts(a: &str, b: &str) -> Ordering {
    let parts_a: Vec<&str> = a.split('.').collect();
    let parts_b: Vec<&str> = b.split('.').collect();
    parts_a
        .iter()
        .zip(&parts_b)
        .map(|(sa, sb)| compare_prerelease_segment(sa, sb))
        .find(|ord| *ord != Ordering::Equal)
        .unwrap_or_else(|| parts_a.len().cmp(&parts_b.len()))
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pre_a), Some(pre_b)) => compare_prerelease_parts(pre_a, pre_b),
    }
}

/// Vergleicht zwei SemVer-Versionen nach SemVer 2.0.0 §11 (Build-Metadaten ignoriert).
pub fn compare_semver(a: &SemVer, b: &SemVer) -> Ordering {
    (a.major, a.minor, a.patch)
        .cmp(&(b.major, b.minor, b.patch))
        .then_with(|| compare_prerelease(a.prerelease.as_deref(), b.prerelease.as_deref()))
}

fn is_git_commit_hash_token(token: &str) -> bool {
    token
        .strip_prefix('g')
        .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Parst die Ausgabe von `git describe --tags --match "v[0-9]*" --long`.
pub fn parse_git_describe(raw: &str) -> Option<(SemVer, u64)> {
    let trimmed = raw.trim();
    let (prefix, hash_token) = trimmed.rsplit_once('-')?;
    if !is_git_commit_hash_token(hash_token) {
        return None;
    }
    let (tag_token, distance_token) = prefix.rsplit_once('-')?;
    let distance = distance_token.parse::<u64>().ok()?;
    let version_str = tag_token.strip_prefix('v')?;
    let semver = parse_semver(version_str)?;
    Some((semver, distance))
}

fn is_dev_prerelease(pre: &str) -> bool {
    pre == "dev" || pre.ends_with(".dev") || pre.ends_with("-dev")
}

/// Erzeugt die abgeleitete Entwicklerversion für Commits nach einem Release-Tag.
pub fn format_dev_version(tag: &SemVer) -> String {
    match tag.prerelease.as_deref() {
        None => format!("{}.{}.{}-dev", tag.major, tag.minor, tag.patch),
        Some(pre) if is_dev_prerelease(pre) => {
            format!("{}.{}.{}-{pre}", tag.major, tag.minor, tag.patch)
        }
        Some(pre) => format!("{}.{}.{}-{pre}.dev", tag.major, tag.minor, tag.patch),
    }
}

fn parse_env_override(env_version: Option<&str>) -> Option<String> {
    let trimmed = env_version?.trim();
    let candidate = trimmed.strip_prefix('v').unwrap_or(trimmed);
    Some(parse_semver(candidate)?.raw)
}

fn resolve_from_describe(tag: &SemVer, distance: u64, manifest_version: &str) -> String {
    if distance == 0 {
        return tag.raw.clone();
    }
    if let Some(manifest) = parse_semver(manifest_version)
        && compare_semver(&manifest, tag) == Ordering::Greater
    {
        return manifest.raw;
    }
    format_dev_version(tag)
}

/// Ermittelt die finale Anwendungsversion nach deterministischer Vorrangregel:
/// 1. Gültiges `AIBUI_VERSION`-Override (mit optionalem führendem `v`).
/// 2. `git describe`: exakter Tag (`distance == 0`) gewinnt immer; bei `distance > 0`
///    gewinnt ein strikt höheres Manifest, sonst die abgeleitete `-dev`-Version.
/// 3. Fallback auf die Manifest-Version (Shallow-Clone, Tarball oder fehlendes Git).
pub fn resolve_app_version(
    env_version: Option<&str>,
    manifest_version: &str,
    git_describe: Option<&str>,
) -> String {
    if let Some(override_ver) = parse_env_override(env_version) {
        return override_ver;
    }
    if let Some((tag, distance)) = git_describe.and_then(parse_git_describe) {
        return resolve_from_describe(&tag, distance, manifest_version);
    }
    manifest_version.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_version_is_always_valid_semver() {
        assert!(
            parse_semver(APP_VERSION).is_some(),
            "APP_VERSION '{APP_VERSION}' ist keine gültige SemVer-Version"
        );
    }

    #[test]
    fn parse_semver_accepts_valid_and_rejects_invalid_strings() {
        assert_eq!(
            parse_semver("0.3.0"),
            Some(SemVer {
                major: 0,
                minor: 3,
                patch: 0,
                prerelease: None,
                raw: "0.3.0".to_string(),
            })
        );
        assert_eq!(
            parse_semver("1.2.3-rc.1+build.4"),
            Some(SemVer {
                major: 1,
                minor: 2,
                patch: 3,
                prerelease: Some("rc.1".to_string()),
                raw: "1.2.3-rc.1+build.4".to_string(),
            })
        );
        assert!(parse_semver("v0.3.0").is_none());
        assert!(parse_semver("01.0.0").is_none());
        assert!(parse_semver("1.2").is_none());
        assert!(parse_semver("1.2.3-").is_none());
        assert!(parse_semver("1.2.3+").is_none());
        assert!(parse_semver("1.2.3-rc..1").is_none());
        assert!(parse_semver("1.2.3-rc_1").is_none());
    }

    #[test]
    fn compare_semver_follows_precedence_rules() {
        let ord =
            |a: &str, b: &str| compare_semver(&parse_semver(a).unwrap(), &parse_semver(b).unwrap());
        assert_eq!(ord("0.3.0", "0.3.0-rc.1"), Ordering::Greater);
        assert_eq!(ord("0.3.0-rc.2", "0.3.0-rc.10"), Ordering::Less);
        assert_eq!(ord("0.3.0-1", "0.3.0-alpha"), Ordering::Less);
        assert_eq!(ord("0.3.0-alpha", "0.3.0-alpha.1"), Ordering::Less);
        assert_eq!(ord("0.3.0-alpha", "0.3.0-beta"), Ordering::Less);
        assert_eq!(ord("0.3.0+build.1", "0.3.0+build.2"), Ordering::Equal);
        assert_eq!(ord("0.4.0", "0.3.9"), Ordering::Greater);
    }

    #[test]
    fn parse_git_describe_handles_stable_prerelease_and_invalid() {
        assert_eq!(
            parse_git_describe("v0.3.0-0-g13dc2f5\n"),
            Some((parse_semver("0.3.0").unwrap(), 0))
        );
        assert_eq!(
            parse_git_describe("v0.4.0-rc.1-11-gabcdef0"),
            Some((parse_semver("0.4.0-rc.1").unwrap(), 11))
        );
        assert!(parse_git_describe("0.3.0-0-g13dc2f5").is_none());
        assert!(parse_git_describe("v0.3.0-0-x13dc2f5").is_none());
        assert!(parse_git_describe("v0.3.0-abc-g13dc2f5").is_none());
        assert!(parse_git_describe("v0.3.0").is_none());
    }

    #[test]
    fn format_dev_version_avoids_duplicate_dev_suffix() {
        assert_eq!(
            format_dev_version(&parse_semver("0.3.0").unwrap()),
            "0.3.0-dev"
        );
        assert_eq!(
            format_dev_version(&parse_semver("0.4.0-rc.1").unwrap()),
            "0.4.0-rc.1.dev"
        );
        assert_eq!(
            format_dev_version(&parse_semver("0.4.0-dev").unwrap()),
            "0.4.0-dev"
        );
        assert_eq!(
            format_dev_version(&parse_semver("0.4.0-rc.1.dev").unwrap()),
            "0.4.0-rc.1.dev"
        );
        assert_eq!(
            format_dev_version(&parse_semver("0.4.0-rc.1-dev").unwrap()),
            "0.4.0-rc.1-dev"
        );
    }

    #[test]
    fn resolve_app_version_applies_priority_rules() {
        // 1. AIBUI_VERSION gewinnt (mit/ohne v); ungültiges Override wird ignoriert.
        assert_eq!(
            resolve_app_version(Some("v1.2.3-rc.1"), "0.1.0", Some("v0.3.0-0-gabcdef0")),
            "1.2.3-rc.1"
        );
        assert_eq!(
            resolve_app_version(Some("1.2.3"), "0.1.0", Some("v0.3.0-5-gabcdef0")),
            "1.2.3"
        );
        assert_eq!(
            resolve_app_version(Some("ungueltig"), "0.1.0", Some("v0.3.0-0-gabcdef0")),
            "0.3.0"
        );
        // 2. Exakter Tag (distance == 0) gewinnt selbst über höheres Manifest.
        assert_eq!(
            resolve_app_version(None, "0.5.0", Some("v0.3.0-0-gabcdef0")),
            "0.3.0"
        );
        assert_eq!(
            resolve_app_version(None, "0.1.0", Some("v0.4.0-rc.1-0-gabcdef0")),
            "0.4.0-rc.1"
        );
        // 3. distance > 0: strikt höheres Manifest gewinnt, sonst abgeleitete Dev-Version.
        assert_eq!(
            resolve_app_version(None, "0.1.0", Some("v0.3.0-11-g13dc2f5")),
            "0.3.0-dev"
        );
        assert_eq!(
            resolve_app_version(None, "0.3.0", Some("v0.3.0-11-g13dc2f5")),
            "0.3.0-dev"
        );
        assert_eq!(
            resolve_app_version(None, "0.5.0", Some("v0.3.0-11-g13dc2f5")),
            "0.5.0"
        );
        assert_eq!(
            resolve_app_version(None, "0.1.0", Some("v0.4.0-rc.1-3-g13dc2f5")),
            "0.4.0-rc.1.dev"
        );
        // 4. Fallback ohne gültigen Git-Tag.
        assert_eq!(resolve_app_version(None, "0.1.0", None), "0.1.0");
        assert_eq!(
            resolve_app_version(None, " 0.2.0 ", Some("invalid")),
            "0.2.0"
        );
    }
}
