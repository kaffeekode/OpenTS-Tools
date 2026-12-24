//! Search and replace across many loose files of a folder: text files directly, `.bin`/`.proxybin` through serz64
//! (bin -> XML in a temp folder, replace in the values, XML -> bin checked by [`crate::editor::compile_checked`]).
//!
//! Always two steps: [`scan`] counts the hits per file (nothing is written), [`apply`] writes only the files of a scan
//! and only when the hit count is still the same. Per file: numbered `.bak` (`.bak`, else `.bak1` .. `.bak50`), write
//! through a temporary file and a rename, read back (a `.bin` is also parsed again), original bytes back on a mismatch.
//! `.ap` archives are never opened. Plain text replacement: an asset reference in a `.bin` is stored as separate
//! Provider / Product / BlueprintID fields, nothing joins them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::editor::{element_count, write_atomic};

/// At most this many files are scanned in one run.
pub const MAX_FILES: usize = 5000;
/// Larger files are skipped.
pub const MAX_BYTES: u64 = 256 << 20;
/// Example lines kept per file.
const EXAMPLES: usize = 3;
/// Characters that would change the XML structure of a converted `.bin`.
const MARKUP: [char; 5] = ['<', '>', '&', '"', '\''];

/// What to search for and what to put in its place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub find: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

/// How a file is read and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Bin,
}

/// Why a file was not scanned or not written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    /// Contains NUL bytes (binary or UTF-16).
    Binary,
    /// Not valid UTF-8.
    NotUtf8,
    /// Larger than [`MAX_BYTES`].
    TooLarge,
    /// A `.bin` without the `SERZ` header.
    NotSerz,
    /// Search or replacement holds `< > & " '`, which a `.bin` cannot take as plain text.
    Markup,
    /// No serz64 available for `.bin` files.
    NoSerz,
    /// serz64 could not convert the file.
    Convert(String),
    /// The file could not be read.
    Unreadable(String),
    /// The file or its hit count changed since the preview.
    Changed,
    /// The run was cancelled before this file.
    Cancelled,
}

/// Why writing a file failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The new `.bin` could not be compiled or did not survive the check; the file was not touched.
    Compile(String),
    /// The backup could not be made; the file was not touched.
    Backup(String),
    /// Writing or the read-back check failed. `restored`: the original bytes are back.
    Write { why: String, restored: bool },
}

/// Result of [`apply`] for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done { hits: usize, backup: PathBuf },
    Skipped(Skip),
    Failed(Fail),
}

/// Size and modification time, to notice a file that changed after the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some(Stamp { len: m.len(), modified: m.modified().ok() })
}

/// A file with hits.
#[derive(Debug, Clone)]
pub struct FileHits {
    pub path: PathBuf,
    pub kind: Kind,
    pub hits: usize,
    /// Line number (from 1) and shortened text of the first hits.
    pub examples: Vec<(usize, String)>,
    stamp: Stamp,
}

/// Result of [`scan`].
#[derive(Debug, Default)]
pub struct Scan {
    /// Files with at least one hit, sorted by path.
    pub files: Vec<FileHits>,
    pub skipped: Vec<(PathBuf, Skip)>,
    /// Files that matched the pattern (at most [`MAX_FILES`]).
    pub scanned: usize,
    /// More files matched than were scanned.
    pub capped: bool,
    pub cancelled: bool,
}

impl Scan {
    pub fn total_hits(&self) -> usize {
        self.files.iter().map(|f| f.hits).sum()
    }
}

/// Shared with a background thread: cancel flag and progress.
#[derive(Debug, Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

