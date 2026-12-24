//! "Clone selected Asset" and "Clone Selected rolling-stock".
//! Both functions share the same skeleton: ask for a new name (empty -> abort), create the target folder, copy the asset's
//! folder (xcopy `/s /y` semantics), serz the copied `.bin` to XML, then
//!   1. set the text of the first `<Name …>` and, searching from there, of `<English>`, `<French>`, `<German>`, `<Italian>`,
//!      `<Spanish>` to the new name;
//!   2. two `Replace(xml, find, repl)` calls on strings derived from the old/new path components (modelled here as
//!      `Replace(old_name -> new_name)`), then
//!   3. `Replace(xml, "\\", "\")` (two backslashes -> one).
//!   Then serz -> `.bin`, `BluePrints.pak` is deleted. Clone rolling-stock uses the same chain.
//! Behaviour not verified against a real RailWorks run: steps 1 and 3 are implemented as described, step 2 is an assumption.
//! The file wrapper replaces xcopy by a recursive copy of the asset's parent folder to a sibling folder `new_name`
//! and edits the copy of the `.bin` in place (original file name kept).
use std::fs;
use std::path::{Path, PathBuf};

use crate::editor::{open_document, save_document};
use crate::error::Result;

fn set_text_from(xml: &str, from: usize, tag: &str, value: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut at = from;
    loop {
        let p = at + xml[at..].find(&open)?;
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
        return Some(format!("{}{}{}", &xml[..gt], value, &xml[end..]));
    }
}

/// Pure transform. `None` if there is no `<Name …>`.
pub fn clone_xml(xml: &str, old_name: &str, new_name: &str) -> Option<String> {
    let pos = xml.find("<Name ").or_else(|| xml.find("<Name>"))?;
    let mut out = xml.to_string();
    for tag in ["Name", "English", "French", "German", "Italian", "Spanish"] {
        if let Some(n) = set_text_from(&out, pos, tag, new_name) {
            out = n;
        }
    }
    if !old_name.is_empty() {
        out = out.replace(old_name, new_name);
    }
    Some(out.replace("\\\\", "\\"))
}

/// Reference run ("Clone Selected Rolling-Stock", 2026-12-11; dialog fields Folder name / Internal name / File name):
/// `<Name>` + English/French/Italian/German/Spanish := `internal_name`; only the asset-path prefix
/// `Provider\Product\OldFolder` -> `Provider\Product\NewFolder` is rewritten (CsvFile, GeometryID, AnimationName, ...);
/// BlueprintID references of the form `OldFolder\...` are left alone. The output file is `<file name>.bin` and the
/// copy step is `xcopy "<old dir>\*.*" "<new dir>\*.*" /s /y`.
pub fn clone_rolling_stock_xml(xml: &str, old_prefix: &str, new_prefix: &str, internal_name: &str) -> Option<String> {
    let named = clone_xml(xml, "", internal_name)?;
    Some(named.replace(old_prefix, new_prefix))
}

/// Recursive copy of `src` into `dst` (xcopy /s /y: creates `dst`, overwrites existing files).
pub fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir_all(&e.path(), &to)?;
        } else {
            fs::copy(e.path(), &to)?;
            crate::editor::unlock(&to);
        }
    }
    Ok(())
}

/// Whether `name` is one plain file or folder name for Windows: no separators, no `.` / `..`, nothing Windows would
/// silently change (trailing dot or blank).
pub fn plain_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

/// Runs `fill` in the new folder `dst`. An existing `dst` is refused, and the folder is removed again if `fill` fails.
fn in_new_dir<T>(dst: &Path, fill: impl FnOnce() -> Result<T>) -> Result<T> {
    if let Err(e) = fs::create_dir(dst) {
        let why = if e.kind() == std::io::ErrorKind::AlreadyExists { format!("Ziel gibt es schon: {}", dst.display()) } else { format!("{}: {e}", dst.display()) };
        return Err(std::io::Error::new(e.kind(), why).into());
    }
    fill().inspect_err(|_| {
        let _ = fs::remove_dir_all(dst);
    })
}

