//! Updates: a newer videx in the Downloads folder or on the site.
//!
//! - **Downloads**: a file named like `videx-0.2.0-x86_64.AppImage`
//!   (the version in the name; videx never runs a file to ask its version).
//! - **The site**: `latest.json` at the update address (settings:
//!   "update_url", "off" to never ask), today a stub at vide.mefox.dev:
//!   `{"version": "0.2.0", "url": "https://…/videx-0.2.0-x86_64.AppImage",
//!   "sha256": "…", "notes": "…"}`. The download must match the sha256.
//!
//! Installing replaces the program that runs: the AppImage itself (videx
//! knows it from $APPIMAGE) or the binary. The old one stays beside it as
//! `<name>.old`, so a bad update can be undone by hand.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_URL: &str = "https://vide.mefox.dev/videx/latest.json";
const MAX_DOWNLOAD: u64 = 512 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A file found on this computer.
    File(PathBuf),
    /// A download, with the sha256 it must have.
    Url { url: String, sha256: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    pub source: Source,
    pub notes: String,
}

impl Update {
    /// Where it comes from, for a person.
    pub fn from(&self) -> String {
        match &self.source {
            Source::File(p) => p.display().to_string(),
            Source::Url { url, .. } => url.clone(),
        }
    }
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// "1.2.3" (or "v1.2", "0.3.0-beta") as numbers to compare; None if it is
/// not a version.
pub fn parse(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty() && p.len() <= 4)
}

pub fn newer(a: &str, b: &str) -> bool {
    match (parse(a), parse(b)) {
        (Some(mut a), Some(mut b)) => {
            let n = a.len().max(b.len());
            a.resize(n, 0);
            b.resize(n, 0);
            a > b
        }
        _ => false,
    }
}

/// The version in a file name like `videx-0.2.0-x86_64.AppImage`.
pub fn version_in_name(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    // "videx-agent-…" was the old name
    let rest = lower
        .strip_prefix("videx-agent")
        .or_else(|| lower.strip_prefix("videx"))?;
    let rest = rest.trim_start_matches(['-', '_', '.', 'v']);
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let v = rest[..end].trim_end_matches('.');
    parse(v).map(|_| v.to_string())
}

/// The newest videx in `dir` that is newer than `than`.
pub fn find_in(dir: &Path, than: &str) -> Option<Update> {
    let mut best: Option<Update> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        // a finished download, not a browser's partial file
        if lower.ends_with(".part") || lower.ends_with(".crdownload") || lower.ends_with(".zip") {
            continue;
        }
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let Some(v) = version_in_name(&name) else {
            continue;
        };
        if !newer(&v, than) || best.as_ref().is_some_and(|b| !newer(&v, &b.version)) {
            continue;
        }
        best = Some(Update {
            version: v,
            source: Source::File(e.path()),
            notes: String::new(),
        });
    }
    best
}

/// The Downloads folder (as the desktop names it, or ~/Downloads).
pub fn downloads() -> Option<PathBuf> {
    dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
}

/// Asks the site; None when it has nothing newer or cannot be reached.
pub fn check_site(url: &str, than: &str) -> Result<Option<Update>, String> {
    let agent = crate::llm::http_agent(Duration::from_secs(10));
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("{url}: {}", resp.status()));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(64 << 10)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("{url}: not JSON: {e}"))?;
    let version = v["version"].as_str().unwrap_or("").to_string();
    let file = v["url"].as_str().unwrap_or("").to_string();
    let sha256 = v["sha256"].as_str().unwrap_or("").to_lowercase();
    if version.is_empty() || !newer(&version, than) {
        return Ok(None);
    }
    if !file.starts_with("https://") || sha256.len() != 64 {
        return Err(format!(
            "{url}: version {version} has no https url or sha256"
        ));
    }
    Ok(Some(Update {
        version,
        source: Source::Url { url: file, sha256 },
        notes: v["notes"].as_str().unwrap_or("").to_string(),
    }))
}

/// Looks in Downloads, then on the site (unless `url` is "off").
pub fn check(url: &str) -> Result<Option<Update>, String> {
    let local = downloads().and_then(|d| find_in(&d, current()));
    if url == "off" {
        return Ok(local);
    }
    let url = if url.is_empty() { DEFAULT_URL } else { url };
    match check_site(url, current()) {
        Ok(Some(r)) if local.as_ref().is_none_or(|l| newer(&r.version, &l.version)) => Ok(Some(r)),
        Ok(_) => Ok(local),
        // the site is a stub for now: a file in Downloads still counts
        Err(e) if local.is_none() => Err(e),
        Err(_) => Ok(local),
    }
}

