//! The self-updater's logic, without any network access (the front end downloads, this module decides and checks).
//!
//! * [`Version`]: the build-date version `YYYY.MM.DD[.N]` (a missing counter is 1) and its order.
//! * [`parse_release`]: GitHub's "latest release" JSON to a [`Release`]; [`Release::assets_for_install`] picks the
//!   zip `OpenTS-Tools-<version>-windows-x64.zip` and the checksum file `SHA256SUMS.txt`.
//! * [`expected_sha256`] / [`verify_sha256`]: the checksum file and the SHA-256 of downloaded bytes.
//! * [`extract_exe`]: only the root entry `OpenTS-Tools.exe` of the zip, nothing else is ever written.
//! * [`install_exe`] / [`replace_exe`]: the running exe becomes `OpenTS-Tools.exe.old`, the new one takes its place,
//!   and the old one is put back if that fails. [`remove_leftovers`] deletes the `.old` at the next start. Other files
//!   next to the exe (settings, caches) are never touched.
//! * [`allowed_url`] / [`asset_url_ok`]: which addresses the front end may contact at all.

use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The GitHub repository the releases come from.
pub const REPO: &str = "kaffeekode/OpenTS-Tools";
/// The API address of the latest published release (drafts and pre-releases are not returned by it).
pub const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/kaffeekode/OpenTS-Tools/releases/latest";
/// The name of the program file in the release zip and on disk.
pub const EXE_NAME: &str = "OpenTS-Tools.exe";
/// The name of the checksum asset of a release.
pub const SUMS_NAME: &str = "SHA256SUMS.txt";
/// Largest accepted program file and release zip (bytes).
pub const MAX_EXE_BYTES: u64 = 300 * 1024 * 1024;
/// Largest accepted release JSON and checksum file (bytes).
pub const MAX_JSON_BYTES: u64 = 1024 * 1024;
pub const MAX_SUMS_BYTES: u64 = 64 * 1024;
/// The settings file next to the program.
pub const SETTINGS_FILE: &str = "update_settings.txt";

/// Hosts the updater may contact: the API, and the hosts GitHub serves release downloads from (the download URL on
/// `github.com` redirects to one of the other two).
const ALLOWED_HOSTS: &[&str] = &["api.github.com", "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// What can go wrong; the front end turns each into a text saying what to do.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UpdateError {
    #[error("Antwort von GitHub nicht lesbar: {0}")]
    BadJson(String),
    #[error("Unbekanntes Versionsformat: {0}")]
    BadVersion(String),
    #[error("Release ohne Datei {0}")]
    NoZip(String),
    #[error("Release ohne {SUMS_NAME}")]
    NoChecksums,
    #[error("{SUMS_NAME} enthält keine Prüfsumme für {0}")]
    NoChecksumFor(String),
    #[error("Prüfsumme stimmt nicht")]
    ChecksumMismatch,
    #[error("Download-Adresse nicht erlaubt: {0}")]
    UrlNotAllowed(String),
    #[error("Zip nicht lesbar: {0}")]
    BadZip(String),
    #[error("Zip enthält keine {EXE_NAME}")]
    NoExeInZip,
    #[error("Zip enthält {EXE_NAME} mehrfach")]
    DuplicateExe,
    #[error("Zip enthält einen unsicheren Pfad: {0}")]
    UnsafeName(String),
    #[error("Datei zu groß")]
    TooLarge,
    #[error("{EXE_NAME} im Zip ist kein Windows-Programm")]
    NotAnExe,
    #[error("Neue Datei nicht schreibbar: {0}")]
    Stage(String),
    #[error("Programm nicht ersetzbar, nichts geändert: {0}")]
    Replace(String),
    #[error("Ersetzen fehlgeschlagen, alte Version wiederhergestellt: {0}")]
    RolledBack(String),
    #[error("Ersetzen und Zurückrollen fehlgeschlagen: {0}; die alte Version liegt als {EXE_NAME}.old daneben")]
    RollbackFailed(String),
}

/// A build-date version `YYYY.MM.DD` with the counter of builds on that day (1 when it is not written).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Version {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub build: u32,
}

impl Version {
    /// `2026.12.20`, `2026.12.20.2` or a tag `v2026.12.20.2`; `None` for anything else.
    pub fn parse(text: &str) -> Option<Version> {
        let t = text.trim();
        let t = t.strip_prefix('v').or_else(|| t.strip_prefix('V')).unwrap_or(t);
        let parts: Vec<&str> = t.split('.').collect();
        if !(3..=4).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
        let v = Version { year: n[0], month: n[1], day: n[2], build: n.get(3).copied().unwrap_or(1) };
        (v.year >= 2000 && (1..=12).contains(&v.month) && (1..=31).contains(&v.day) && v.build >= 1).then_some(v)
    }

