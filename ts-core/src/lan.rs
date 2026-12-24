//! The binary `.lan` language files next to a route (`Content\Routes\<id>\de.lan`, `en.lan` …).
//!
//! Layout as found in the installed routes (every file there parses and writes back byte-identical):
//!
//! ```text
//! u32 count, u32 0x10 (table offset), u32 keys_start, u32 strings_start      (all little endian)
//! count x (u32 key_offset, u32 string_offset)                                  (absolute file offsets)
//! keys block:    the keys as ASCII, each terminated by one 0 byte, padded to a multiple of 16
//! strings block: the texts as UTF-16LE, each terminated by one 0 character
//! ```
//!
//! A route's `RouteProperties.xml` names its display name by a `<Key>`; the language files hold the text per key.
//! A cloned route gets new keys so that the copy does not share them with the original (see
//! [`rekey_route_names`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::Result;

/// One language file: the entries in file order, text as raw UTF-16 code units (lossless).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanFile {
    pub entries: Vec<(String, Vec<u16>)>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn u32_at(d: &[u8], at: usize) -> io::Result<usize> {
    d.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(|| bad("Datei zu kurz"))
}

impl LanFile {
    /// Parses a `.lan` file. Fails (never panics) on anything that does not fit the layout.
    pub fn parse(d: &[u8]) -> io::Result<Self> {
        let count = u32_at(d, 0)?;
        if u32_at(d, 4)? != 0x10 || count > d.len() / 8 {
            return Err(bad("keine .lan-Datei"));
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let (ko, so) = (u32_at(d, 0x10 + i * 8)?, u32_at(d, 0x14 + i * 8)?);
            let kend = d.get(ko..).and_then(|t| t.iter().position(|&b| b == 0)).ok_or_else(|| bad("Schlüssel ohne Ende"))? + ko;
            let key = String::from_utf8_lossy(&d[ko..kend]).into_owned();
            let mut units = Vec::new();
            let mut p = so;
            loop {
                let b = d.get(p..p + 2).ok_or_else(|| bad("Text ohne Ende"))?;
                let u = u16::from_le_bytes([b[0], b[1]]);
                if u == 0 {
                    break;
                }
                units.push(u);
                p += 2;
            }
            entries.push((key, units));
        }
        Ok(Self { entries })
    }

    /// The file bytes (same layout the installed files have).
    pub fn to_bytes(&self) -> Vec<u8> {
        let n = self.entries.len();
        let align = |x: usize| x.div_ceil(16) * 16;
        let keys_start = align(0x10 + n * 8);
        let keys_len: usize = self.entries.iter().map(|(k, _)| k.len() + 1).sum();
        let strings_start = align(keys_start + keys_len);
        let mut out = Vec::new();
        for v in [n as u32, 0x10, keys_start as u32, strings_start as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let (mut ko, mut so) = (keys_start, strings_start);
        for (k, t) in &self.entries {
            out.extend_from_slice(&(ko as u32).to_le_bytes());
            out.extend_from_slice(&(so as u32).to_le_bytes());
            ko += k.len() + 1;
            so += (t.len() + 1) * 2;
        }
        out.resize(keys_start, 0);
        for (k, _) in &self.entries {
            out.extend_from_slice(k.as_bytes());
            out.push(0);
        }
        out.resize(strings_start, 0);
        for (_, t) in &self.entries {
            for u in t {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
        out
    }

    /// The text of `key`, if present.
    pub fn text(&self, key: &str) -> Option<String> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, t)| String::from_utf16_lossy(t))
    }

    /// Renames the keys given as `(old, new)`. Returns how many entries changed.
    pub fn rename_keys(&mut self, map: &[(String, String)]) -> usize {
        let mut n = 0;
        for (k, _) in &mut self.entries {
            if let Some((_, new)) = map.iter().find(|(old, _)| old == k) {
                *k = new.clone();
                n += 1;
            }
        }
        n
    }
}

/// The `.lan` files directly inside `dir` (not in sub folders), sorted by name.
pub fn lan_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lan")))
        .collect();
    v.sort();
    v
}

/// The `<Key>` texts of the `<Localisation-cUserLocalisedString>` blocks of a properties file, in file order,
/// without empty ones and duplicates.
pub fn localisation_keys(xml: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(a) = rest.find("<Key") {
        let after = &rest[a..];
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            rest = &after[gt..];
            continue;
        }
        let Some(end) = after[gt..].find("</Key>") else { break };
        let key = after[gt + 1..gt + end].trim();
        if !key.is_empty() && !out.iter().any(|k| k == key) {
            out.push(key.to_string());
        }
        rest = &after[gt + end..];
    }
    out
}

/// Writes `bytes`; a read-only flag copied from the original (installed files are often read-only) is cleared first.
fn write_file(p: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Ok(m) = fs::metadata(p) {
        let mut perm = m.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            fs::set_permissions(p, perm)?;
        }
    }
    fs::write(p, bytes)
}

/// What [`rekey_route_names`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RekeyReport {
    /// Keys that got a new value (old, new).
    pub keys: Vec<(String, String)>,
    /// `.lan` files rewritten.
    pub lan_files: usize,
}

