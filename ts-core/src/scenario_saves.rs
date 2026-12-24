//! Named copies of a scenario's `CurrentSave.bin`, kept in the scenario folder as `CurrentSave_<name>.bin` (with the
//! `.MD5` of the save next to it, if it has one). The game only knows `CurrentSave.bin`; a copy becomes the running
//! save by being copied over it, after the old one was kept as a numbered backup.
//!
//! Only loose scenarios. The names of the copies are this program's own: the game ignores such files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::{Error, Result};

const PREFIX: &str = "CurrentSave_";

fn err(m: &str) -> Error {
    Error::Io(io::Error::other(m.to_string()))
}

fn dir_of(route_dir: &Path, folder: &str) -> Result<PathBuf> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." || folder == "." {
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

/// The file name of a copy called `name`, or `None` when the name is empty, too long (over 60 characters), holds
/// characters Windows does not allow in file names or ends in a dot or space.
pub fn copy_file_name(name: &str) -> Option<String> {
    let name = name.trim();
    let bad = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(bad) || name.ends_with('.') {
        return None;
    }
    Some(format!("{PREFIX}{name}.bin"))
}

/// A saved copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCopy {
    /// The name given when it was saved.
    pub name: String,
    pub file: PathBuf,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
}

/// The copies of scenario `folder`, sorted by name (case-insensitive).
pub fn list_copies(route_dir: &Path, folder: &str) -> Vec<SaveCopy> {
    let Ok(dir) = dir_of(route_dir, folder) else { return Vec::new() };
    let mut out: Vec<SaveCopy> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file_name = e.file_name().to_string_lossy().into_owned();
            let lower = file_name.to_ascii_lowercase();
            if !lower.starts_with(&PREFIX.to_ascii_lowercase()) || !lower.ends_with(".bin") || file_name.len() <= PREFIX.len() + 4 {
                return None;
            }
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            let name = file_name[PREFIX.len()..file_name.len() - 4].to_string();
            Some(SaveCopy { name, file: e.path(), bytes: meta.len(), modified: meta.modified().ok() })
        })
        .collect();
    out.sort_by_key(|c| c.name.to_lowercase());
    out
}

/// Saves the running `CurrentSave.bin` as copy `name`. An existing copy of that name is only replaced with
/// `overwrite`, after it was kept as a numbered backup (`.bak`, `.bak1` ..). The copy is read back and compared.
pub fn save_copy(route_dir: &Path, folder: &str, name: &str, overwrite: bool) -> Result<PathBuf> {
    let dir = dir_of(route_dir, folder)?;
    let file_name = copy_file_name(name).ok_or_else(|| err("ungültiger Name"))?;
    let src = dir.join("CurrentSave.bin");
    if !src.is_file() {
        return Err(err("Dieses Szenario hat keine CurrentSave.bin"));
    }
    let target = dir.join(file_name);
    if target.exists() {
        if !overwrite {
            return Err(err("Unter diesem Namen gibt es schon eine Kopie"));
        }
        crate::editor::backup_numbered(&target)?;
    }
    fs::copy(&src, &target)?;
    if fs::read(&src)? != fs::read(&target)? {
        let _ = fs::remove_file(&target);
        return Err(err("Die Kopie stimmt nach dem Schreiben nicht mit dem Spielstand überein"));
    }
    let (m_src, m_dst) = (md5_of(&src), md5_of(&target));
    if m_src.is_file() {
        fs::copy(&m_src, &m_dst)?;
    } else if m_dst.is_file() {
        fs::remove_file(&m_dst)?;
    }
    Ok(target)
}

/// Makes copy `copy` (as listed by [`list_copies`]) the running save: the current `CurrentSave.bin` is kept as a numbered
/// backup first (`CurrentSave.bin.bak`, `.bak1` ..), then replaced, read back and compared. The `.MD5` follows the copy
/// (none is left when the copy has none; the game's reaction to that is not verified). Returns the backup made, if
/// there was a save.
pub fn restore_copy(route_dir: &Path, folder: &str, copy: &Path) -> Result<Option<PathBuf>> {
    let dir = dir_of(route_dir, folder)?;
    if !list_copies(route_dir, folder).iter().any(|c| c.file == copy) {
        return Err(err("Diese Kopie gehört nicht zum Szenario"));
    }
    let target = dir.join("CurrentSave.bin");
    let backup = if target.is_file() { crate::savefile::backup_save(&dir, &target)? } else { None };
    fs::copy(copy, &target)?;
    if fs::read(copy)? != fs::read(&target)? {
        return Err(err("CurrentSave.bin stimmt nach dem Schreiben nicht mit der Kopie überein"));
    }
    if md5_of(copy).is_file() {
        fs::copy(md5_of(copy), md5_of(&target))?;
    } else if md5_of(&target).is_file() {
        fs::remove_file(md5_of(&target))?;
    }
    Ok(backup)
}

