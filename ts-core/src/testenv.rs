//! Locations of optional, machine-specific test inputs.
//!
//! Several tests compare against a real RailWorks installation or against reference files recorded from a real run.
//! Nothing of that ships with this repository, so those tests are opt-in: they read their
//! inputs from environment variables and return early (skip) when a variable is unset or a file is
//! missing. On a clean clone `cargo test` therefore stays green.
//!
//! * `TS_RAILWORKS` - the RailWorks install folder (contains `Assets`, `Content`, `serz64.exe`).
//! * `TS_TEST_DATA` - a folder with reference files (before/after pairs recorded from a real run). The layout is
//!   documented in the README ("Opt-in tests").
//!
//! This module is plain library code (not `#[cfg(test)]`) so that integration tests under
//! `tests/` can use it as `ts_core::testenv`. The application does not use it.

use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    let v = std::env::var_os(name)?;
    if v.is_empty() {
        return None;
    }
    let p = PathBuf::from(v);
    p.is_dir().then_some(p)
}

/// RailWorks install folder from `TS_RAILWORKS`, if set and existing.
pub fn railworks() -> Option<PathBuf> {
    env_dir("TS_RAILWORKS")
}

/// Folder with reference/sandbox files from `TS_TEST_DATA`, if set and existing.
pub fn data_dir() -> Option<PathBuf> {
    env_dir("TS_TEST_DATA")
}

/// A file below `TS_TEST_DATA` (relative path with `/`), if it exists.
pub fn data_file(rel: &str) -> Option<PathBuf> {
    let p = data_dir()?.join(rel);
    p.is_file().then_some(p)
}

/// Contents of a text file below `TS_TEST_DATA` (BOM kept), if it exists and is readable.
pub fn data_text(rel: &str) -> Option<String> {
    std::fs::read_to_string(data_file(rel)?).ok()
}

/// `true` when `p` is an existing directory; convenience for tests that need a sub-folder.
pub fn is_dir(p: &Path) -> bool {
    p.is_dir()
}

/// QD files discovered for the data-agnostic tests (converted XML text).
#[derive(Debug, Default, Clone)]
pub struct QdSamples {
    /// A QD consist that passes `check_qd` and has at least one vehicle.
    pub consist: Option<String>,
    /// A QD fragment that passes `check_qd`.
    pub fragment: Option<String>,
    /// A consist with at least two `ValidBuildAndDriveRoutes` entries (absent in some installs).
    pub multi_route: Option<String>,
    /// Source `.bin` of `consist` when it came from the install (not from `TS_TEST_DATA`).
    pub consist_bin: Option<PathBuf>,
}

impl QdSamples {
    fn complete(&self) -> bool {
        self.consist.is_some() && self.fragment.is_some() && self.multi_route.is_some()
    }

    fn offer(&mut self, xml: String, bin: Option<&Path>) {
        use crate::consists::{parse_consist, ConsistKind};
        let Some(c) = parse_consist(&xml) else { return };
        if !crate::qd::check_qd(&xml).is_empty() || c.vehicles.is_empty() {
            return;
        }
        match c.kind {
            ConsistKind::Fragment => {
                self.fragment.get_or_insert(xml);
            }
            ConsistKind::Consist => {
                if crate::qd::valid_routes(&xml).len() >= 2 && self.multi_route.is_none() {
                    self.multi_route = Some(xml.clone());
                }
                if self.consist.is_none() {
                    self.consist = Some(xml);
                    self.consist_bin = bin.map(Path::to_path_buf);
                }
            }
        }
    }
}

/// Max number of PreLoad `.bin` files converted during discovery.
const QD_SCAN_LIMIT: usize = 300;

/// QD consist/fragment samples, found once per test process: first `qd/*.xml` below `TS_TEST_DATA`
/// (optional), then `Assets\<Provider>\<Product>\PreLoad\*.bin` of `TS_RAILWORKS`, converted with
/// serz64 into the OS temp dir (nothing is written to the install). Empty when nothing is available.
pub fn qd_samples() -> &'static QdSamples {
    static CELL: std::sync::OnceLock<QdSamples> = std::sync::OnceLock::new();
    CELL.get_or_init(discover_qd)
}

fn subdirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

fn discover_qd() -> QdSamples {
    use rayon::prelude::*;
    let mut s = QdSamples::default();
    if let Some(d) = data_dir() {
        for e in std::fs::read_dir(d.join("qd")).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) {
                if let Ok(b) = std::fs::read(&p) {
                    s.offer(String::from_utf8_lossy(&b).into_owned(), None);
                }
            }
        }
    }
    let Some(rw) = railworks() else { return s };
    let serz = rw.join("serz64.exe");
    if s.complete() || !serz.is_file() {
        return s;
    }
    // Assets\<Provider>\<Product>\PreLoad
    let mut bins: Vec<PathBuf> = Vec::new();
    'outer: for prov in subdirs(&rw.join("Assets")) {
        for prod in subdirs(&prov) {
            for pre in subdirs(&prod) {
                if !pre.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("preload")) {
                    continue;
                }
                for e in std::fs::read_dir(&pre).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bin")) {
                        bins.push(p);
                        if bins.len() >= QD_SCAN_LIMIT {
                            break 'outer;
                        }
                    }
                }
            }
        }
    }
    let tmp = std::env::temp_dir().join(format!("ts-tools-qd-discover-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let mut n = 0usize;
    for chunk in bins.chunks(16) {
        let found: Vec<(PathBuf, String)> = chunk
            .par_iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let dest = tmp.join(format!("{}_{i}.xml", n));
                crate::editor::convert_to_xml(&serz, p, &dest).ok()?;
                let b = std::fs::read(&dest).ok()?;
                let _ = std::fs::remove_file(&dest);
                Some((p.clone(), String::from_utf8_lossy(&b).into_owned()))
            })
            .collect();
        n += 1;
        for (p, x) in found {
            s.offer(x, Some(&p));
        }
        if s.complete() {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    s
}