/// Clones the folder of `bin` to a sibling folder `new_name`, edits the copied `.bin`; returns its path.
/// `blueprints_pak` (e.g. `<assets>\BluePrints.pak`) is deleted if given.
pub fn clone_file(bin: &Path, new_name: &str, serz: &Path, work: &Path, blueprints_pak: Option<&Path>) -> Result<PathBuf> {
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_string());
    if !plain_name(new_name) {
        return Err(invalid("ungültiger Name (ein einfacher Ordnername ohne \\ / : und ..)").into());
    }
    let src_dir = bin.parent().ok_or_else(|| invalid("kein Ordner"))?;
    let old_name = src_dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dst_dir = src_dir.with_file_name(new_name);
    let target = dst_dir.join(bin.file_name().ok_or_else(|| invalid("kein Dateiname"))?);
    in_new_dir(&dst_dir, || {
        copy_dir_all(src_dir, &dst_dir)?;
        let xml = open_document(&target, serz, work)?;
        let out = clone_xml(&xml, &old_name, new_name).ok_or_else(|| invalid("kein <Name> im Blueprint"))?;
        save_document(&target, &out, serz, work)
    })?;
    if let Some(p) = blueprints_pak {
        let _ = fs::remove_file(p);
    }
    Ok(target)
}

/// File-level "Clone Selected Rolling-Stock" using the prefix rewrite checked against a recorded run ([`clone_rolling_stock_xml`]).
/// The `Provider\Product\OldFolder` prefix is taken from `bin` (the first three path components below an `Assets` folder);
/// the folder `Provider\Product\OldFolder` is copied (xcopy /s /y) to `Provider\Product\<new_folder>`, and the cloned
/// blueprint is written as `<file_name>.bin` at the same relative place in the copy. Behaviour not verified against a real RailWorks run:
/// its end-to-end copy target could not be observed (sandbox error #76); only the XML transform is reference-checked.
pub fn clone_rolling_stock_file(bin: &Path, new_folder: &str, internal_name: &str, file_name: &str, serz: &Path, work: &Path, blueprints_pak: Option<&Path>) -> Result<PathBuf> {
    let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_string());
    let (new_folder, internal_name, file_name) = (new_folder.trim(), internal_name.trim(), file_name.trim().trim_end_matches(".bin"));
    if new_folder.is_empty() || internal_name.is_empty() || file_name.is_empty() {
        return Err(invalid("leerer Name").into());
    }
    if !plain_name(new_folder) || !plain_name(file_name) {
        return Err(invalid("ungültiger Name (ein einfacher Ordnername ohne \\ / : und ..)").into());
    }
    let comps: Vec<_> = bin.components().collect();
    let ai = comps
        .iter()
        .rposition(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("Assets"))
        .ok_or_else(|| invalid("kein Assets-Ordner im Pfad"))?;
    if comps.len() < ai + 5 {
        return Err(invalid("Pfad nicht tief genug (Provider\\Product\\Ordner\\...)").into());
    }
    let part = |i: usize| comps[ai + i].as_os_str().to_string_lossy().into_owned();
    let (prov, prod, old) = (part(1), part(2), part(3));
    let src_dir: PathBuf = comps[..ai + 4].iter().collect();
    let dst_dir = src_dir.with_file_name(new_folder);
    let rel: PathBuf = comps[ai + 4..comps.len() - 1].iter().collect();
    let original = bin.file_name().ok_or_else(|| invalid("kein Dateiname"))?;
    let copied = dst_dir.join(&rel).join(original);
    let target = dst_dir.join(&rel).join(format!("{file_name}.bin"));
    in_new_dir(&dst_dir, || {
        copy_dir_all(&src_dir, &dst_dir)?;
        // another blueprint of the source folder may already have the chosen file name
        if target.exists() && !original.to_string_lossy().eq_ignore_ascii_case(&format!("{file_name}.bin")) {
            return Err(invalid(&format!("Ziel gibt es schon: {file_name}.bin")).into());
        }
        let xml = open_document(&copied, serz, work)?;
        let out = clone_rolling_stock_xml(&xml, &format!("{prov}\\{prod}\\{old}"), &format!("{prov}\\{prod}\\{new_folder}"), internal_name)
            .ok_or_else(|| invalid("kein <Name> im Blueprint"))?;
        save_document(&target, &out, serz, work)
    })?;
    if let Some(p) = blueprints_pak {
        let _ = fs::remove_file(p);
    }
    Ok(target)
}