/// Deletes copy `copy` (as listed by [`list_copies`]) and its `.MD5`.
pub fn delete_copy(route_dir: &Path, folder: &str, copy: &Path) -> Result<()> {
    if !list_copies(route_dir, folder).iter().any(|c| c.file == copy) {
        return Err(err("Diese Kopie gehört nicht zum Szenario"));
    }
    fs::remove_file(copy)?;
    if md5_of(copy).is_file() {
        fs::remove_file(md5_of(copy))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("ts-tools-saves-test-{tag}"));
        let _ = fs::remove_dir_all(&root);
        let sc = root.join("Scenarios").join("s1");
        fs::create_dir_all(&sc).unwrap();
        (root, sc)
    }

    #[test]
    fn names() {
        assert_eq!(copy_file_name("  vor Mureck "), Some("CurrentSave_vor Mureck.bin".to_string()));
        for bad in ["", "   ", "a/b", "a\\b", "a:b", "a?", "x.", &"n".repeat(61)] {
            assert_eq!(copy_file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn save_list_restore_delete() {
        let (root, sc) = setup("flow");
        assert!(save_copy(&root, "s1", "A", false).is_err(), "no running save yet");
        fs::write(sc.join("CurrentSave.bin"), b"ONE").unwrap();
        fs::write(sc.join("CurrentSave.bin.MD5"), [1u8; 16]).unwrap();
        let a = save_copy(&root, "s1", "Alpha", false).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"ONE");
        assert_eq!(fs::read(md5_of(&a)).unwrap(), vec![1u8; 16]);
        assert!(save_copy(&root, "s1", "Alpha", false).is_err(), "no silent overwrite");
        // the running save moves on
        fs::write(sc.join("CurrentSave.bin"), b"TWO").unwrap();
        fs::remove_file(sc.join("CurrentSave.bin.MD5")).unwrap();
        save_copy(&root, "s1", "Beta", false).unwrap();
        assert!(!md5_of(&sc.join("CurrentSave_Beta.bin")).exists());
        // overwriting keeps the old copy as .bak
        save_copy(&root, "s1", "Alpha", true).unwrap();
        assert_eq!(fs::read(sc.join("CurrentSave_Alpha.bin")).unwrap(), b"TWO");
        assert_eq!(fs::read(sc.join("CurrentSave_Alpha.bin.bak")).unwrap(), b"ONE");
        // .bak and the running save are no copies
        let names: Vec<String> = list_copies(&root, "s1").into_iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["Alpha", "Beta"]);
        // restore: backup first, then replace
        let list = list_copies(&root, "s1");
        let beta = list.iter().find(|c| c.name == "Beta").unwrap();
        fs::write(sc.join("CurrentSave.bin"), b"THREE").unwrap();
        let backup = restore_copy(&root, "s1", &beta.file).unwrap().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"THREE");
        assert_eq!(fs::read(sc.join("CurrentSave.bin")).unwrap(), b"TWO");
        // second restore: next free backup number, the first one stays
        restore_copy(&root, "s1", &beta.file).unwrap();
        assert_eq!(fs::read(sc.join("CurrentSave.bin.bak")).unwrap(), b"THREE");
        assert_eq!(fs::read(sc.join("CurrentSave.bin.bak1")).unwrap(), b"TWO");
        // restore without a running save: no backup
        fs::remove_file(sc.join("CurrentSave.bin")).unwrap();
        assert_eq!(restore_copy(&root, "s1", &beta.file).unwrap(), None);
        assert_eq!(fs::read(sc.join("CurrentSave.bin")).unwrap(), b"TWO");
        // delete
        let alpha = list.iter().find(|c| c.name == "Alpha").unwrap();
        delete_copy(&root, "s1", &alpha.file).unwrap();
        assert!(!alpha.file.exists() && !md5_of(&alpha.file).exists());
        assert!(delete_copy(&root, "s1", &sc.join("CurrentSave.bin")).is_err(), "only copies can be deleted");
        assert!(delete_copy(&root, "..", &alpha.file).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
