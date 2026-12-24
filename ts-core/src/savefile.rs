//! `CurrentSave.bin` of a scenario: the game's running save for it. It can be saved as a copy, overwritten
//! with another file or deleted.
//! The `.MD5` next to it is handled as a pair. Only loose scenarios.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

fn err(m: &str) -> Error {
    Error::Io(io::Error::other(m.to_string()))
}

fn scenario_dir(route_dir: &Path, folder: &str) -> Result<PathBuf> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(err("ungültiger Ordnername"));
    }
    let dir = route_dir.join("Scenarios").join(folder);
    if !dir.is_dir() {
        return Err(err("Szenarioordner nicht gefunden (nur lose Szenarien)"));
    }
    Ok(dir)
}

fn md5_of(bin: &Path) -> PathBuf {
    PathBuf::from(format!("{}.MD5", bin.display()))
}

/// Path of the scenario's `CurrentSave.bin` if it exists.
pub fn current_save(route_dir: &Path, folder: &str) -> Option<PathBuf> {
    let p = scenario_dir(route_dir, folder).ok()?.join("CurrentSave.bin");
    p.is_file().then_some(p)
}

/// Copies `CurrentSave.bin` (and its `.MD5`, if any) to `dest` (a file path). Returns bytes copied.
pub fn save_current_as(route_dir: &Path, folder: &str, dest: &Path) -> Result<u64> {
    let src = current_save(route_dir, folder).ok_or_else(|| err("Dieses Szenario hat keine CurrentSave.bin"))?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let n = fs::copy(&src, dest)?;
    if md5_of(&src).is_file() {
        fs::copy(md5_of(&src), md5_of(dest))?;
    }
    Ok(n)
}

/// Copies the running save into `out_dir` as `<folder>_CurrentSave.bin`; an earlier export is kept (`_2`, `_3` ..).
/// Returns the file written and its length.
pub fn export_current_save(route_dir: &Path, folder: &str, out_dir: &Path) -> Result<(PathBuf, u64)> {
    let dest = crate::editor::free_path(out_dir, &format!("{folder}_CurrentSave"), ".bin", Some(".MD5"));
    let n = save_current_as(route_dir, folder, &dest)?;
    Ok((dest, n))
}

/// Keeps the running save `target` (inside `dir`) as the next free `CurrentSave.bin.bak`, `.bak1` .., with its `.MD5`.
/// Returns the backup made.
pub(crate) fn backup_save(dir: &Path, target: &Path) -> Result<Option<PathBuf>> {
    let free = (0..=50).map(|n| dir.join(if n == 0 { "CurrentSave.bin.bak".to_string() } else { format!("CurrentSave.bin.bak{n}") })).find(|p| !p.exists());
    crate::editor::backup_numbered(target)?;
    // the MD5 of the old save goes along, so the backup can be put back as a pair
    if let Some(b) = &free {
        if md5_of(target).is_file() {
            fs::copy(md5_of(target), md5_of(b))?;
        } else if md5_of(b).is_file() {
            fs::remove_file(md5_of(b))?;
        }
    }
    Ok(free)
}

/// Deletes `CurrentSave.bin` and its `.MD5`. Returns whether there was a file.
pub fn delete_current_save(route_dir: &Path, folder: &str) -> Result<bool> {
    let Some(p) = current_save(route_dir, folder) else { return Ok(false) };
    fs::remove_file(&p)?;
    if md5_of(&p).is_file() {
        fs::remove_file(md5_of(&p))?;
    }
    Ok(true)
}

/// Replaces `CurrentSave.bin` with `source` (and takes over `source`'s `.MD5` if it has one, otherwise no `.MD5`
/// is left; whether the game then accepts the file is not verified). The old save is kept as a numbered backup
/// ([`backup_save`]) and the new one is written through a temporary file, so there is always a complete save.
pub fn replace_current_save(route_dir: &Path, folder: &str, source: &Path) -> Result<()> {
    let dir = scenario_dir(route_dir, folder)?;
    if !source.is_file() {
        return Err(err("Quelldatei nicht gefunden"));
    }
    let target = dir.join("CurrentSave.bin");
    if target.is_file() && fs::canonicalize(source)? == fs::canonicalize(&target)? {
        return Err(err("Die gewählte Datei ist der laufende Spielstand selbst"));
    }
    // read first: nothing is touched if the source cannot be read
    let bytes = fs::read(source)?;
    let md5 = if md5_of(source).is_file() { Some(fs::read(md5_of(source))?) } else { None };
    if target.is_file() {
        backup_save(&dir, &target)?;
    }
    crate::editor::write_atomic(&target, &bytes)?;
    match md5 {
        Some(m) => crate::editor::write_atomic(&md5_of(&target), &m)?,
        None if md5_of(&target).is_file() => fs::remove_file(md5_of(&target))?,
        None => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_replace_delete() {
        let root = std::env::temp_dir().join("ts-tools-savefile-test");
        let _ = fs::remove_dir_all(&root);
        let sc = root.join("Scenarios").join("s1");
        fs::create_dir_all(&sc).unwrap();
        fs::write(sc.join("CurrentSave.bin"), b"A").unwrap();
        fs::write(sc.join("CurrentSave.bin.MD5"), [1u8; 16]).unwrap();
        assert!(current_save(&root, "s1").is_some());
        let copy = root.join("out").join("copy.bin");
        assert_eq!(save_current_as(&root, "s1", &copy).unwrap(), 1);
        assert!(root.join("out").join("copy.bin.MD5").is_file());
        let other = root.join("other.bin");
        fs::write(&other, b"BB").unwrap();
        replace_current_save(&root, "s1", &other).unwrap();
        assert_eq!(fs::read(sc.join("CurrentSave.bin")).unwrap(), b"BB");
        assert!(!sc.join("CurrentSave.bin.MD5").exists());
        // the replaced save is kept as a pair, and the save cannot replace itself
        assert_eq!(fs::read(sc.join("CurrentSave.bin.bak")).unwrap(), b"A");
        assert!(sc.join("CurrentSave.bin.bak.MD5").is_file());
        assert!(replace_current_save(&root, "s1", &sc.join("..").join("s1").join("CurrentSave.bin")).is_err());
        assert_eq!(fs::read(sc.join("CurrentSave.bin")).unwrap(), b"BB");
        // exports never overwrite each other; a leftover .MD5 blocks its name too
        let out = root.join("export");
        let (first, _) = export_current_save(&root, "s1", &out).unwrap();
        fs::write(out.join("s1_CurrentSave_2.bin.MD5"), b"stale").unwrap();
        let (second, _) = export_current_save(&root, "s1", &out).unwrap();
        assert_eq!(first, out.join("s1_CurrentSave.bin"));
        assert_eq!(second, out.join("s1_CurrentSave_3.bin"));
        assert!(!md5_of(&second).exists());
        assert!(delete_current_save(&root, "s1").unwrap());
        assert!(!delete_current_save(&root, "s1").unwrap());
        assert!(save_current_as(&root, "s1", &copy).is_err());
        assert!(replace_current_save(&root, "..", &other).is_err());
    }
}
