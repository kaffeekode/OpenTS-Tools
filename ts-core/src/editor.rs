//! Text editing of RailWorks data files: `.xml`, `.proxyxml` as they are, `.bin`
//! through `serz64` (bin -> xml to open, xml -> bin to save).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::error::{Error, Result};

fn is_bin(path: &Path) -> bool {
    path.extension()
        .map(|e| {
            let e = e.to_ascii_lowercase();
            // .GeoPcDx (models) and .XSec (cross sections) are serz containers like .bin
            e == "bin" || e == "proxybin" || e == "geopcdx" || e == "xsec"
        })
        .unwrap_or(false)
}

/// Runs `serz64 <src> /<kind>:<dest>` (`kind` is `xml` or `bin`).
fn run_serz(serz: &Path, src: &Path, dest: &Path, kind: &str) -> Result<()> {
    let back = |p: &Path| PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    let (serz, src, dest) = (back(serz), back(src), back(dest));
    let _ = fs::remove_file(&dest);
    let mut cmd = Command::new(&serz);
    cmd.arg(&src).arg(format!("/{kind}:{}", dest.display()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output()?;
    if !out.status.success() || fs::metadata(&dest).map(|m| m.len() == 0).unwrap_or(true) {
        return Err(Error::Io(io::Error::other(format!(
            "serz failed for {}: {}{}",
            src.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))));
    }
    let input_len = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    let produced = fs::read(&dest)?;
    if let Err(why) = plausible_output(kind, input_len, &produced) {
        let _ = fs::remove_file(&dest);
        return Err(Error::Io(io::Error::other(format!("serz output for {} unusable: {why}", src.display()))));
    }
    Ok(())
}

/// Whether a serz output looks like a real conversion. serz64 reports success for an XML it cannot parse (a bare `&`,
/// for example) and writes an 8-byte stub that only holds the `SERZ` magic; such a file must never replace a real one.
/// `input_len` is the size of the converted file.
pub(crate) fn plausible_output(kind: &str, input_len: u64, out: &[u8]) -> std::result::Result<(), String> {
    const MIN: usize = 32;
    if out.len() < MIN {
        return Err(format!("only {} bytes", out.len()));
    }
    if kind == "bin" {
        if !out.starts_with(b"SERZ") {
            return Err("no SERZ header".into());
        }
        // a compiled file is a fraction of its XML, but never a tiny one
        if input_len > 4096 && (out.len() as u64) < input_len / 64 {
            return Err(format!("{} bytes from {input_len} bytes of XML", out.len()));
        }
    } else if !out.contains(&b'<') {
        return Err("no XML".into());
    }
    Ok(())
}

/// Number of start tags (`<name`, not `</`, `<?`, `<!`, nor the `<d:…>` markers such as `<d:nil/>`, which the
/// readers spell differently) of an XML text: the same document has the same count before and after a round trip
/// through the compiled form.
pub(crate) fn element_count(xml: &str) -> usize {
    let b = xml.as_bytes();
    (0..b.len().saturating_sub(1)).filter(|&i| b[i] == b'<' && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_') && !b[i + 1..].starts_with(b"d:")).count()
}

/// Compiles `text` to the bytes of a `.bin` in `work` (nothing outside `work` is touched) and converts the result
/// back to check it: the output must be plausible (see [`plausible_output`]) and the text read back must have as
/// many elements as `text`. Returns the compiled bytes and the text read back.
pub fn compile_checked(text: &str, serz: &Path, work: &Path) -> Result<(Vec<u8>, String)> {
    fs::create_dir_all(work)?;
    let xml = work.join("save.xml");
    fs::write(&xml, text)?;
    let out = work.join("save.bin");
    run_serz(serz, &xml, &out, "bin")?;
    let bytes = fs::read(&out)?;
    let back = match crate::serz_read::to_xml(&bytes) {
        Ok(x) => x,
        Err(_) => {
            let check = work.join("save_check.xml");
            run_serz(serz, &out, &check, "xml")?;
            String::from_utf8_lossy(&fs::read(&check)?).into_owned()
        }
    };
    let (want, got) = (element_count(text), element_count(&back));
    if want != got {
        // kept for a look at the difference
        let _ = fs::write(work.join("save_back.xml"), &back);
        return Err(Error::Io(io::Error::other(format!("compiled file does not match the text: {want} elements written, {got} read back – nothing saved"))));
    }
    Ok((bytes, back))
}

/// The sibling temporary name used by [`write_atomic`].
fn temp_sibling(path: &Path) -> PathBuf {
    let mut t = path.as_os_str().to_owned();
    t.push(format!(".tstmp{}", std::process::id()));
    PathBuf::from(t)
}

/// Clears the read-only flag of `path` and of its `.MD5`. Many installed scenarios ship read-only, and Windows then
/// refuses to replace or delete the file.
pub fn unlock(path: &Path) {
    let mut md5 = path.as_os_str().to_owned();
    md5.push(".MD5");
    for p in [path.to_path_buf(), PathBuf::from(md5)] {
        if let Ok(meta) = fs::metadata(&p) {
            let mut perm = meta.permissions();
            if meta.is_file() && perm.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = fs::set_permissions(&p, perm);
            }
        }
    }
}

/// Writes `bytes` to `path` through a temporary file next to it and a rename, so the file is never half written.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    unlock(path);
    let tmp = temp_sibling(path);
    if let Err(e) = fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Puts `orig` back into `path` after a failed write. A file that still holds these bytes is left alone: rewriting it
/// would fail for the same reason as the write did (no right, open elsewhere) and look like a damaged file.
pub(crate) fn restore_bytes(path: &Path, orig: &[u8]) -> bool {
    let same = || fs::read(path).ok().as_deref() == Some(orig);
    same() || (write_atomic(path, orig).is_ok() && same())
}

/// Copies `path` to `<path>.bak` unless that exists (a missing `path` is fine: nothing to keep).
pub fn backup_once(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    let bak = PathBuf::from(bak);
    if !bak.exists() {
        fs::copy(path, bak)?;
    }
    Ok(())
}

/// Why [`commit_files`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitError {
    /// Every file has its original bytes again (or never changed).
    NothingWritten(String),
    /// Restoring failed for some files: they may hold the new or a broken state (restore from `.bak`).
    RestoreFailed(String),
}

impl std::fmt::Display for CommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommitError::NothingWritten(e) => write!(f, "{e} – nothing changed"),
            CommitError::RestoreFailed(e) => write!(f, "{e}"),
        }
    }
}

