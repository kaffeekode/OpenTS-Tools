//! "Clone for Reskin Blueprint" (menu id 25 of the Build List window).
//! Behaviour not verified against a real RailWorks run; only the pure helpers are unit-tested against the XML formats seen in
//! real assets (a `.GeoPcDx` run through `serz64` shows `<TextureByName><e d:type="cDeltaString">textures\[00]name</e>...</TextureByName>`;
//! a blueprint has `<GeometryID d:type="cDeltaString">Prov\Prod\Folder\Engine\[00]Name</GeometryID>`).
//!
//! Flow, per selected list row (blueprint `.bin`):
//! 1. `serz.exe "<bin>" xml:"<app>\TempFiles\<name>.xml"`, read the XML. (A row containing `Procedural` aborts with a message.)
//! 2. If `<GeometryID` exists: take its text `Prov\Prod\Folder\Engine\[00]Name`; remove the 4 characters `[00]`;
//!    the geometry file is `<RW>\Assets\Prov\Prod\Folder\Engine\Name.GeoPcDx`; the text from `[` on (`[00]Name`) is kept for
//!    later. The `.GeoPcDx` is copied to `<app>\TempFiles\Name.bin` and run through `serz.exe` a SECOND time (a `.GeoPcDx` is a
//!    serz container).
//! 3. In that XML every `<TextureByName` .. `</TextureByName` block is walked entry by entry (`<e ` elements; the `[00]`-style
//!    marker is stripped the same way). Entry starting with `textures\...`: relative to the geometry folder; starting with
//!    `..\`: relative to the parent folder(s); anything else: tried as written (ASSUMED relative to `Assets`).
//!    `<path>.TgPcDx` must exist (ASSUMED: geometry folder first, then `Assets`); if neither exists the line
//!    `<path>.TgPcDx` + CRLF goes to a "missing" report and the entry is skipped. Existing textures are appended to a list,
//!    followed - each only if the file exists - by the variants `<base>_Wi.tgpcdx`, `_sm`, `_nm`, `_nmc`, `_night` and `night`
//!    (base = path without extension, so `...night.tgpcdx` is `<base>night.tgpcdx`).
//! 4. The NEW FOLDER (full path below `...\Assets\`, empty = cancel) is asked for. `<new>\Textures` is created if missing. A
//!    batch file `\Tempfiles\do_clone.bat` with CRLF lines
//!       `Copy "<old blueprint .bin>" "<new>\<blueprint file name>"`
//!       `Copy "<RW>\Assets\...\Name.GeoPcDx" "<new>\Name.GeoPcDx"`
//!       `Copy "<texture>" "<new>\Textures"`   (one per collected texture, incl. variants)
//!    is run from `\Tempfiles`.
//! 5. The blueprint XML gets `<Name `, then `English`, `French`, `Italian`, `German`, `Spanish` := the typed name (same
//!    setters as `clone.rs`) and `GeometryID` := `<new folder relative to Assets>\[00]Name`. NO path replace and NO `\\` unescape
//!    here (unlike the plain clone). `serz.exe "<xml>" bin:"<app>\TempFiles\<base>.bin"`, an existing `<new>\<base>.bin` is
//!    deleted, the new `.bin` is copied there, `<assets>\BluePrints.pak` is deleted. Which name feeds the name tags (the
//!    dialog has one folder field; most likely its last component) is ASSUMED: the caller passes it.
use std::fs;
use std::path::{Path, PathBuf};

use crate::editor::{open_document, save_document};
use crate::error::Result;

/// Text of the first `<tag ...>text</tag>` (non-empty element), searching from `from`.
fn tag_text(xml: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let open = format!("<{tag}");
    let mut at = from;
    loop {
        let p = at + xml.get(at..)?.find(&open)?;
        let after = p + open.len();
        if !matches!(xml.as_bytes().get(after), Some(b' ' | b'>')) {
            at = after;
            continue;
        }
        let gt = xml[after..].find('>')? + after + 1;
        if xml.as_bytes()[gt - 2] == b'/' {
            at = gt;
            continue;
        }
        let end = xml[gt..].find('<')? + gt;
        return Some((gt, end));
    }
}