    fn key(&self) -> (u32, u32, u32, u32) {
        (self.year, self.month, self.day, self.build)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    /// `2026.12.20` for the first build of a day, `2026.12.20.2` for the second.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}.{:02}", self.year, self.month, self.day)?;
        if self.build > 1 {
            write!(f, ".{}", self.build)?;
        }
        Ok(())
    }
}

/// One downloadable file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// The parts of a GitHub release the updater uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub html_url: String,
    pub body: String,
    pub assets: Vec<Asset>,
}

/// The name of the Windows zip of a version, as the release pipeline writes it.
pub fn zip_name(v: &Version) -> String {
    format!("OpenTS-Tools-{v}-windows-x64.zip")
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }

    /// The zip and the checksum file. The zip must exist; the checksum file is optional here (the front end refuses
    /// to install without it, but can still say that a version exists).
    pub fn assets_for_install(&self) -> Result<(&Asset, Option<&Asset>), UpdateError> {
        let name = zip_name(&self.version);
        let zip = self.asset(&name).ok_or(UpdateError::NoZip(name))?;
        Ok((zip, self.asset(SUMS_NAME)))
    }
}

/// Parses GitHub's `releases/latest` response.
pub fn parse_release(json: &str) -> Result<Release, UpdateError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| UpdateError::BadJson(e.to_string()))?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let tag = s("tag_name");
    if tag.is_empty() {
        return Err(UpdateError::BadJson("tag_name".into()));
    }
    let version = Version::parse(&tag).ok_or_else(|| UpdateError::BadVersion(tag.clone()))?;
    let assets = v
        .get("assets")
        .and_then(|a| a.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let name = a.get("name")?.as_str()?.to_string();
                    let url = a.get("browser_download_url")?.as_str()?.to_string();
                    let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
                    Some(Asset { name, url, size })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release { tag, version, html_url: s("html_url"), body: s("body"), assets })
}

/// `https://<host>/…` with a host the updater may contact (no user info, no port, no other scheme).
pub fn allowed_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.contains(['@', ':']) && ALLOWED_HOSTS.iter().any(|h| host.eq_ignore_ascii_case(h))
}

/// A release asset address of this repository (`https://github.com/<repo>/releases/download/…`).
pub fn asset_url_ok(url: &str) -> bool {
    url.starts_with(&format!("https://github.com/{REPO}/releases/download/")) && !url.contains("..") && allowed_url(url)
}

/// `(lower-case hex, file name)` per line of a checksum file (`<hex>  <name>`, also `<hex> *<name>`).
pub fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start_matches('\u{feff}').trim();
            let (hex, name) = l.split_once(char::is_whitespace)?;
            let name = name.trim_start().trim_start_matches('*').trim();
            (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty()).then(|| (hex.to_ascii_lowercase(), name.to_string()))
        })
        .collect()
}

/// The checksum of `file` in a checksum file.
pub fn expected_sha256(sums: &str, file: &str) -> Option<String> {
    parse_sums(sums).into_iter().find(|(_, n)| n == file).map(|(h, _)| h)
}

/// SHA-256 of `bytes` as lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `bytes` have the SHA-256 `expected_hex` (case ignored).
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    expected_hex.len() == 64 && sha256_hex(bytes).eq_ignore_ascii_case(expected_hex)
}

/// A zip entry name that could leave the target folder or name a drive.
fn unsafe_name(name: &str) -> bool {
    name.starts_with(['/', '\\']) || name.contains(':') || name.split(['/', '\\']).any(|p| p == "..")
}

/// The bytes of the root entry `OpenTS-Tools.exe` of a release zip. Other entries (licence, readme) are ignored and
/// never written; an entry with an unsafe path, a second program entry, an oversize entry or a file that is not a
/// Windows program refuses the whole zip.
pub fn extract_exe(zip_bytes: &[u8], max: u64) -> Result<Vec<u8>, UpdateError> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).map_err(|e| UpdateError::BadZip(e.to_string()))?;
    let mut found: Option<usize> = None;
    for i in 0..zip.len() {
        let name = match zip.name_for_index(i) {
            Some(Ok(n)) => n.into_owned(),
            Some(Err(e)) => return Err(UpdateError::BadZip(e.to_string())),
            None => return Err(UpdateError::BadZip(format!("entry {i}"))),
        };
        if unsafe_name(&name) {
            return Err(UpdateError::UnsafeName(name));
        }
        if name.eq_ignore_ascii_case(EXE_NAME) {
            if found.is_some() {
                return Err(UpdateError::DuplicateExe);
            }
            found = Some(i);
        }
    }
    let i = found.ok_or(UpdateError::NoExeInZip)?;
    let entry = zip.by_index(i).map_err(|e| UpdateError::BadZip(e.to_string()))?;
    if entry.size() > max {
        return Err(UpdateError::TooLarge);
    }
    let mut out = Vec::with_capacity(entry.size() as usize);
    entry.take(max + 1).read_to_end(&mut out).map_err(|e| UpdateError::BadZip(e.to_string()))?;
    if out.len() as u64 > max {
        return Err(UpdateError::TooLarge);
    }
    if !out.starts_with(b"MZ") {
        return Err(UpdateError::NotAnExe);
    }
    Ok(out)
}