/// The program to replace: the running AppImage, or this binary.
pub fn target() -> Result<PathBuf, String> {
    if let Ok(a) = std::env::var("APPIMAGE")
        && !a.is_empty()
    {
        return Ok(PathBuf::from(a));
    }
    std::env::current_exe().map_err(|e| e.to_string())
}

/// Puts the update in place of `target`; the old program stays as `.old`.
pub fn install(u: &Update, target: &Path) -> Result<(), String> {
    let dir = target.parent().ok_or("no folder for the program")?;
    let name = target
        .file_name()
        .ok_or("no program name")?
        .to_string_lossy()
        .into_owned();
    let new = dir.join(format!(".{name}.new"));
    let _ = std::fs::remove_file(&new);
    match &u.source {
        Source::File(p) => {
            std::fs::copy(p, &new).map_err(|e| format!("copying {}: {e}", p.display()))?;
        }
        Source::Url { url, sha256 } => {
            let agent = crate::llm::http_agent(Duration::from_secs(600));
            let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("{url}: {}", resp.status()));
            }
            let bytes = resp
                .body_mut()
                .with_config()
                .limit(MAX_DOWNLOAD)
                .read_to_vec()
                .map_err(|e| e.to_string())?;
            let got = hex(&Sha256::digest(&bytes));
            if got != *sha256 {
                return Err(format!(
                    "the download's sha256 is {got}, not {sha256}: not installed"
                ));
            }
            std::fs::write(&new, bytes).map_err(|e| e.to_string())?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    let old = dir.join(format!("{name}.old"));
    let _ = std::fs::remove_file(&old);
    // a running program can be renamed on Linux; then the new one takes its name
    if target.exists() {
        std::fs::rename(target, &old).map_err(|e| format!("moving the old program: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&new, target) {
        let _ = std::fs::rename(&old, target);
        return Err(format!("putting the new program in place: {e}"));
    }
    Ok(())
}

/// Starts the program again (the new one) with the same arguments.
pub fn restart(target: &Path) -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::Command::new(target)
        .args(args)
        .spawn()
        .map_err(|e| format!("starting {}: {e}", target.display()))?;
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1"));
        assert!(!newer("x", "0.1.0"));
        assert_eq!(parse("v0.3.0-beta"), Some(vec![0, 3, 0]));
    }

    #[test]
    fn names() {
        assert_eq!(
            version_in_name("videx-0.2.0-x86_64.AppImage").as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            version_in_name("videx_v1.4.AppImage").as_deref(),
            Some("1.4")
        );
        assert_eq!(version_in_name("videx.appimage"), None);
        assert_eq!(
            version_in_name("videx-agent-0.3.0-x86_64.AppImage").as_deref(),
            Some("0.3.0"),
            "the old name still counts"
        );
        assert_eq!(version_in_name("vimg-0.2.0.AppImage"), None);
    }

    #[test]
    fn finds_the_newest_and_installs_it() {
        let d = std::env::temp_dir().join(format!("videx-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, body) in [
            ("videx-0.0.1-x86_64.AppImage", "older"),
            ("videx-9.1.0-x86_64.AppImage", "newest"),
            ("videx-9.0.0-x86_64.AppImage", "newer"),
            ("videx-99.0.0-x86_64.AppImage.part", "partial"),
        ] {
            std::fs::write(d.join(n), body).unwrap();
        }
        let u = find_in(&d, "0.1.0").unwrap();
        assert_eq!(u.version, "9.1.0");
        let target = d.join("videx.appimage");
        std::fs::write(&target, "running").unwrap();
        install(&u, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "newest");
        assert_eq!(
            std::fs::read_to_string(d.join("videx.appimage.old")).unwrap(),
            "running"
        );
        assert!(find_in(&d, "9.1.0").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_download_must_match_its_sha256() {
        let d = std::env::temp_dir().join(format!("videx-upd2-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let u = Update {
            version: "9.0.0".into(),
            source: Source::Url {
                url: "https://127.0.0.1:1/x".into(),
                sha256: "0".repeat(64),
            },
            notes: String::new(),
        };
        let target = d.join("videx");
        std::fs::write(&target, "running").unwrap();
        assert!(install(&u, &target).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "running");
        let _ = std::fs::remove_dir_all(&d);
    }
}