/// `GeometryID` text, e.g. `DTS_NL\RailVehicles\Vollert KR50EX\Engine\[00]KR50EX`.
pub fn geometry_id(xml: &str) -> Option<String> {
    let (a, b) = tag_text(xml, 0, "GeometryID")?;
    let t = xml[a..b].trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Geometry reference split: `(folder below Assets, "[00]Name" part, Name)`.
/// The folder has no trailing backslash. A GeometryID without `[` yields the last path piece as name and an empty marker.
pub fn geometry_parts(id: &str) -> (String, String, String) {
    match id.find('[') {
        Some(p) => {
            let dir = id[..p].trim_end_matches('\\').to_string();
            let marker = id[p..].to_string();
            let name = marker.get(4..).unwrap_or("").to_string();
            (dir, marker, name)
        }
        None => match id.rfind('\\') {
            Some(p) => (id[..p].to_string(), String::new(), id[p + 1..].to_string()),
            None => (String::new(), String::new(), id.to_string()),
        },
    }
}

/// Removes the `[00]`-style marker (4 characters starting at `[`) from a texture/geometry reference.
pub fn strip_marker(s: &str) -> String {
    match s.find('[') {
        Some(p) if s.len() >= p + 4 => format!("{}{}", &s[..p], &s[p + 4..]),
        _ => s.to_string(),
    }
}

/// All `<e ...>text</e>` texts inside `<TextureByName>` blocks of a serz'd `.GeoPcDx`, in order, duplicates kept
/// out (each existing file is added once per entry; a repeat would only give a duplicate `Copy` line).
pub fn texture_entries(geo_xml: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(p) = geo_xml[at..].find("<TextureByName") {
        let start = at + p;
        let end = geo_xml[start..].find("</TextureByName").map(|e| start + e).unwrap_or(geo_xml.len());
        let mut q = start;
        while let Some(e) = geo_xml[q..end].find("<e ").or_else(|| geo_xml[q..end].find("<e>")) {
            let tag = q + e;
            let Some(gt) = geo_xml[tag..end].find('>') else { break };
            let a = tag + gt + 1;
            if geo_xml.as_bytes()[a - 2] == b'/' {
                q = a;
                continue;
            }
            let Some(b) = geo_xml[a..end].find('<') else { break };
            let t = geo_xml[a..a + b].trim().to_string();
            if !t.is_empty() && !out.contains(&t) {
                out.push(t);
            }
            q = a + b;
        }
        at = end;
    }
    out
}

/// Path of a texture entry below `Assets` without extension: `textures\[00]x` + geometry folder -> `<geo_dir>\textures\x`;
/// `..\..\x` pops folders of `geo_dir`; other entries are taken as written (ASSUMED relative to Assets).
pub fn texture_path(entry: &str, geo_dir: &str) -> String {
    let e = strip_marker(entry).replace('/', "\\");
    if e.len() >= 4 && e[..4].eq_ignore_ascii_case("text") {
        return join(geo_dir, &e);
    }
    if e.starts_with("..\\") {
        let mut dir: Vec<&str> = geo_dir.split('\\').filter(|s| !s.is_empty()).collect();
        let mut rest = e.as_str();
        while let Some(r) = rest.strip_prefix("..\\") {
            dir.pop();
            rest = r;
        }
        return join(&dir.join("\\"), rest);
    }
    e
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() { file.to_string() } else { format!("{}\\{}", dir.trim_end_matches('\\'), file) }
}

/// File names of a texture and its variants, in the order: `<base>.TgPcDx`, `_Wi`, `_sm`, `_nm`, `_nmc`,
/// `_night`, `night` (all `.tgpcdx`). `base` has no extension.
pub fn texture_variants(base: &str) -> Vec<String> {
    let mut v = vec![format!("{base}.TgPcDx")];
    for s in ["_Wi", "_sm", "_nm", "_nmc", "_night", "night"] {
        v.push(format!("{base}{s}.tgpcdx"));
    }
    v
}

/// Text of `do_clone.bat`: CRLF-terminated `Copy "src" "dst"` lines (blueprint, geometry, then every texture to `<new>\Textures`).
pub fn do_clone_bat(old_bin: &str, geo_file: &str, new_folder: &str, textures: &[String]) -> String {
    let leaf = |p: &str| p.rsplit('\\').next().unwrap_or(p).to_string();
    let nf = new_folder.trim_end_matches('\\');
    let mut s = format!("Copy \"{old_bin}\" \"{nf}\\{}\"\r\n", leaf(old_bin));
    s.push_str(&format!("Copy \"{geo_file}\" \"{nf}\\{}\"\r\n", leaf(geo_file)));
    for t in textures {
        s.push_str(&format!("Copy \"{t}\" \"{nf}\\Textures\"\r\n"));
    }
    s
}

fn replace_range(xml: &str, a: usize, b: usize, v: &str) -> String {
    format!("{}{}{}", &xml[..a], v, &xml[b..])
}

/// Pure XML step 5: `<Name>`, English/French/Italian/German/Spanish := `name`, `GeometryID` := `<rel_new>\<marker>`
/// (`marker` = `[00]Name`; `rel_new` = new folder below Assets, e.g. `DTS_NL\RailVehicles\KR50EXC`).
/// `None` if there is no `<Name `/`<Name>` or no `GeometryID`.
pub fn reskin_xml(xml: &str, name: &str, rel_new: &str, marker: &str) -> Option<String> {
    let pos = xml.find("<Name ").or_else(|| xml.find("<Name>"))?;
    let mut out = xml.to_string();
    for tag in ["Name", "English", "French", "Italian", "German", "Spanish"] {
        if let Some((a, b)) = tag_text(&out, pos, tag) {
            out = replace_range(&out, a, b, name);
        }
    }
    let (a, b) = tag_text(&out, 0, "GeometryID")?;
    Some(replace_range(&out, a, b, &format!("{}\\{}", rel_new.trim_matches('\\'), marker)))
}

/// `Prov\Prod\New` from the full new folder path: `Mid(path, InStrRev(path, "\Assets") + 8)`.
pub fn rel_below_assets(new_folder: &str) -> Option<String> {
    let lower = new_folder.to_ascii_lowercase();
    let p = lower.rfind("\\assets")?;
    Some(new_folder.get(p + 8..)?.trim_matches('\\').to_string())
}

/// Result of [`clone_reskin_file`].
#[derive(Debug, Clone, Default)]
pub struct ReskinReport {
    pub new_bin: PathBuf,
    pub copied_textures: usize,
    /// texture references that go into the "missing" report (file not found).
    pub missing: Vec<String>,
    pub bat: String,
}

/// The reskin target must be a folder below `rw_assets` that is missing or empty, so that nothing is overwritten.
fn check_reskin_target(rw_assets: &Path, new_folder: &Path) -> Result<()> {
    let refuse = |m: String| -> Result<()> { Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, m).into()) };
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let (root, target) = (norm(rw_assets), norm(new_folder));
    let below = target.strip_prefix(&root).and_then(|r| r.strip_prefix('\\'));
    if !below.is_some_and(|r| r.split('\\').all(crate::clone::plain_name)) {
        return refuse("Zielordner liegt nicht unter ...\\Assets".into());
    }
    if new_folder.exists() && !fs::read_dir(new_folder).is_ok_and(|mut d| d.next().is_none()) {
        return refuse(format!("Zielordner ist nicht leer, nichts wird überschrieben: {}", new_folder.display()));
    }
    Ok(())
}