impl Progress {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Converts `.bin` files; [`Serz`] in the program, a stand-in in the tests.
pub trait BinConverter: Sync {
    /// The XML of the `.bin` at `bin`; `work` is an empty folder for this file.
    fn to_xml(&self, bin: &Path, work: &Path) -> Result<String, String>;
    /// The compiled bytes of `xml` (already checked by a round trip) and their XML read back.
    fn compile(&self, xml: &str, work: &Path) -> Result<(Vec<u8>, String), String>;
    /// The XML of compiled bytes (to check a written file).
    fn reparse(&self, bytes: &[u8], work: &Path) -> Result<String, String>;
}

/// The serz64 wrappers of [`crate::editor`].
pub struct Serz {
    pub exe: PathBuf,
}

impl BinConverter for Serz {
    fn to_xml(&self, bin: &Path, work: &Path) -> Result<String, String> {
        fs::create_dir_all(work).map_err(|e| e.to_string())?;
        let dest = crate::editor::convert_to_xml(&self.exe, bin, &work.join("in.xml")).map_err(|e| e.to_string())?;
        let bytes = fs::read(dest).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|_| "XML is not UTF-8".to_string())
    }
    fn compile(&self, xml: &str, work: &Path) -> Result<(Vec<u8>, String), String> {
        crate::editor::compile_checked(xml, &self.exe, work).map_err(|e| e.to_string())
    }
    fn reparse(&self, bytes: &[u8], work: &Path) -> Result<String, String> {
        if let Ok(x) = crate::serz_read::to_xml(bytes) {
            return Ok(x);
        }
        fs::create_dir_all(work).map_err(|e| e.to_string())?;
        let bin = work.join("check.bin");
        fs::write(&bin, bytes).map_err(|e| e.to_string())?;
        self.to_xml(&bin, work)
    }
}

/// Whether `name` matches one of the `;`-separated patterns (`*` any run, `?` one character, case ignored).
/// An empty pattern matches everything.
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let mut any = false;
    for p in pattern.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        any = true;
        let p: Vec<char> = p.to_lowercase().chars().collect();
        if glob(&p, &name) {
            return true;
        }
    }
    !any
}