/// `<exe>.<suffix>` next to the program.
pub fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".");
    s.push(suffix);
    PathBuf::from(s)
}

/// Writes the new program as `<exe>.new` and puts it in place with [`replace_exe`].
pub fn install_exe(exe: &Path, new_exe: &[u8]) -> Result<(), UpdateError> {
    let staged = sibling(exe, "new");
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&staged)?;
        std::io::Write::write_all(&mut f, new_exe)?;
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&staged);
        return Err(UpdateError::Stage(e.to_string()));
    }
    replace_exe(exe, &staged)
}

/// Renames `exe` to `<exe>.old` (Windows allows that for a running program) and moves `staged` to `exe`. When the move
/// fails, `<exe>.old` is renamed back so the old program stays in place.
pub fn replace_exe(exe: &Path, staged: &Path) -> Result<(), UpdateError> {
    let old = sibling(exe, "old");
    match std::fs::remove_file(&old) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            let _ = std::fs::remove_file(staged);
            return Err(UpdateError::Replace(format!("{}: {e}", old.display())));
        }
    }
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(staged);
        return Err(UpdateError::Replace(e.to_string()));
    }
    if let Err(e) = std::fs::rename(staged, exe) {
        let _ = std::fs::remove_file(staged);
        return match std::fs::rename(&old, exe) {
            Ok(()) => Err(UpdateError::RolledBack(e.to_string())),
            Err(e2) => Err(UpdateError::RollbackFailed(format!("{e}; {e2}"))),
        };
    }
    Ok(())
}

/// Deletes `<exe>.old` and `<exe>.new` of an earlier update (errors are ignored: the old program may still be ending).
pub fn remove_leftovers(exe: &Path) {
    for s in ["old", "new"] {
        let _ = std::fs::remove_file(sibling(exe, s));
    }
}

/// A build that must not replace itself: the file is not named `OpenTS-Tools.exe` or lies in a `target` folder.
pub fn is_dev_build(exe: &Path) -> bool {
    let named = exe.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(EXE_NAME));
    let in_target = exe.parent().is_some_and(|p| p.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("target")));
    !named || in_target
}

/// The "check at start" setting from `update_settings.txt` (`check_on_start=1` / `0`); on when missing or unreadable.
pub fn parse_check_on_start(text: &str) -> bool {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "check_on_start")
        .map(|(_, v)| !matches!(v.trim(), "0" | "false" | "off" | "no"))
        .unwrap_or(true)
}