/// File-level "Clone for Reskin". `rw_assets` = `<RW>\Assets`, `new_folder` = full folder below it, `name` = text for the
/// name tags, `app_dir` = folder for `Tempfiles\do_clone.bat`. The batch is written AND emulated here (plain copies, no shell),
/// so no `cmd` is started. Behaviour not verified against a real RailWorks run, see the module docs.
pub fn clone_reskin_file(bin: &Path, rw_assets: &Path, new_folder: &Path, name: &str, app_dir: &Path, serz: &Path, work: &Path, blueprints_pak: Option<&Path>) -> Result<ReskinReport> {
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_string());
    if name.trim().is_empty() || new_folder.as_os_str().is_empty() {
        return Err(invalid("leerer Name/Ordner").into());
    }
    if bin.to_string_lossy().contains("Procedural") {
        return Err(invalid("Procedural-Blueprints werden nicht unterstuetzt").into());
    }
    check_reskin_target(rw_assets, new_folder)?;
    let nf = new_folder.to_string_lossy().into_owned();
    let rel_new = rel_below_assets(&nf).ok_or_else(|| invalid("Zielordner liegt nicht unter ...\\Assets"))?;
    let xml = open_document(bin, serz, work)?;
    let gid = geometry_id(&xml).ok_or_else(|| invalid("kein <GeometryID> im Blueprint"))?;
    let (geo_dir, marker, geo_name) = geometry_parts(&gid);
    let geo_file = rw_assets.join(&geo_dir).join(format!("{geo_name}.GeoPcDx"));
    if !geo_file.is_file() {
        return Err(invalid(&format!("Geometrie fehlt: {}", geo_file.display())).into());
    }
    // second serz run on the geometry copied as "<name>.bin"
    let tmp = work.join(format!("{geo_name}.bin"));
    fs::create_dir_all(work)?;
    fs::copy(&geo_file, &tmp)?;
    let geo_xml = open_document(&tmp, serz, &work.join("geo"))?;
    let _ = fs::remove_file(&tmp);
    let mut textures: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for e in texture_entries(&geo_xml) {
        let rel = texture_path(&e, &geo_dir);
        let base = rel.strip_suffix(".TgPcDx").or_else(|| rel.strip_suffix(".tgpcdx")).unwrap_or(&rel).to_string();
        let main = rw_assets.join(format!("{base}.TgPcDx"));
        if !main.is_file() {
            missing.push(format!("{base}.TgPcDx"));
            continue;
        }
        for v in texture_variants(&base) {
            let p = rw_assets.join(&v);
            if p.is_file() {
                let s = p.to_string_lossy().into_owned();
                if !textures.contains(&s) {
                    textures.push(s);
                }
            }
        }
    }
    let bat = do_clone_bat(&bin.to_string_lossy(), &geo_file.to_string_lossy(), &nf, &textures);
    let temp = app_dir.join("Tempfiles");
    fs::create_dir_all(&temp)?;
    fs::write(temp.join("do_clone.bat"), &bat)?;
    // emulate the batch (xcopy-free): target folders, then the Copy lines
    let existed = new_folder.is_dir();
    let tex_dir = new_folder.join("Textures");
    let leaf = |p: &Path| p.file_name().map(|s| s.to_owned()).unwrap_or_default();
    let target = new_folder.join(leaf(bin));
    let fill = || -> Result<()> {
        fs::create_dir_all(&tex_dir)?;
        fs::copy(bin, new_folder.join(leaf(bin)))?;
        fs::copy(&geo_file, new_folder.join(leaf(&geo_file)))?;
        for t in &textures {
            let t = PathBuf::from(t);
            fs::copy(&t, tex_dir.join(leaf(&t)))?;
        }
        let out = reskin_xml(&xml, name.trim(), &rel_new, &marker).ok_or_else(|| invalid("kein <Name>/<GeometryID> im Blueprint"))?;
        let _ = fs::remove_file(&target);
        save_document(&target, &out, serz, work)?;
        Ok(())
    };
    // the folder was empty or missing: on an error it is left that way again, so that a new try is not refused
    fill().inspect_err(|_| {
        if existed {
            let _ = fs::remove_dir_all(&tex_dir);
            for f in [bin, geo_file.as_path()] {
                let _ = fs::remove_file(new_folder.join(leaf(f)));
            }
        } else {
            let _ = fs::remove_dir_all(new_folder);
        }
    })?;
    if let Some(p) = blueprints_pak {
        let _ = fs::remove_file(p);
    }
    Ok(ReskinReport { new_bin: target, copied_textures: textures.len(), missing, bat })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BP: &str = "<a><Name d:type=\"cDeltaString\">Old</Name><English>Old</English><French/><Italian>Old</Italian><German>Old</German><Spanish>Old</Spanish>\
<GeometryID d:type=\"cDeltaString\">DTS_NL\\RailVehicles\\Vollert KR50EX\\Engine\\[00]KR50EX</GeometryID></a>";

    #[test]
    fn geometry_split() {
        let g = geometry_id(BP).unwrap();
        assert_eq!(geometry_parts(&g), ("DTS_NL\\RailVehicles\\Vollert KR50EX\\Engine".into(), "[00]KR50EX".into(), "KR50EX".into()));
        assert_eq!(geometry_parts("A\\B\\x").2, "x");
        assert_eq!(strip_marker("textures\\[00]sample"), "textures\\sample");
    }

    #[test]
    fn textures_from_geometry_xml() {
        let g = "<TextureByName>\n<e d:type=\"cDeltaString\">textures\\[00]a</e>\n<e d:type=\"cDeltaString\">textures\\[00]a</e><e d:type=\"cDeltaString\">..\\Common\\[00]b</e></TextureByName><x/>";
        assert_eq!(texture_entries(g), vec!["textures\\[00]a".to_string(), "..\\Common\\[00]b".to_string()]);
        assert_eq!(texture_path("textures\\[00]a", "P\\Q\\F\\Engine"), "P\\Q\\F\\Engine\\textures\\a");
        assert_eq!(texture_path("..\\Common\\[00]b", "P\\Q\\F\\Engine"), "P\\Q\\F\\Common\\b");
        let v = texture_variants("X\\a");
        assert_eq!(v[0], "X\\a.TgPcDx");
        assert_eq!(v[6], "X\\anight.tgpcdx");
        assert_eq!(v.len(), 7);
    }

    #[test]
    fn bat_and_xml() {
        let b = do_clone_bat("C:\\RW\\Assets\\P\\Q\\Old\\Engine\\K.bin", "C:\\RW\\Assets\\P\\Q\\Old\\Engine\\K.GeoPcDx", "C:\\RW\\Assets\\P\\Q\\New\\", &["C:\\t\\a.TgPcDx".into()]);
        assert_eq!(b, "Copy \"C:\\RW\\Assets\\P\\Q\\Old\\Engine\\K.bin\" \"C:\\RW\\Assets\\P\\Q\\New\\K.bin\"\r\nCopy \"C:\\RW\\Assets\\P\\Q\\Old\\Engine\\K.GeoPcDx\" \"C:\\RW\\Assets\\P\\Q\\New\\K.GeoPcDx\"\r\nCopy \"C:\\t\\a.TgPcDx\" \"C:\\RW\\Assets\\P\\Q\\New\\Textures\"\r\n");
        assert_eq!(rel_below_assets("C:\\RW\\Assets\\P\\Q\\New").unwrap(), "P\\Q\\New");
        let y = reskin_xml(BP, "New", "DTS_NL\\RailVehicles\\KR50EXC", "[00]KR50EX").unwrap();
        assert!(y.contains(">New</Name>") && y.contains(">New</Spanish>") && y.contains("<French/>"));
        assert!(y.contains(">DTS_NL\\RailVehicles\\KR50EXC\\[00]KR50EX</GeometryID>"));
        assert!(reskin_xml("<a/>", "x", "y", "z").is_none());
    }

    #[test]
    fn reskin_target_must_be_new_or_empty() {
        let base = std::env::temp_dir().join(format!("ts_reskin_guard_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let assets = base.join("Assets");
        let full = assets.join("P").join("Q").join("Full");
        fs::create_dir_all(&full).unwrap();
        fs::write(full.join("a.bin"), b"keep").unwrap();
        let empty = assets.join("P").join("Q").join("Empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(check_reskin_target(&assets, &empty).is_ok());
        assert!(check_reskin_target(&assets, &assets.join("P").join("Q").join("New")).is_ok());
        assert!(check_reskin_target(&assets, &full).is_err());
        assert!(check_reskin_target(&assets, &assets).is_err());
        assert!(check_reskin_target(&assets, &base.join("AssetsX").join("P")).is_err());
        assert!(check_reskin_target(&assets, &assets.join("..").join("Elsewhere")).is_err());
        let r = clone_reskin_file(&full.join("a.bin"), &assets, &full, "n", &base, &base.join("no-serz.exe"), &base.join("w"), None);
        assert!(r.is_err());
        assert_eq!(fs::read(full.join("a.bin")).unwrap(), b"keep");
        let _ = fs::remove_dir_all(&base);
    }

}