/// Gives a freshly cloned route its own localisation keys: every `<Key>` of its `RouteProperties.xml` that is also
/// a key in one of the route's `.lan` files gets a new GUID (from `new_key`), in the properties file and in all `.lan`
/// files, so the copy keeps the name in every language. Keys not found in any `.lan` stay (their texts live in the
/// XML itself). Writes only when something changes; each `.lan` file is read back and compared.
pub fn rekey_route_names(route_dir: &Path, mut new_key: impl FnMut() -> String) -> Result<RekeyReport> {
    let props = route_dir.join("RouteProperties.xml");
    let mut report = RekeyReport::default();
    let Ok(xml) = fs::read_to_string(&props) else { return Ok(report) };
    let mut lans: Vec<(PathBuf, LanFile)> = Vec::new();
    for p in lan_files(route_dir) {
        if let Ok(l) = fs::read(&p).and_then(|b| LanFile::parse(&b)) {
            lans.push((p, l));
        }
    }
    for old in localisation_keys(&xml) {
        if lans.iter().any(|(_, l)| l.entries.iter().any(|(k, _)| *k == old)) {
            report.keys.push((old, new_key()));
        }
    }
    if report.keys.is_empty() {
        return Ok(report);
    }
    let mut new_xml = xml.clone();
    for (old, new) in &report.keys {
        new_xml = new_xml.replace(&format!(">{old}</Key>"), &format!(">{new}</Key>"));
    }
    // the XML keeps its own line endings: only the key texts changed
    write_file(&props, new_xml.as_bytes())?;
    for (p, l) in &mut lans {
        if l.rename_keys(&report.keys) > 0 {
            let bytes = l.to_bytes();
            write_file(p, &bytes)?;
            if LanFile::parse(&fs::read(&*p)?)? != *l {
                return Err(io::Error::other(format!("{}: Rückprüfung fehlgeschlagen", p.display())).into());
            }
            report.lan_files += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(keys: &[(&str, &str)]) -> LanFile {
        LanFile { entries: keys.iter().map(|(k, t)| (k.to_string(), t.encode_utf16().collect())).collect() }
    }

    #[test]
    fn writes_and_parses_back() {
        let l = sample(&[("11111111-1111-1111-1111-111111111111", "Hamburg - Hannover"), ("RS_TXT", ""), ("k3", "Größe ü")]);
        let b = l.to_bytes();
        assert_eq!(&b[4..8], &0x10u32.to_le_bytes());
        assert_eq!(b.len() % 2, 0);
        let p = LanFile::parse(&b).unwrap();
        assert_eq!(p, l);
        assert_eq!(p.text("k3").as_deref(), Some("Größe ü"));
        assert_eq!(p.to_bytes(), b);
    }

    #[test]
    fn matches_the_installed_layout_of_a_small_file() {
        // en.lan of an installed route: 2 entries, keys at 0x20, texts at 0x70
        let l = sample(&[("09661859-ce17-e292-7882-af44cad5daf8", "ab"), ("72f89c42-20e6-ed0c-edde-43de670cf75e", "c")]);
        let b = l.to_bytes();
        assert_eq!(&b[..8], &[2, 0, 0, 0, 0x10, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), 0x20);
        assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 0x70);
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 0x45);
        assert_eq!(u32::from_le_bytes(b[28..32].try_into().unwrap()), 0x70 + 6);
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(LanFile::parse(b"").is_err());
        assert!(LanFile::parse(&[1, 0, 0, 0, 0x10, 0, 0, 0]).is_err());
        assert!(LanFile::parse(&[5, 0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(LanFile::parse(b"<?xml version=\"1.0\"?>").is_err());
    }

    #[test]
    fn finds_localisation_keys() {
        let xml = "<a><Key d:type=\"cDeltaString\">k1</Key><Key d:type=\"cDeltaString\"></Key><Key/><Key d:type=\"x\">k2</Key><Key d:type=\"x\">k1</Key></a>";
        assert_eq!(localisation_keys(xml), vec!["k1", "k2"]);
    }

    #[test]
    fn rekeys_xml_and_all_languages() {
        let dir = std::env::temp_dir().join("ts-tools-lan-rekey");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Sub")).unwrap();
        let xml = "<c>\r\n<Key d:type=\"cDeltaString\">old-1</Key>\r\n<Key d:type=\"cDeltaString\">not-in-lan</Key>\r\n</c>";
        fs::write(dir.join("RouteProperties.xml"), xml).unwrap();
        fs::write(dir.join("de.lan"), sample(&[("old-1", "Strecke"), ("other", "x")]).to_bytes()).unwrap();
        fs::write(dir.join("en.lan"), sample(&[("old-1", "Route")]).to_bytes()).unwrap();
        fs::write(dir.join("fr.lan"), sample(&[("unrelated", "y")]).to_bytes()).unwrap();
        fs::write(dir.join("Sub").join("it.lan"), sample(&[("old-1", "nested")]).to_bytes()).unwrap();
        let mut n = 0;
        let r = rekey_route_names(&dir, || {
            n += 1;
            format!("new-{n}")
        })
        .unwrap();
        assert_eq!(r.keys, vec![("old-1".to_string(), "new-1".to_string())]);
        assert_eq!(r.lan_files, 2);
        let x = fs::read_to_string(dir.join("RouteProperties.xml")).unwrap();
        assert_eq!(x, xml.replace(">old-1<", ">new-1<"));
        let de = LanFile::parse(&fs::read(dir.join("de.lan")).unwrap()).unwrap();
        assert_eq!(de.text("new-1").as_deref(), Some("Strecke"));
        assert_eq!(de.text("old-1"), None);
        assert_eq!(de.text("other").as_deref(), Some("x"));
        let fr = fs::read(dir.join("fr.lan")).unwrap();
        assert_eq!(fr, sample(&[("unrelated", "y")]).to_bytes());
        let it = LanFile::parse(&fs::read(dir.join("Sub").join("it.lan")).unwrap()).unwrap();
        assert!(it.text("old-1").is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clone_route_keeps_the_name_in_all_languages() {
        let base = std::env::temp_dir().join("ts-tools-lan-clone");
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src-route");
        fs::create_dir_all(src.join("Scenery")).unwrap();
        fs::write(src.join("RouteProperties.xml"), "<c><Key d:type=\"cDeltaString\">name-key</Key></c>").unwrap();
        for (f, t) in [("de.lan", "Hamburg"), ("en.lan", "Hamburg EN")] {
            fs::write(src.join(f), sample(&[("name-key", t), ("msg", "m")]).to_bytes()).unwrap();
        }
        fs::write(src.join("Scenery").join("a.bin"), b"1").unwrap();
        let (n, r) = crate::tools::copy_route_with_names(&base, "src-route", "dst-route").unwrap();
        assert_eq!(n, 4);
        assert_eq!((r.keys.len(), r.lan_files), (1, 2));
        let new_key = &r.keys[0].1;
        assert_eq!(new_key.len(), 36);
        let de = LanFile::parse(&fs::read(base.join("dst-route").join("de.lan")).unwrap()).unwrap();
        assert_eq!(de.text(new_key).as_deref(), Some("Hamburg"));
        assert!(fs::read_to_string(base.join("dst-route").join("RouteProperties.xml")).unwrap().contains(new_key.as_str()));
        // the original is untouched
        assert_eq!(fs::read_to_string(src.join("RouteProperties.xml")).unwrap(), "<c><Key d:type=\"cDeltaString\">name-key</Key></c>");
        let de0 = LanFile::parse(&fs::read(src.join("de.lan")).unwrap()).unwrap();
        assert_eq!(de0.text("name-key").as_deref(), Some("Hamburg"));
        let _ = fs::remove_dir_all(&base);
    }

    /// Opt-in: every root-level `.lan` of the installed routes parses and writes back byte-identical; routes that
    /// name their key in a `.lan` are re-keyed in a temp copy of just those files.
    #[test]
    fn real_route_lan_files_round_trip_and_rekey() {
        let Some(rw) = crate::testenv::railworks() else { return };
        let routes = rw.join("Content").join("Routes");
        let (mut files, mut rekeyed) = (0, 0);
        for e in fs::read_dir(&routes).unwrap().flatten() {
            let dir = e.path();
            let lans = lan_files(&dir);
            for p in &lans {
                let b = fs::read(p).unwrap();
                let l = LanFile::parse(&b).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                assert_eq!(l.to_bytes(), b, "{} does not round-trip", p.display());
                files += 1;
            }
            let Ok(xml) = fs::read_to_string(dir.join("RouteProperties.xml")) else { continue };
            let tmp = std::env::temp_dir().join("ts-tools-lan-real").join(e.file_name());
            let _ = fs::remove_dir_all(&tmp);
            fs::create_dir_all(&tmp).unwrap();
            fs::write(tmp.join("RouteProperties.xml"), &xml).unwrap();
            for p in &lans {
                fs::copy(p, tmp.join(p.file_name().unwrap())).unwrap();
            }
            let r = rekey_route_names(&tmp, || "ffffffff-ffff-4fff-8fff-ffffffffffff".into()).unwrap();
            if !r.keys.is_empty() {
                rekeyed += 1;
                let new_xml = fs::read_to_string(tmp.join("RouteProperties.xml")).unwrap();
                assert!(new_xml.contains("ffffffff-ffff-4fff-8fff-ffffffffffff") && new_xml.len() == xml.len());
                for p in lan_files(&tmp) {
                    let l = LanFile::parse(&fs::read(&p).unwrap()).unwrap();
                    let orig = LanFile::parse(&fs::read(routes.join(e.file_name()).join(p.file_name().unwrap())).unwrap()).unwrap();
                    assert_eq!(l.entries.len(), orig.entries.len());
                    if let Some((old, _)) = r.keys.first() {
                        assert_eq!(l.text("ffffffff-ffff-4fff-8fff-ffffffffffff"), orig.text(old));
                    }
                }
            }
            let _ = fs::remove_dir_all(&tmp);
        }
        eprintln!("real .lan files: {files}, routes re-keyed: {rekeyed}");
    }
}