/// Writes several files as one change: the current bytes of every file are kept, each existing file gets a one-time
/// `.bak`, each file is written through a temporary file and read back. When any step fails, every file gets its
/// original bytes back (a file that did not exist is removed again). `.MD5` files are deleted only after all writes
/// succeeded.
pub fn commit_files(writes: &[(PathBuf, Vec<u8>)]) -> std::result::Result<(), CommitError> {
    commit(writes, true)
}

fn commit(writes: &[(PathBuf, Vec<u8>)], remove_md5: bool) -> std::result::Result<(), CommitError> {
    let mut originals: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    for (p, _) in writes {
        match fs::read(p) {
            Ok(b) => originals.push((p.clone(), Some(b))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => originals.push((p.clone(), None)),
            Err(e) => return Err(CommitError::NothingWritten(format!("{} not readable: {e}", p.display()))),
        }
    }
    let mut touched = 0;
    let mut failure = None;
    for (p, bytes) in writes {
        if let Err(e) = backup_once(p) {
            failure = Some(format!("backup of {} failed: {e}", p.display()));
            break;
        }
        touched += 1;
        if let Err(e) = write_atomic(p, bytes) {
            failure = Some(format!("writing {} failed: {e}", p.display()));
            break;
        }
        if fs::read(p).ok().as_deref() != Some(bytes.as_slice()) {
            failure = Some(format!("{} reads back differently", p.display()));
            break;
        }
    }
    if let Some(why) = failure {
        let mut failed = Vec::new();
        for (p, orig) in originals.iter().take(touched).rev() {
            // a file whose write never happened needs nothing
            if fs::read(p).ok() == *orig {
                continue;
            }
            let ok = match orig {
                Some(b) => write_atomic(p, b).is_ok() && fs::read(p).ok().as_deref() == Some(b.as_slice()),
                None => !p.exists() || fs::remove_file(p).is_ok(),
            };
            if !ok {
                failed.push(p.display().to_string());
            }
        }
        return Err(if failed.is_empty() {
            CommitError::NothingWritten(why)
        } else {
            CommitError::RestoreFailed(format!("{why}; restoring failed for {} (restore from .bak)", failed.join(", ")))
        });
    }
    for (p, _) in writes.iter().filter(|_| remove_md5) {
        let mut md5 = p.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = fs::remove_file(PathBuf::from(md5));
    }
    Ok(())
}

/// Converts `src` (any SERZ file) to XML at `dest` and returns `dest`.
pub fn convert_to_xml(serz: &Path, src: &Path, dest: &Path) -> Result<PathBuf> {
    run_serz(serz, src, dest, "xml")?;
    Ok(dest.to_path_buf())
}

/// Reads `path` as editable text. A `.bin` is converted to XML first.
pub fn open_document(path: &Path, serz: &Path, work: &Path) -> Result<String> {
    if is_bin(path) {
        fs::create_dir_all(work)?;
        let xml = work.join("open.xml");
        run_serz(serz, path, &xml, "xml")?;
        let bytes = fs::read(&xml)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        let bytes = fs::read(path)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Writes `text` to `path`. An existing file is kept as `<name>.bak` first (once, never overwritten).
/// For a `.bin` the text is compiled with `serz64` in `work` and checked there (see [`compile_checked`]) before the
/// real file is touched; the file is then replaced through a temporary file and read back, and gets its old bytes
/// back if that read-back differs.
pub fn save_document(path: &Path, text: &str, serz: &Path, work: &Path) -> Result<()> {
    let bytes = if is_bin(path) { compile_checked(text, serz, work)?.0 } else { text.as_bytes().to_vec() };
    commit(&[(path.to_path_buf(), bytes)], false).map_err(|e| Error::Io(io::Error::other(e.to_string())))
}

/// [`save_document`] for the text editor: every save of an existing file first keeps the state before it as
/// `<path>.bak`, or if that exists as the first free `.bak1` .. `.bak50` (so older versions can be fetched back).
/// Other writers keep the one-time `.bak` of [`save_document`]: batch functions would otherwise fill all 51 names.
pub fn save_document_numbered(path: &Path, text: &str, serz: &Path, work: &Path) -> Result<()> {
    if path.is_file() {
        backup_numbered(path)?;
    }
    save_document(path, text, serz, work)
}

/// [`backup_numbered`] that never fails for lack of a name: when `.bak` .. `.bak50` are all taken, the oldest of
/// `.bak1` .. `.bak50` is overwritten (`.bak`, the state before the first change, is kept).
pub fn backup_rotating(path: &Path) -> Result<()> {
    if backup_numbered(path).is_ok() {
        return Ok(());
    }
    let name = |i: usize| {
        let mut s = path.as_os_str().to_owned();
        s.push(format!(".bak{i}"));
        PathBuf::from(s)
    };
    let oldest = (1..=50).map(name).min_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    if let Some(p) = oldest {
        // written, not copied, so that the file gets the time of now
        fs::write(p, fs::read(path)?)?;
    }
    Ok(())
}

/// Copies `path` to `<path>.bak`, or if that exists to the first free `<path>.bak1` .. `.bak50`.
/// Errors when all 51 names are taken.
pub fn backup_numbered(path: &Path) -> Result<()> {
    let name = |suffix: String| {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    for n in 0..=50 {
        let target = name(if n == 0 { ".bak".into() } else { format!(".bak{n}") });
        if !target.exists() {
            fs::copy(path, target)?;
            return Ok(());
        }
    }
    Err(Error::Io(io::Error::other("Alle Sicherungen .bak..bak50 sind belegt")))
}

/// `<dir>\<stem><ext>`, or if that is taken `<stem>_2<ext>`, `_3` ..: the first name for which neither the file nor
/// `<name><companion>` (e.g. its `.MD5`) exists, so that writing there replaces nothing.
pub fn free_path(dir: &Path, stem: &str, ext: &str, companion: Option<&str>) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}{ext}") } else { format!("{stem}_{n}{ext}") };
        let taken = dir.join(&name).exists() || companion.is_some_and(|c| dir.join(format!("{name}{c}")).exists());
        if !taken {
            return dir.join(name);
        }
        n += 1;
    }
}

/// Replaces every occurrence of `find` in `text`. Returns the new text and the count.
pub fn replace_all(text: &str, find: &str, replacement: &str, match_case: bool) -> (String, usize) {
    if find.is_empty() {
        return (text.to_string(), 0);
    }
    if match_case {
        let n = text.matches(find).count();
        return (text.replace(find, replacement), n);
    }
    let (lower_text, lower_find) = (text.to_lowercase(), find.to_lowercase());
    // Lower-casing can change byte lengths for a few characters; fall back to exact matching then.
    if lower_text.len() != text.len() {
        let n = text.matches(find).count();
        return (text.replace(find, replacement), n);
    }
    let mut out = String::with_capacity(text.len());
    let (mut last, mut n) = (0, 0);
    for (i, _) in lower_text.match_indices(&lower_find) {
        out.push_str(&text[last..i]);
        out.push_str(replacement);
        last = i + find.len();
        n += 1;
    }
    out.push_str(&text[last..]);
    (out, n)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte ranges of every match of `find` in `text`; with `whole_word` a match must not touch a letter, digit or `_`.
fn match_ranges(text: &str, find: &str, match_case: bool, whole_word: bool) -> Vec<(usize, usize)> {
    if find.is_empty() {
        return Vec::new();
    }
    let lower = (!match_case).then(|| (text.to_lowercase(), find.to_lowercase()));
    // Lower-casing can change byte lengths for a few characters; match exactly then.
    let hits: Vec<usize> = match &lower {
        Some((t, f)) if t.len() == text.len() => t.match_indices(f.as_str()).map(|(i, _)| i).collect(),
        _ => text.match_indices(find).map(|(i, _)| i).collect(),
    };
    hits.into_iter()
        .map(|i| (i, i + find.len()))
        .filter(|&(a, b)| {
            !whole_word
                || (text[..a].chars().next_back().is_none_or(|c| !is_word_char(c)) && text[b..].chars().next().is_none_or(|c| !is_word_char(c)))
        })
        .collect()
}

/// [`replace_all`] with the option "whole words only".
pub fn replace_all_opts(text: &str, find: &str, replacement: &str, match_case: bool, whole_word: bool) -> (String, usize) {
    if !whole_word {
        return replace_all(text, find, replacement, match_case);
    }
    let ranges = match_ranges(text, find, match_case, true);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for &(a, b) in &ranges {
        out.push_str(&text[last..a]);
        out.push_str(replacement);
        last = b;
    }
    out.push_str(&text[last..]);
    (out, ranges.len())
}

/// "Find next": the first match that starts at or after character position `from_char` (egui counts characters), else
/// the first one from the start of the text. Returns the match as a range of character positions.
pub fn find_next(text: &str, find: &str, from_char: usize, match_case: bool, whole_word: bool) -> Option<(usize, usize)> {
    let ranges = match_ranges(text, find, match_case, whole_word);
    let from_byte = text.char_indices().nth(from_char).map(|(i, _)| i).unwrap_or(text.len());
    let &(a, b) = ranges.iter().find(|&&(a, _)| a >= from_byte).or_else(|| ranges.first())?;
    Some((text[..a].chars().count(), text[..b].chars().count()))
}

/// One hit of [`find_in_files`].
#[derive(Debug, Clone)]
pub struct FileHit {
    pub path: PathBuf,
    pub line: usize,
    pub text: String,
}

/// Searches the text files (`.xml`, `.proxyxml`, `.txt`, `.lua`, `.csv`) below `root` for `find`
/// (case-insensitive). At most `limit` hits are returned.
pub fn find_in_files(root: &Path, find: &str, limit: usize) -> Vec<FileHit> {
    if find.is_empty() {
        return Vec::new();
    }
    let needle = find.to_lowercase();
    let files: Vec<PathBuf> = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .map(|x| matches!(x.to_ascii_lowercase().to_str(), Some("xml" | "proxyxml" | "txt" | "lua" | "csv")))
                    .unwrap_or(false)
        })
        .map(|e| e.into_path())
        .collect();
    let mut hits: Vec<FileHit> = files
        .par_iter()
        .flat_map_iter(|p| {
            let text = fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            text.lines()
                .enumerate()
                .filter(|(_, l)| l.to_lowercase().contains(&needle))
                .map(|(i, l)| FileHit { path: p.clone(), line: i + 1, text: l.trim().chars().take(200).collect() })
                .collect::<Vec<_>>()
        })
        .collect();
    hits.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_files_are_replaced_and_their_md5_removed() {
        let dir = std::env::temp_dir().join(format!("ts-tools-readonly-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, md5) = (dir.join("a.bin"), dir.join("a.bin.MD5"));
        for (p, bytes) in [(&file, "old"), (&md5, "m")] {
            unlock(p);
            fs::write(p, bytes).unwrap();
            let mut perm = fs::metadata(p).unwrap().permissions();
            perm.set_readonly(true);
            fs::set_permissions(p, perm).unwrap();
        }
        commit_files(&[(file.clone(), b"new".to_vec())]).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert!(!md5.exists());
        unlock(&dir.join("a.bin.bak"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_all_counts_and_ignores_case_when_asked() {
        assert_eq!(replace_all("Aa aA", "aa", "x", false), ("x x".to_string(), 2));
        assert_eq!(replace_all("Aa aA", "aa", "x", true), ("Aa aA".to_string(), 0));
        assert_eq!(replace_all("abc", "", "x", false).1, 0);
    }

    #[test]
    fn whole_words_and_find_next() {
        let t = "Zug Zugfolge zug; Zug_x ZUG";
        assert_eq!(replace_all_opts(t, "zug", "T", false, true), ("T Zugfolge T; Zug_x T".to_string(), 3));
        assert_eq!(replace_all_opts(t, "zug", "T", true, true).1, 1);
        assert_eq!(replace_all_opts(t, "zug", "T", false, false).1, 5);
        // characters, not bytes: "ä" counts as one
        let u = "ä Zug Zug";
        assert_eq!(find_next(u, "Zug", 0, true, true), Some((2, 5)));
        assert_eq!(find_next(u, "Zug", 3, true, true), Some((6, 9)));
        // wraps around to the first match
        assert_eq!(find_next(u, "Zug", 7, true, true), Some((2, 5)));
        assert_eq!(find_next(u, "nix", 0, true, true), None);
        assert_eq!(find_next(u, "", 0, true, true), None);
    }

    #[test]
    fn saves_text_with_a_one_time_backup_and_finds_in_files() {
        let base = std::env::temp_dir().join("ts-tools-editor-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("a.xml");
        fs::write(&f, "<a>old</a>").unwrap();
        let none = base.join("serz.exe");
        save_document(&f, "<a>new</a>", &none, &base).unwrap();
        save_document(&f, "<a>newer</a>", &none, &base).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "<a>newer</a>");
        assert_eq!(fs::read_to_string(base.join("a.xml.bak")).unwrap(), "<a>old</a>");
        let hits = find_in_files(&base, "NEWER", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line, 1);
    }

    #[test]
    fn editor_saves_keep_numbered_backups() {
        let base = std::env::temp_dir().join("ts-tools-editor-numbered-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("a.xml");
        let none = base.join("serz.exe");
        // a new file has nothing to keep
        save_document_numbered(&f, "<a>1</a>", &none, &base).unwrap();
        assert!(!base.join("a.xml.bak").exists());
        for v in 2..=4 {
            save_document_numbered(&f, &format!("<a>{v}</a>"), &none, &base).unwrap();
        }
        assert_eq!(fs::read_to_string(&f).unwrap(), "<a>4</a>");
        assert_eq!(fs::read_to_string(base.join("a.xml.bak")).unwrap(), "<a>1</a>");
        assert_eq!(fs::read_to_string(base.join("a.xml.bak1")).unwrap(), "<a>2</a>");
        assert_eq!(fs::read_to_string(base.join("a.xml.bak2")).unwrap(), "<a>3</a>");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn stub_outputs_are_rejected() {
        // the 8-byte stub serz64 writes for an XML with a bare '&'
        assert!(plausible_output("bin", 900, b"SERZ\0\0\x01\0").is_err());
        assert!(plausible_output("bin", 100_000, &[b"SERZ".as_slice(), &[0u8; 200]].concat()).is_err(), "far too small for its XML");
        assert!(plausible_output("bin", 100_000, &[b"SERZ".as_slice(), &[0u8; 5000]].concat()).is_ok());
        assert!(plausible_output("bin", 100, &[b"XXXX".as_slice(), &[0u8; 100]].concat()).is_err());
        assert!(plausible_output("xml", 100, b"<?xml version=\"1.0\"?><a>text text text</a>").is_ok());
        assert!(plausible_output("xml", 100, b"SERZ").is_err());
        assert_eq!(element_count("<?xml v?><!-- c --><a x=\"1\"><b/><c>&lt;d&gt;</c><d:nil/></a>"), 3);
    }

    #[test]
    fn a_bare_ampersand_never_replaces_the_file() {
        // with a missing serz the compile fails before the file is touched
        let base = std::env::temp_dir().join(format!("ts-tools-editor-amp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("Scenario.bin");
        fs::write(&f, b"SERZ original bytes").unwrap();
        assert!(save_document(&f, "<a>TGV_R1_B&S</a>", &base.join("no-serz.exe"), &base.join("work")).is_err());
        assert_eq!(fs::read(&f).unwrap(), b"SERZ original bytes");
        assert!(!base.join("Scenario.bin.bak").exists(), "nothing written, no backup needed");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_restores_every_file_when_one_fails() {
        let base = std::env::temp_dir().join(format!("ts-tools-editor-commit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let (a, b) = (base.join("a.bin"), base.join("b.xml"));
        fs::write(&a, b"old a").unwrap();
        fs::write(&b, b"old b").unwrap();
        fs::write(base.join("a.bin.MD5"), b"m").unwrap();
        // the second file is held open without write or delete sharing (as a running game does): replacing it fails,
        // the first file must get its bytes back
        #[cfg(windows)]
        let e = {
            use std::os::windows::fs::OpenOptionsExt;
            let _held = fs::OpenOptions::new().read(true).share_mode(1).open(&b).unwrap();
            commit_files(&[(a.clone(), b"new a".to_vec()), (b.clone(), b"x".to_vec())])
        };
        #[cfg(not(windows))]
        let e: std::result::Result<(), CommitError> = Ok(());
        if cfg!(windows) {
            assert!(matches!(e, Err(CommitError::NothingWritten(_))), "{e:?}");
            assert_eq!(fs::read(&a).unwrap(), b"old a");
            assert_eq!(fs::read(&b).unwrap(), b"old b");
            assert!(base.join("a.bin.MD5").exists());
            fs::write(base.join("a.bin.MD5"), b"m").unwrap();
        } else {
            fs::write(&a, b"old a").unwrap();
            fs::write(&b, b"old b").unwrap();
            let _ = fs::remove_file(base.join("b.xml.bak"));
        }
        // all fine: both written, one-time backups, .MD5 gone, a new file is created
        let c = base.join("c.xml");
        commit_files(&[(a.clone(), b"new a".to_vec()), (b.clone(), b"new b".to_vec()), (c.clone(), b"c".to_vec())]).unwrap();
        assert_eq!((fs::read(&a).unwrap(), fs::read(&b).unwrap(), fs::read(&c).unwrap()), (b"new a".to_vec(), b"new b".to_vec(), b"c".to_vec()));
        assert_eq!(fs::read(base.join("a.bin.bak")).unwrap(), b"old a");
        assert!(!base.join("a.bin.MD5").exists() && !base.join("c.xml.bak").exists());
        let _ = fs::remove_dir_all(&base);
    }
}

/// Basic physics values of a vehicle blueprint (as XML text): first occurrence of each tag, raw values
/// without unit conversion (units are not verified). Only what real blueprints were seen to contain.
pub fn vehicle_physics(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for tag in ["EngineType", "Mass", "CollisionLength", "MaxPermissibleSpeed"] {
        let open = format!("<{tag}");
        let mut from = 0;
        while let Some(i) = xml[from..].find(&open) {
            let at = from + i;
            let rest = &xml[at + open.len()..];
            // Whole tag name only (`<Mass ` or `<Mass>`), not `<MassInKg`.
            if matches!(rest.chars().next(), Some(' ') | Some('>')) {
                if let (Some(gt), true) = (rest.find('>'), true) {
                    if let Some(lt) = rest[gt + 1..].find('<') {
                        let v = rest[gt + 1..gt + 1 + lt].trim();
                        if !v.is_empty() {
                            out.push((tag.to_string(), v.to_string()));
                        }
                    }
                }
                break;
            }
            from = at + open.len();
        }
    }
    out
}

/// Sets the value of the first `<tag>` (whole tag name) in a vehicle blueprint to `value`. For numbers with a
/// `d:alt_encoding` the encoding (the value as 8-byte little-endian double, hex) is recomputed. Returns the new
/// text, or `None` if the tag is missing or a numeric tag gets a non-number. Units are not checked.
pub fn set_physics_value(xml: &str, tag: &str, value: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut from = 0;
    loop {
        let at = from + xml[from..].find(&open)?;
        let after = at + open.len();
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>')) {
            from = after;
            continue;
        }
        let gt = xml[after..].find('>')? + after;
        if xml.as_bytes()[gt - 1] == b'/' {
            return None;
        }
        let end = xml[gt + 1..].find('<')? + gt + 1;
        let attrs = &xml[after..gt];
        let mut new_attrs = attrs.to_string();
        let value = value.trim();
        if let Some(k) = attrs.find("d:alt_encoding=\"") {
            let num: f64 = value.replace(',', ".").parse().ok()?;
            let hex: String = num.to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
            let vs = k + "d:alt_encoding=\"".len();
            let ve = attrs[vs..].find('"')? + vs;
            new_attrs = format!("{}{}{}", &attrs[..vs], hex, &attrs[ve..]);
        }
        return Some(format!("{}{}>{}{}", &xml[..after], new_attrs, value, &xml[end..]));
    }
}

#[cfg(test)]
mod physics_tests {
    use super::*;

    #[test]
    fn reads_first_values() {
        let x = r#"<a><MassInKg d:type="x">9</MassInKg><Mass d:type="sFloat32">80</Mass><MaxPermissibleSpeed>290</MaxPermissibleSpeed><EngineType d:type="cDeltaString">Electric</EngineType></a>"#;
        let v = vehicle_physics(x);
        assert!(v.contains(&("Mass".into(), "80".into())));
        assert!(v.contains(&("MaxPermissibleSpeed".into(), "290".into())));
        assert!(v.contains(&("EngineType".into(), "Electric".into())));
        assert!(vehicle_physics("<x/>").is_empty());
    }
}

#[cfg(test)]
mod set_physics_tests {
    use super::*;

    #[test]
    fn sets_value_and_encoding() {
        let x = r#"<a><MassInKg>9</MassInKg><Mass d:type="sFloat32" d:alt_encoding="0000000000000000" d:precision="string">80</Mass><EngineType d:type="cDeltaString">Electric</EngineType></a>"#;
        let o = set_physics_value(x, "Mass", "100").unwrap();
        assert!(o.contains(">100</Mass>") && o.contains("d:alt_encoding=\"0000000000005940\""));
        assert!(o.contains("<MassInKg>9<"));
        assert!(set_physics_value(x, "Mass", "abc").is_none());
        assert!(set_physics_value(x, "Nope", "1").is_none());
        assert!(set_physics_value(x, "EngineType", "Diesel").unwrap().contains(">Diesel<"));
    }
}

/// One numeric leaf element of a blueprint (`<Name d:type="sFloat32|sInt32 ...">number</Name>`).
#[derive(Debug, Clone, PartialEq)]
pub struct NumericField {
    /// Element name, with ` #n` appended from the second occurrence on (n counts from 2).
    pub label: String,
    pub value: String,
    /// Byte offset of the opening `<` of the element in the text it was read from.
    pub at: usize,
}

/// All numeric leaf elements (`sFloat32`, `sInt32`, `sUInt32`, `sUInt8`) of a converted blueprint, in file order.
/// Generic stand-in for the physics tables (its exact field list is not known).
pub fn numeric_fields(xml: &str) -> Vec<NumericField> {
    let mut out: Vec<NumericField> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find('<') {
        let at = pos + i;
        let Some(gt) = xml[at..].find('>').map(|g| g + at) else { break };
        let tag = &xml[at + 1..gt];
        pos = gt + 1;
        if tag.starts_with(['/', '?', '!']) || tag.ends_with('/') {
            continue;
        }
        let name_end = tag.find([' ', '\t', '\r', '\n']).unwrap_or(tag.len());
        let name = &tag[..name_end];
        let attrs = &tag[name_end..];
        if !["sFloat32", "sInt32", "sUInt32", "sUInt8"].iter().any(|t| attrs.contains(&format!("d:type=\"{t}\""))) {
            continue;
        }
        let Some(end) = xml[gt + 1..].find('<').map(|e| e + gt + 1) else { break };
        if !xml[end..].starts_with(&format!("</{name}>")) {
            continue;
        }
        let value = xml[gt + 1..end].trim();
        if value.parse::<f64>().is_err() {
            continue;
        }
        let n = seen.entry(name.to_string()).or_insert(0);
        *n += 1;
        let label = if *n == 1 { name.to_string() } else { format!("{name} #{n}") };
        out.push(NumericField { label, value: value.to_string(), at });
    }
    out
}

/// Sets the number of the element at byte offset `at` (from [`numeric_fields`]); recomputes `d:alt_encoding`.
pub fn set_numeric_at(xml: &str, at: usize, value: &str) -> Option<String> {
    let gt = xml[at..].find('>')? + at;
    let end = xml[gt + 1..].find('<')? + gt + 1;
    let tag = &xml[at..gt];
    let num: f64 = value.trim().replace(',', ".").parse().ok()?;
    let new_tag = match tag.find("d:alt_encoding=\"") {
        Some(k) => {
            let hex: String = num.to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
            let vs = k + "d:alt_encoding=\"".len();
            let ve = tag[vs..].find('"')? + vs;
            format!("{}{}{}", &tag[..vs], hex, &tag[ve..])
        }
        None => tag.to_string(),
    };
    let text = if num.fract() == 0.0 && num.abs() < 1e15 { format!("{}", num as i64) } else { format!("{num}") };
    Some(format!("{}{}>{}{}", &xml[..at], new_tag, text, &xml[end..]))
}

#[cfg(test)]
mod numeric_tests {
    use super::*;

    #[test]
    fn lists_and_sets_numeric_leaves() {
        let x = "<a><Mass d:type=\"sFloat32\" d:alt_encoding=\"0000000000004440\" d:precision=\"string\">40</Mass><Name d:type=\"cDeltaString\">x</Name><Mass d:type=\"sFloat32\">2.5</Mass><N d:type=\"sInt32\">7</N></a>";
        let f = numeric_fields(x);
        assert_eq!(f.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(), ["Mass", "Mass #2", "N"]);
        let y = set_numeric_at(x, f[0].at, "41,5").unwrap();
        assert!(y.contains(">41.5</Mass>") && y.contains("alt_encoding=\"0000000000C04440\""));
        assert_eq!(numeric_fields(&y)[1].value, "2.5");
        assert!(set_numeric_at(x, f[2].at, "abc").is_none());
    }
}