/// "Clone Selected rolling-stock" (mnuCloneDefault): same chain as [`clone_file`].
pub fn clone_default_file(bin: &Path, new_name: &str, serz: &Path, work: &Path, blueprints_pak: Option<&Path>) -> Result<PathBuf> {
    clone_file(bin, new_name, serz, work, blueprints_pak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_and_unescapes() {
        let x = "<a><Name d:type=\"cDeltaString\">Old</Name><English>Old</English><French/><German>Old</German>\n<P>Prov\\\\Old\\\\x.xml</P></a>";
        let y = clone_xml(x, "Old", "New").unwrap();
        assert!(y.contains(">New</Name>") && y.contains(">New</English>") && y.contains("<French/>") && y.contains(">New</German>"));
        assert!(y.contains("Prov\\New\\x.xml") && !y.contains("Old"));
        assert!(clone_xml("<a/>", "x", "y").is_none());
    }

    #[test]
    fn copies_tree_in_temp_dir() {
        let base = std::env::temp_dir().join(format!("ts_clone_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("Old");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.bin"), b"1").unwrap();
        fs::write(src.join("sub").join("b.txt"), b"2").unwrap();
        let dst = base.join("New");
        copy_dir_all(&src, &dst).unwrap();
        assert_eq!(fs::read(dst.join("a.bin")).unwrap(), b"1");
        assert_eq!(fs::read(dst.join("sub").join("b.txt")).unwrap(), b"2");
        copy_dir_all(&src, &dst).unwrap(); // overwrite (/y)
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn never_overwrites_and_takes_plain_names_only() {
        let base = std::env::temp_dir().join(format!("ts_clone_guard_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let product = base.join("Assets").join("P").join("Q");
        let bin = product.join("Old").join("a.bin");
        fs::create_dir_all(product.join("Old")).unwrap();
        fs::write(&bin, b"1").unwrap();
        fs::create_dir_all(product.join("Taken")).unwrap();
        fs::write(product.join("Taken").join("a.bin"), b"keep").unwrap();
        let (serz, work) = (base.join("no-serz.exe"), base.join("work"));
        let clone = |folder: &str, file: &str| clone_rolling_stock_file(&bin, folder, "Name", file, &serz, &work, None);
        for bad in ["..", ".", "a\\b", "a/b", "C:", "x.", "..\\Other"] {
            assert!(!plain_name(bad), "{bad}");
            assert!(clone(bad, "f").is_err() && clone("New", bad).is_err(), "{bad}");
        }
        assert!(clone("Taken", "a").is_err() && clone("Old", "a").is_err());
        assert!(clone_file(&bin, "Taken", &serz, &work, None).is_err());
        assert_eq!(fs::read(product.join("Taken").join("a.bin")).unwrap(), b"keep");
        assert_eq!(fs::read(&bin).unwrap(), b"1");
        // a failed clone (no serz) leaves nothing behind that would block the next try
        assert!(clone("New", "a").is_err() && clone_file(&bin, "New", &serz, &work, None).is_err());
        assert!(!product.join("New").exists());
        let _ = fs::remove_dir_all(&base);
    }

}