/// The text of `update_settings.txt`.
pub fn format_settings(check_on_start: bool) -> String {
    format!("check_on_start={}\n", u8::from(check_on_start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn v(t: &str) -> Version {
        Version::parse(t).unwrap()
    }

    #[test]
    fn versions_compare_by_date_and_counter() {
        assert_eq!(v("v2026.12.20"), v("2026.12.20.1"));
        assert!(v("2026.12.20.2") > v("2026.12.20"));
        assert!(v("2026.12.20.10") > v("2026.12.20.9"));
        assert!(v("2026.12.21") > v("2026.12.20.5"));
        assert!(v("2027.01.01") > v("2026.12.31.3"));
        assert!(v("2026.10.01") > v("2026.09.30"));
        assert!(v("2026.2.1") < v("2026.10.1"));
        assert_eq!(v("v2026.12.20.2").to_string(), "2026.12.20.2");
        assert_eq!(v("2026.1.5").to_string(), "2026.01.05");
        for bad in ["", "v", "2026.12", "2026.12.20.2.1", "2026.13.01", "2026.12.32", "2026.12.20.0", "2026.12.x", "v1.2.3", "2026..20", "-2026.12.20"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    const SAMPLE: &str = r#"{
      "url": "https://api.github.com/repos/kaffeekode/OpenTS-Tools/releases/1",
      "html_url": "https://github.com/kaffeekode/OpenTS-Tools/releases/tag/v2026.12.20.2",
      "id": 1, "tag_name": "v2026.12.20.2", "name": "2026.12.20.2", "draft": false, "prerelease": false,
      "author": {"login": "x", "id": 2},
      "assets": [
        {"name": "OpenTS-Tools-2026.12.20.2-windows-x64.zip", "size": 12345678, "content_type": "application/zip",
         "browser_download_url": "https://github.com/kaffeekode/OpenTS-Tools/releases/download/v2026.12.20.2/OpenTS-Tools-2026.12.20.2-windows-x64.zip"},
        {"name": "SHA256SUMS.txt", "size": 110,
         "browser_download_url": "https://github.com/kaffeekode/OpenTS-Tools/releases/download/v2026.12.20.2/SHA256SUMS.txt"}
      ],
      "body": "Unofficial build of 2026.12.20.2."
    }"#;

    #[test]
    fn release_json_is_parsed() {
        let r = parse_release(SAMPLE).unwrap();
        assert_eq!(r.version, v("2026.12.20.2"));
        assert_eq!(r.tag, "v2026.12.20.2");
        assert!(r.html_url.ends_with("v2026.12.20.2"));
        assert_eq!(r.body, "Unofficial build of 2026.12.20.2.");
        let (zip, sums) = r.assets_for_install().unwrap();
        assert_eq!(zip.size, 12_345_678);
        assert!(asset_url_ok(&zip.url));
        assert!(asset_url_ok(&sums.unwrap().url));
    }

    #[test]
    fn missing_assets_are_reported() {
        let no_sums = SAMPLE.replace("\"SHA256SUMS.txt\"", "\"other.txt\"");
        let r = parse_release(&no_sums).unwrap();
        assert!(r.assets_for_install().unwrap().1.is_none());
        let no_zip = SAMPLE.replace("-windows-x64.zip\", \"size\"", "-linux.zip\", \"size\"");
        let r = parse_release(&no_zip).unwrap();
        assert_eq!(r.assets_for_install().unwrap_err(), UpdateError::NoZip("OpenTS-Tools-2026.12.20.2-windows-x64.zip".into()));
        let none = r#"{"tag_name": "v2026.12.20", "html_url": "", "body": null}"#;
        let r = parse_release(none).unwrap();
        assert!(r.assets.is_empty());
        assert!(matches!(r.assets_for_install(), Err(UpdateError::NoZip(_))));
        assert!(matches!(parse_release("{\"tag_name\": \"latest\"}"), Err(UpdateError::BadVersion(_))));
        assert!(matches!(parse_release("{}"), Err(UpdateError::BadJson(_))));
        assert!(matches!(parse_release("<html>"), Err(UpdateError::BadJson(_))));
    }

    #[test]
    fn only_github_https_is_allowed() {
        assert!(allowed_url(LATEST_RELEASE_URL));
        assert!(allowed_url("https://objects.githubusercontent.com/a?b=c"));
        assert!(allowed_url("https://release-assets.githubusercontent.com/x"));
        for bad in [
            "http://api.github.com/x",
            "https://api.github.com.evil.example/x",
            "https://evil.example/api.github.com",
            "https://user@github.com/x",
            "https://github.com:8443/x",
            "ftp://github.com/x",
            "https://gist.github.com/x",
        ] {
            assert!(!allowed_url(bad), "{bad}");
        }
        assert!(!asset_url_ok("https://github.com/someone/else/releases/download/v1/x.zip"));
        assert!(!asset_url_ok("https://github.com/kaffeekode/OpenTS-Tools/releases/download/../../x"));
    }

    #[test]
    fn checksums_are_parsed_and_verified() {
        let data = b"hello update";
        let hex = sha256_hex(data);
        assert_eq!(hex.len(), 64);
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        let sums = format!("\u{feff}{}  OpenTS-Tools-2026.12.20-windows-x64.zip\r\n{} *other.zip\nnot a line\n", hex.to_uppercase(), "a".repeat(64));
        assert_eq!(expected_sha256(&sums, "OpenTS-Tools-2026.12.20-windows-x64.zip").as_deref(), Some(hex.as_str()));
        assert_eq!(expected_sha256(&sums, "other.zip"), Some("a".repeat(64)));
        assert_eq!(expected_sha256(&sums, "missing.zip"), None);
        assert_eq!(parse_sums(&sums).len(), 2);
        assert!(verify_sha256(data, &hex));
        assert!(verify_sha256(data, &hex.to_uppercase()));
        assert!(!verify_sha256(b"hello updatE", &hex));
        assert!(!verify_sha256(data, ""));
        assert!(!verify_sha256(data, &hex[..63]));
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn only_the_exe_is_extracted() {
        let exe = b"MZ\x90\x00 fake program";
        let z = zip_of(&[("OpenTS-Tools.exe", exe), ("LICENSE", b"AGPL"), ("README.md", b"# readme")]);
        assert_eq!(extract_exe(&z, MAX_EXE_BYTES).unwrap(), exe.to_vec());
        // a program in a sub folder is not the program
        let z = zip_of(&[("dist/OpenTS-Tools.exe", exe)]);
        assert_eq!(extract_exe(&z, MAX_EXE_BYTES).unwrap_err(), UpdateError::NoExeInZip);
        for bad in ["../OpenTS-Tools.exe", "a/../../x.dll", "/OpenTS-Tools.exe", "\\evil.exe", "C:/Windows/x.exe", "a\\..\\b"] {
            let z = zip_of(&[("OpenTS-Tools.exe", exe), (bad, b"x")]);
            assert_eq!(extract_exe(&z, MAX_EXE_BYTES).unwrap_err(), UpdateError::UnsafeName(bad.into()), "{bad}");
        }
        let z = zip_of(&[("OpenTS-Tools.exe", exe), ("opents-tools.EXE", exe)]);
        assert_eq!(extract_exe(&z, MAX_EXE_BYTES).unwrap_err(), UpdateError::DuplicateExe);
        let z = zip_of(&[("OpenTS-Tools.exe", b"#!/bin/sh")]);
        assert_eq!(extract_exe(&z, MAX_EXE_BYTES).unwrap_err(), UpdateError::NotAnExe);
        let big = [b"MZ".as_slice(), &[0u8; 100]].concat();
        let z = zip_of(&[("OpenTS-Tools.exe", &big)]);
        assert_eq!(extract_exe(&z, 50).unwrap_err(), UpdateError::TooLarge);
        assert_eq!(extract_exe(&z, 102).unwrap().len(), 102);
        assert!(matches!(extract_exe(b"not a zip", MAX_EXE_BYTES), Err(UpdateError::BadZip(_))));
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts_update_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn replace_keeps_settings_and_cleans_up() {
        let d = temp_dir("ok");
        let exe = d.join(EXE_NAME);
        std::fs::write(&exe, b"old program").unwrap();
        std::fs::write(d.join("vehicle_template.txt"), b"prefs").unwrap();
        std::fs::write(sibling(&exe, "old"), b"leftover of an earlier update").unwrap();
        install_exe(&exe, b"new program").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new program");
        assert_eq!(std::fs::read(sibling(&exe, "old")).unwrap(), b"old program");
        assert!(!sibling(&exe, "new").exists());
        assert_eq!(std::fs::read(d.join("vehicle_template.txt")).unwrap(), b"prefs");
        remove_leftovers(&exe);
        assert!(!sibling(&exe, "old").exists());
        assert_eq!(std::fs::read(&exe).unwrap(), b"new program");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn replace_rolls_back_when_the_move_fails() {
        let d = temp_dir("rollback");
        let exe = d.join(EXE_NAME);
        std::fs::write(&exe, b"old program").unwrap();
        // the staged file does not exist, so moving it into place fails after the old one was renamed
        let err = replace_exe(&exe, &d.join("missing.new")).unwrap_err();
        assert!(matches!(err, UpdateError::RolledBack(_)), "{err:?}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old program");
        assert!(!sibling(&exe, "old").exists());
        // no program to rename: nothing changes
        let none = d.join("absent").join(EXE_NAME);
        let staged = d.join("staged");
        std::fs::write(&staged, b"x").unwrap();
        assert!(matches!(replace_exe(&none, &staged), Err(UpdateError::Replace(_))));
        assert!(!staged.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dev_builds_are_recognised() {
        assert!(!is_dev_build(Path::new(r"C:\Games\OpenTS\OpenTS-Tools.exe")));
        assert!(is_dev_build(Path::new(r"C:\src\rust\target\release\OpenTS-Tools.exe")));
        assert!(is_dev_build(Path::new(r"C:\Games\OpenTS\OpenTS-Tools (1).exe")));
        assert!(is_dev_build(Path::new(r"C:\Games\OpenTS\ts-app.exe")));
    }

    #[test]
    fn settings_default_to_on() {
        assert!(parse_check_on_start(""));
        assert!(parse_check_on_start("garbage"));
        assert!(!parse_check_on_start(&format_settings(false)));
        assert!(parse_check_on_start(&format_settings(true)));
        assert!(!parse_check_on_start("x=1\r\ncheck_on_start = 0\r\n"));
    }
}