fn glob(p: &[char], s: &[char]) -> bool {
    let (mut pi, mut si) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, si));
            pi += 1;
        } else if let Some((sp, ss)) = star {
            pi = sp + 1;
            si = ss + 1;
            star = Some((sp, ss + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Backups, temporary files, archives and checksums are never touched, whatever the pattern.
fn excluded(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "ap" | "zip" | "md5") || ext.starts_with("bak") || ext.starts_with("tstmp")
}

fn is_bin(path: &Path) -> bool {
    path.extension().map(|e| e.eq_ignore_ascii_case("bin") || e.eq_ignore_ascii_case("proxybin")).unwrap_or(false)
}

/// Loose files below `root` matching `pattern` (sorted; at most `cap`). Returns the files and whether more matched.
pub fn list_files(root: &Path, pattern: &str, recursive: bool, cap: usize, progress: &Progress) -> (Vec<PathBuf>, bool) {
    let mut walk = WalkDir::new(root).follow_links(false);
    if !recursive {
        walk = walk.max_depth(1);
    }
    let mut files: Vec<PathBuf> = walk
        .into_iter()
        .take_while(|_| !progress.cancelled())
        .flatten()
        .filter(|e| e.file_type().is_file() && !excluded(e.path()) && pattern_matches(pattern, &e.file_name().to_string_lossy()))
        .map(|e| e.into_path())
        .take(cap.saturating_add(1))
        .collect();
    files.sort();
    let capped = files.len() > cap;
    files.truncate(cap);
    (files, capped)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn folded(s: &str, case_sensitive: bool) -> Vec<char> {
    if case_sensitive {
        s.chars().collect()
    } else {
        s.chars().flat_map(char::to_lowercase).collect()
    }
}

/// End of a match of `needle` (already folded) starting at byte `i` of `hay`.
fn match_at(hay: &str, i: usize, needle: &[char], case_sensitive: bool) -> Option<usize> {
    let mut k = 0;
    for (off, c) in hay[i..].char_indices() {
        if case_sensitive {
            if needle[k] != c {
                return None;
            }
            k += 1;
        } else {
            for l in c.to_lowercase() {
                if k >= needle.len() || needle[k] != l {
                    return None;
                }
                k += 1;
            }
        }
        if k == needle.len() {
            return Some(i + off + c.len_utf8());
        }
    }
    None
}

/// Byte ranges of the hits of `q.find` in `hay`: left to right, not overlapping. Whole word: no letter, digit or `_`
/// directly before (when the search text starts with one) and after (when it ends with one).
pub fn find_matches(hay: &str, q: &Query) -> Vec<(usize, usize)> {
    let needle = folded(&q.find, q.case_sensitive);
    if needle.is_empty() {
        return Vec::new();
    }
    let word_start = q.find.chars().next().is_some_and(is_word);
    let word_end = q.find.chars().next_back().is_some_and(is_word);
    let mut out = Vec::new();
    let mut i = 0;
    while i < hay.len() {
        if let Some(e) = match_at(hay, i, &needle, q.case_sensitive) {
            let ok = !q.whole_word
                || ((!word_start || !hay[..i].chars().next_back().is_some_and(is_word)) && (!word_end || !hay[e..].chars().next().is_some_and(is_word)));
            if ok {
                out.push((i, e));
                i = e;
                continue;
            }
        }
        i += hay[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// Byte ranges of the text values of `xml`: the content right after a start tag with `d:type="cDeltaString"`.
/// Numbers are left out: serz compiles them from `d:alt_encoding`, not from the text.
fn content_ranges(xml: &str) -> Vec<(usize, usize)> {
    const STRING: &str = "d:type=\"cDeltaString\"";
    let mut out = Vec::new();
    let (mut tag_start, mut value_start) = (None, None);
    for (i, b) in xml.bytes().enumerate() {
        if tag_start.is_none() && b == b'<' {
            if let Some(v) = value_start.take() {
                if i > v {
                    out.push((v, i));
                }
            }
            tag_start = Some(i);
        } else if b == b'>' {
            if let Some(t) = tag_start.take() {
                let tag = &xml[t..i];
                if !tag.starts_with("</") && !tag.ends_with('/') && tag.contains(STRING) {
                    value_start = Some(i + 1);
                }
            }
        }
    }
    out
}

/// Hits of `q` in `text`; with `values_only` only in text values (for converted `.bin` files, see [`content_ranges`]).
pub fn hits(text: &str, q: &Query, values_only: bool) -> Vec<(usize, usize)> {
    if !values_only {
        return find_matches(text, q);
    }
    content_ranges(text).into_iter().flat_map(|(a, b)| find_matches(&text[a..b], q).into_iter().map(move |(s, e)| (a + s, a + e))).collect()
}

/// `text` with every hit replaced, and the number of hits (the same hits as [`hits`]).
pub fn replace_text(text: &str, q: &Query, values_only: bool) -> (String, usize) {
    let found = hits(text, q, values_only);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for &(s, e) in &found {
        out.push_str(&text[last..s]);
        out.push_str(&q.replace);
        last = e;
    }
    out.push_str(&text[last..]);
    (out, found.len())
}

fn examples(text: &str, found: &[(usize, usize)]) -> Vec<(usize, String)> {
    found
        .iter()
        .take(EXAMPLES)
        .map(|&(s, _)| {
            let line_no = text[..s].bytes().filter(|&b| b == b'\n').count() + 1;
            let a = text[..s].rfind('\n').map_or(0, |p| p + 1);
            let b = text[s..].find('\n').map_or(text.len(), |p| s + p);
            let line = text[a..b].trim();
            let short: String = if line.chars().count() > 160 { line.chars().take(157).chain("...".chars()).collect() } else { line.to_string() };
            (line_no, short)
        })
        .collect()
}

fn as_text(bytes: &[u8]) -> Result<&str, Skip> {
    if bytes.contains(&0) {
        return Err(Skip::Binary);
    }
    std::str::from_utf8(bytes).map_err(|_| Skip::NotUtf8)
}

fn has_markup(q: &Query) -> bool {
    q.find.contains(MARKUP) || q.replace.contains(MARKUP)
}

/// Whether the raw `.bin` bytes may hold the search text (strings are stored as UTF-8 there). Only a filter: `true`
/// when unsure.
fn may_contain(bytes: &[u8], q: &Query) -> bool {
    let n = q.find.as_bytes();
    if q.case_sensitive {
        return bytes.windows(n.len()).any(|w| w == n);
    }
    if !q.find.is_ascii() {
        return true;
    }
    bytes.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// The text of a file and whether it is a converted `.bin`. `None` (no error) when a `.bin` cannot hold a hit.
fn read_text(path: &Path, bytes: &[u8], q: &Query, conv: Option<&dyn BinConverter>, work: &Path, prefilter: bool) -> Result<Option<String>, Skip> {
    if !is_bin(path) {
        return as_text(bytes).map(|t| Some(t.to_string()));
    }
    if !bytes.starts_with(b"SERZ") {
        return Err(Skip::NotSerz);
    }
    if has_markup(q) {
        return Err(Skip::Markup);
    }
    let conv = conv.ok_or(Skip::NoSerz)?;
    if prefilter && !may_contain(bytes, q) {
        return Ok(None);
    }
    conv.to_xml(path, work).map(Some).map_err(Skip::Convert)
}

fn scan_file(path: &Path, q: &Query, conv: Option<&dyn BinConverter>, work: &Path) -> Result<Option<FileHits>, Skip> {
    let st = stamp(path).ok_or_else(|| Skip::Unreadable("no metadata".into()))?;
    if st.len > MAX_BYTES {
        return Err(Skip::TooLarge);
    }
    let bytes = fs::read(path).map_err(|e| Skip::Unreadable(e.to_string()))?;
    let kind = if is_bin(path) { Kind::Bin } else { Kind::Text };
    let text = read_text(path, &bytes, q, conv, work, true);
    let _ = fs::remove_dir_all(work);
    let Some(text) = text? else { return Ok(None) };
    let found = hits(&text, q, kind == Kind::Bin);
    if found.is_empty() {
        return Ok(None);
    }
    Ok(Some(FileHits { path: path.to_path_buf(), kind, hits: found.len(), examples: examples(&text, &found), stamp: st }))
}

/// Counts the hits of `q` in the files below `root` matching `pattern` (at most `cap`). Writes nothing outside `work`
/// (temporary XML of `.bin` files, removed again). `.bin` files are skipped when `conv` is `None`.
#[allow(clippy::too_many_arguments)]
pub fn scan(root: &Path, pattern: &str, recursive: bool, q: &Query, conv: Option<&dyn BinConverter>, work: &Path, progress: &Progress, cap: usize) -> Scan {
    let mut out = Scan::default();
    if q.find.is_empty() {
        return out;
    }
    let (files, capped) = list_files(root, pattern, recursive, cap, progress);
    out.capped = capped;
    out.cancelled = progress.cancelled();
    out.scanned = files.len();
    progress.total.store(files.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let results: Vec<Option<Result<Option<FileHits>, Skip>>> = files
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            if progress.cancelled() {
                return None;
            }
            let r = scan_file(p, q, conv, &work.join(format!("s{i}")));
            progress.done.fetch_add(1, Ordering::Relaxed);
            Some(r)
        })
        .collect();
    let _ = fs::remove_dir_all(work);
    for (p, r) in files.into_iter().zip(results) {
        match r {
            None => out.cancelled = true,
            Some(Ok(Some(f))) => out.files.push(f),
            Some(Ok(None)) => {}
            Some(Err(s)) => out.skipped.push((p, s)),
        }
    }
    out
}

/// Copies `path` to `<path>.bak`, or to the first free `<path>.bak1` .. `.bak50` (same names as
/// [`crate::editor::backup_numbered`]). Returns the backup.
fn backup_numbered(path: &Path) -> Result<PathBuf, String> {
    for n in 0..=50 {
        let mut s = path.as_os_str().to_owned();
        s.push(if n == 0 { ".bak".to_string() } else { format!(".bak{n}") });
        let target = PathBuf::from(s);
        if !target.exists() {
            fs::copy(path, &target).map_err(|e| e.to_string())?;
            return Ok(target);
        }
    }
    Err("all backups .bak .. .bak50 are taken".into())
}

/// Test hooks of [`apply`]; `Default` in the program.
#[derive(Default, Clone, Copy)]
pub struct Hooks {
    /// Called right after a file was written, before the read-back check (fault injection).
    pub after_write: Option<fn(&Path)>,
}

/// Puts `orig` back into `path` and checks it; falls back to the backup file.
fn restore(path: &Path, orig: &[u8], backup: &Path) -> bool {
    if write_atomic(path, orig).is_ok() && fs::read(path).ok().as_deref() == Some(orig) {
        return true;
    }
    fs::copy(backup, path).is_ok() && fs::read(path).ok().as_deref() == Some(orig)
}

fn apply_file(f: &FileHits, q: &Query, conv: Option<&dyn BinConverter>, work: &Path, hooks: Hooks) -> Outcome {
    if stamp(&f.path) != Some(f.stamp) {
        return Outcome::Skipped(Skip::Changed);
    }
    let orig = match fs::read(&f.path) {
        Ok(b) => b,
        Err(e) => return Outcome::Skipped(Skip::Unreadable(e.to_string())),
    };
    let text = match read_text(&f.path, &orig, q, conv, work, false) {
        Ok(Some(t)) => t,
        Ok(None) => return Outcome::Skipped(Skip::Changed),
        Err(s) => return Outcome::Skipped(s),
    };
    let bin = f.kind == Kind::Bin;
    let (new_text, n) = replace_text(&text, q, bin);
    if n != f.hits {
        return Outcome::Skipped(Skip::Changed);
    }
    let new_bytes = if bin {
        // conv is Some: read_text needed it
        match conv.map(|c| c.compile(&new_text, &work.join("compile"))) {
            Some(Ok((b, back))) => {
                // the compiled file must hold the change (whole-text counts: both XML forms have the same tags)
                let count = |t: &str, f: &str| hits(t, &Query { find: f.to_string(), ..q.clone() }, false).len();
                let same = count(&back, &q.find) == count(&new_text, &q.find) && (q.replace.is_empty() || count(&back, &q.replace) == count(&new_text, &q.replace));
                if !same {
                    return Outcome::Failed(Fail::Compile("the compiled file does not hold the replacement".into()));
                }
                b
            }
            Some(Err(e)) => return Outcome::Failed(Fail::Compile(e)),
            None => return Outcome::Skipped(Skip::NoSerz),
        }
    } else {
        new_text.clone().into_bytes()
    };
    let backup = match backup_numbered(&f.path) {
        Ok(b) => b,
        Err(e) => return Outcome::Failed(Fail::Backup(e)),
    };
    let check = || -> Result<(), String> {
        write_atomic(&f.path, &new_bytes).map_err(|e| e.to_string())?;
        if let Some(h) = hooks.after_write {
            h(&f.path);
        }
        let back = fs::read(&f.path).map_err(|e| e.to_string())?;
        if back != new_bytes {
            return Err("reads back differently".into());
        }
        if bin {
            let xml = conv.ok_or("no serz")?.reparse(&back, &work.join("check"))?;
            if element_count(&xml) != element_count(&new_text) {
                return Err("parsed file does not match".into());
            }
        } else if std::str::from_utf8(&back).is_err() {
            return Err("not UTF-8 after writing".into());
        }
        Ok(())
    };
    match check() {
        Ok(()) => {
            let mut md5 = f.path.as_os_str().to_owned();
            md5.push(".MD5");
            let _ = fs::remove_file(PathBuf::from(md5));
            Outcome::Done { hits: n, backup }
        }
        Err(why) => {
            let unchanged = fs::read(&f.path).ok().as_deref() == Some(orig.as_slice());
            let restored = unchanged || restore(&f.path, &orig, &backup);
            Outcome::Failed(Fail::Write { why, restored })
        }
    }
}

/// Writes the replacements of `q` into `files` (from a [`scan`] with the same `q`), one file after the other. A file
/// whose size, time or hit count differs from the scan is skipped. Cancelling stops before the next file.
pub fn apply(files: &[FileHits], q: &Query, conv: Option<&dyn BinConverter>, work: &Path, progress: &Progress, hooks: Hooks) -> Vec<(PathBuf, Outcome)> {
    progress.total.store(files.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let mut out = Vec::with_capacity(files.len());
    for (i, f) in files.iter().enumerate() {
        let r = if progress.cancelled() {
            Outcome::Skipped(Skip::Cancelled)
        } else {
            let w = work.join(format!("a{i}"));
            let r = apply_file(f, q, conv, &w, hooks);
            let _ = fs::remove_dir_all(&w);
            r
        };
        out.push((f.path.clone(), r));
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    let _ = fs::remove_dir_all(work);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(find: &str, replace: &str, case_sensitive: bool, whole_word: bool) -> Query {
        Query { find: find.into(), replace: replace.into(), case_sensitive, whole_word }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts-mr-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// `.bin` stand-in: `SERZ` + the XML bytes.
    struct Fake;
    impl BinConverter for Fake {
        fn to_xml(&self, bin: &Path, _: &Path) -> Result<String, String> {
            let b = fs::read(bin).map_err(|e| e.to_string())?;
            String::from_utf8(b[4..].to_vec()).map_err(|e| e.to_string())
        }
        fn compile(&self, xml: &str, _: &Path) -> Result<(Vec<u8>, String), String> {
            Ok(([b"SERZ".as_slice(), xml.as_bytes()].concat(), xml.to_string()))
        }
        fn reparse(&self, bytes: &[u8], _: &Path) -> Result<String, String> {
            Ok(String::from_utf8_lossy(&bytes[4..]).into_owned())
        }
    }

    #[test]
    fn patterns() {
        assert!(pattern_matches("*.xml;*.bin", "a.BIN"));
        assert!(pattern_matches("tile_??.bin", "tile_01.bin"));
        assert!(!pattern_matches("tile_??.bin", "tile_1.bin"));
        assert!(!pattern_matches("*.xml", "a.xml.bak"));
        assert!(pattern_matches("", "anything"));
        assert!(pattern_matches("a*b*c", "aXbYbZc"));
        assert!(excluded(Path::new("x.bin.bak3")) && excluded(Path::new("x.ap")) && excluded(Path::new("x.bin.tstmp12")));
    }

    #[test]
    fn matching_case_and_whole_word() {
        let t = "House1 house1 House10 my_House1 House1.xml";
        assert_eq!(find_matches(t, &q("House1", "", true, false)).len(), 4);
        assert_eq!(find_matches(t, &q("House1", "", false, false)).len(), 5);
        assert_eq!(find_matches(t, &q("house1", "", false, true)).len(), 3);
        assert_eq!(find_matches(t, &q("House1", "", true, true)).len(), 2);
        // non-overlapping, left to right
        assert_eq!(find_matches("aaaa", &q("aa", "", true, false)), vec![(0, 2), (2, 4)]);
        // case folding that changes byte lengths
        assert_eq!(find_matches("STRASSE İx straße", &q("straße", "", false, false)).len(), 1);
        assert_eq!(find_matches("ÄPFEL äpfel", &q("äpfel", "", false, false)).len(), 2);
        // a search text starting with a non-word char needs no boundary in front
        assert_eq!(find_matches(r"Kuju\Scenery\House1.xml", &q(r"\Scenery", "", true, true)).len(), 1);
        assert!(find_matches("abc", &q("", "", true, false)).is_empty());
    }

    #[test]
    fn replace_counts_and_dollar_is_literal() {
        let (t, n) = replace_text("a.b a.b", &q("a.b", "$1", true, false), false);
        assert_eq!((t.as_str(), n), ("$1 $1", 2));
        let x = r#"<Name d:type="cDeltaString">Name</Name><Name d:type="sFloat32" d:alt_encoding="0">Name</Name><e/>Name"#;
        let (t, n) = replace_text(x, &q("Name", "X", true, false), true);
        assert_eq!(n, 1);
        assert!(t.starts_with(r#"<Name d:type="cDeltaString">X</Name><Name d:type="sFloat32""#) && t.ends_with("<e/>Name"));
        let (t, n) = replace_text("<a>x</a>", &q("x", "xx", true, false), false);
        assert_eq!((t.as_str(), n), ("<a>xx</a>", 1));
    }

    #[test]
    fn preview_and_apply_counts_match_and_backups_are_made() {
        let d = tmp("apply");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("a.xml"), "\u{feff}<r>Kuju\\House1.xml house1.xml</r>\r\n<r>House1.xml</r>").unwrap();
        fs::write(d.join("sub").join("t.bin"), [b"SERZ".as_slice(), b"<BlueprintID d:type=\"cDeltaString\">House1.xml</BlueprintID><House1.xml/><N d:type=\"sFloat32\">House1.xml</N>"].concat()).unwrap();
        fs::write(d.join("no.xml"), "nothing here").unwrap();
        fs::write(d.join("bin.xml"), b"House1.xml\0\x01").unwrap();
        fs::write(d.join("a.xml.bak"), "old backup with House1.xml").unwrap();
        fs::write(d.join("x.ap"), "House1.xml").unwrap();
        let query = q("House1.xml", "House2.xml", true, false);
        let p = Progress::default();
        let s = scan(&d, "*.xml;*.bin;*.ap", true, &query, Some(&Fake), &d.join("work"), &p, MAX_FILES);
        assert_eq!(s.scanned, 4, "backups and .ap are not listed");
        assert_eq!(s.files.len(), 2);
        assert_eq!(s.total_hits(), 3, "the tag name in the .bin is not a hit");
        assert_eq!(s.skipped, vec![(d.join("bin.xml"), Skip::Binary)]);
        assert_eq!(s.files[0].examples[0].0, 1);
        let r = apply(&s.files, &query, Some(&Fake), &d.join("work"), &p, Hooks::default());
        let done: usize = r.iter().map(|(_, o)| if let Outcome::Done { hits, .. } = o { *hits } else { 0 }).sum();
        assert_eq!(done, s.total_hits());
        assert_eq!(fs::read_to_string(d.join("a.xml")).unwrap(), "\u{feff}<r>Kuju\\House2.xml house1.xml</r>\r\n<r>House2.xml</r>");
        // the old .bak is kept, the new backup is .bak1 with the state before this run
        assert_eq!(fs::read_to_string(d.join("a.xml.bak")).unwrap(), "old backup with House1.xml");
        assert!(fs::read_to_string(d.join("a.xml.bak1")).unwrap().contains("Kuju\\House1.xml"));
        assert!(d.join("sub").join("t.bin.bak").is_file());
        assert_eq!(fs::read(d.join("sub").join("t.bin")).unwrap(), [b"SERZ".as_slice(), b"<BlueprintID d:type=\"cDeltaString\">House2.xml</BlueprintID><House1.xml/><N d:type=\"sFloat32\">House1.xml</N>"].concat());
        assert_eq!(fs::read_to_string(d.join("x.ap")).unwrap(), "House1.xml");
        assert!(!d.join("work").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn changed_file_is_skipped_and_markup_blocks_bin() {
        let d = tmp("changed");
        fs::write(d.join("a.txt"), "foo foo").unwrap();
        fs::write(d.join("b.bin"), [b"SERZ".as_slice(), br#"<a d:type="cDeltaString">foo</a>"#].concat()).unwrap();
        let query = q("foo", "bar", true, false);
        let p = Progress::default();
        let s = scan(&d, "*", false, &query, Some(&Fake), &d.join("w"), &p, MAX_FILES);
        assert_eq!(s.total_hits(), 3);
        fs::write(d.join("a.txt"), "foo foo foo").unwrap();
        let r = apply(&s.files, &query, Some(&Fake), &d.join("w"), &p, Hooks::default());
        assert_eq!(r[0].1, Outcome::Skipped(Skip::Changed));
        assert!(matches!(r[1].1, Outcome::Done { hits: 1, .. }));
        assert!(!d.join("a.txt.bak").exists());
        let s = scan(&d, "*", false, &q("bar", "<x>", true, false), Some(&Fake), &d.join("w"), &p, MAX_FILES);
        assert_eq!(s.skipped, vec![(d.join("b.bin"), Skip::Markup)]);
        let s = scan(&d, "*.bin", false, &query, None, &d.join("w"), &p, MAX_FILES);
        assert_eq!(s.skipped, vec![(d.join("b.bin"), Skip::NoSerz)]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn mismatch_after_write_restores_the_original() {
        let d = tmp("rollback");
        let orig = "keep House1 safe";
        fs::write(d.join("a.xml"), orig).unwrap();
        fs::write(d.join("b.bin"), [b"SERZ".as_slice(), br#"<a d:type="cDeltaString">House1</a>"#].concat()).unwrap();
        let query = q("House1", "House2", true, true);
        let p = Progress::default();
        let s = scan(&d, "*", false, &query, Some(&Fake), &d.join("w"), &p, MAX_FILES);
        assert_eq!(s.files.len(), 2);
        let hooks = Hooks { after_write: Some(|p: &Path| fs::write(p, b"broken").unwrap()) };
        let r = apply(&s.files, &query, Some(&Fake), &d.join("w"), &p, hooks);
        for (_, o) in &r {
            assert!(matches!(o, Outcome::Failed(Fail::Write { restored: true, .. })), "{o:?}");
        }
        assert_eq!(fs::read_to_string(d.join("a.xml")).unwrap(), orig);
        assert_eq!(fs::read(d.join("b.bin")).unwrap(), [b"SERZ".as_slice(), br#"<a d:type="cDeltaString">House1</a>"#].concat());
        assert_eq!(fs::read_to_string(d.join("a.xml.bak")).unwrap(), orig);
        let _ = fs::remove_dir_all(&d);
    }

    /// Compiles the text without the change, as serz does for a value it ignores.
    struct Ignoring;
    impl BinConverter for Ignoring {
        fn to_xml(&self, bin: &Path, w: &Path) -> Result<String, String> {
            Fake.to_xml(bin, w)
        }
        fn compile(&self, xml: &str, _: &Path) -> Result<(Vec<u8>, String), String> {
            let old = xml.replace("House2", "House1");
            Ok(([b"SERZ".as_slice(), old.as_bytes()].concat(), old))
        }
        fn reparse(&self, bytes: &[u8], w: &Path) -> Result<String, String> {
            Fake.reparse(bytes, w)
        }
    }

    #[test]
    fn compiled_file_without_the_change_is_not_written() {
        let d = tmp("ignored");
        let orig = [b"SERZ".as_slice(), br#"<a d:type="cDeltaString">House1</a>"#].concat();
        fs::write(d.join("b.bin"), &orig).unwrap();
        let query = q("House1", "House2", true, false);
        let p = Progress::default();
        let s = scan(&d, "*.bin", false, &query, Some(&Ignoring), &d.join("w"), &p, MAX_FILES);
        assert_eq!(s.total_hits(), 1);
        let r = apply(&s.files, &query, Some(&Ignoring), &d.join("w"), &p, Hooks::default());
        assert!(matches!(r[0].1, Outcome::Failed(Fail::Compile(_))), "{:?}", r[0].1);
        assert_eq!(fs::read(d.join("b.bin")).unwrap(), orig);
        assert!(!d.join("b.bin.bak").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_and_cap() {
        let d = tmp("cancel");
        for i in 0..5 {
            fs::write(d.join(format!("{i}.txt")), "x").unwrap();
        }
        let query = q("x", "y", true, false);
        let p = Progress::default();
        let s = scan(&d, "*.txt", false, &query, None, &d.join("w"), &p, 3);
        assert!(s.capped && s.scanned == 3 && s.files.len() == 3);
        p.cancel.store(true, Ordering::Relaxed);
        let r = apply(&s.files, &query, None, &d.join("w"), &p, Hooks::default());
        assert!(r.iter().all(|(_, o)| *o == Outcome::Skipped(Skip::Cancelled)));
        assert_eq!(fs::read_to_string(d.join("0.txt")).unwrap(), "x");
        let s = scan(&d, "*.txt", false, &query, None, &d.join("w"), &p, 10);
        assert!(s.cancelled && s.files.is_empty());
        let _ = fs::remove_dir_all(&d);
    }
}
