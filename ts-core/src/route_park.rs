//! Hiding routes from the game: the whole folder is moved from `Content\Routes` to `Content_Deactivated\Routes` and back.
//!
//! The only file system change is one `rename` per route. Nothing is copied, deleted, merged or overwritten: a rename
//! either moves the whole folder or leaves everything where it was.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::routes::{route_info, RouteInfo};

/// Folder next to `Content` that holds the hidden routes.
pub const PARKED_ROOT: &str = "Content_Deactivated";

pub fn active_dir(railworks: &Path) -> PathBuf {
    railworks.join("Content").join("Routes")
}

pub fn parked_dir(railworks: &Path) -> PathBuf {
    railworks.join(PARKED_ROOT).join("Routes")
}

/// Every hidden route. Unlike the active list it keeps folders whose properties cannot be read, so that nothing that was
/// moved ever disappears from view.
pub fn list_parked(railworks: &Path) -> Vec<RouteInfo> {
    let mut out: Vec<RouteInfo> = fs::read_dir(parked_dir(railworks))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let folder = e.file_name().to_string_lossy().into_owned();
            route_info(&e.path(), folder.clone()).unwrap_or_else(|| RouteInfo { folder, route_file: e.path().join("RouteProperties.xml"), names: Default::default() })
        })
        .collect();
    out.sort_by(|a, b| a.folder.cmp(&b.folder));
    out
}

/// Why a route was not moved. In every case both places are as they were.
#[derive(Debug)]
pub enum ParkError {
    /// Not the name of a single folder.
    BadName,
    /// The folder is not where it should be.
    Missing,
    /// Something of that name is already at the destination.
    TargetExists,
    Io(io::Error),
}

/// Moves one route out of the game (`hide`) or back into it.
pub fn move_route(railworks: &Path, folder: &str, hide: bool) -> Result<(), ParkError> {
    let mut parts = Path::new(folder).components();
    if !matches!((parts.next(), parts.next()), (Some(Component::Normal(n)), None) if n == folder) || folder.contains(['/', '\\', ':']) {
        return Err(ParkError::BadName);
    }
    let (from, to) = if hide { (active_dir(railworks), parked_dir(railworks)) } else { (parked_dir(railworks), active_dir(railworks)) };
    let (source, target) = (from.join(folder), to.join(folder));
    if !source.is_dir() {
        return Err(ParkError::Missing);
    }
    // anything at the destination, even an empty folder or a broken link, stops the move
    match fs::symlink_metadata(&target) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Err(ParkError::TargetExists),
        Err(e) => return Err(ParkError::Io(e)),
    }
    fs::create_dir_all(&to).map_err(ParkError::Io)?;
    // the program itself or a virus scanner may have one of the files open for a moment
    let mut tries = 0;
    loop {
        match fs::rename(&source, &target) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries < 4 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            done => return done.map_err(ParkError::Io),
        }
    }
}

/// Programs of the game that read the route folders.
const GAME: [&str; 3] = ["railworks.exe", "railworks64.exe", "railworksdx12_64.exe"];

/// Whether the game runs. An error means it could not be found out.
pub fn game_running() -> io::Result<bool> {
    if !cfg!(windows) {
        return Ok(false);
    }
    let mut cmd = std::process::Command::new("tasklist");
    cmd.args(["/FO", "CSV", "/NH"]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // no console window
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(io::Error::other("tasklist"));
    }
    Ok(is_game_in(&String::from_utf8_lossy(&out.stdout)))
}

fn is_game_in(tasklist: &str) -> bool {
    tasklist.lines().any(|l| l.split('"').nth(1).is_some_and(|name| GAME.contains(&name.to_ascii_lowercase().as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn setup(name: &str) -> PathBuf {
        let rw = std::env::temp_dir().join(format!("ts-park-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&rw);
        for r in ["r1", "r2"] {
            let d = active_dir(&rw).join(r).join("Scenarios").join("s1");
            fs::create_dir_all(&d).unwrap();
            fs::write(active_dir(&rw).join(r).join("RouteProperties.xml"), "<x/>").unwrap();
            fs::write(d.join("Scenario.bin"), [0u8, 1, 2, 255]).unwrap();
        }
        rw
    }

    fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        walkdir::WalkDir::new(dir)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| (e.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()))
            .collect()
    }

    #[test]
    fn hiding_and_showing_keeps_every_byte() {
        let rw = setup("round");
        let before = files(&active_dir(&rw).join("r1"));
        move_route(&rw, "r1", true).unwrap();
        assert!(!active_dir(&rw).join("r1").exists());
        assert_eq!(files(&parked_dir(&rw).join("r1")), before);
        assert_eq!(list_parked(&rw).iter().map(|r| r.folder.as_str()).collect::<Vec<_>>(), ["r1"]);
        move_route(&rw, "r1", false).unwrap();
        assert_eq!(files(&active_dir(&rw).join("r1")), before);
        assert!(list_parked(&rw).is_empty());
        fs::remove_dir_all(rw).unwrap();
    }

    #[test]
    fn nothing_is_ever_merged_or_overwritten() {
        let rw = setup("clash");
        let mine = files(&active_dir(&rw).join("r1"));
        // an empty folder of the same name is enough to refuse
        fs::create_dir_all(parked_dir(&rw).join("r1")).unwrap();
        assert!(matches!(move_route(&rw, "r1", true), Err(ParkError::TargetExists)));
        fs::write(parked_dir(&rw).join("r1").join("other"), "other").unwrap();
        assert!(matches!(move_route(&rw, "r1", true), Err(ParkError::TargetExists)));
        assert!(matches!(move_route(&rw, "r1", false), Err(ParkError::TargetExists)));
        assert_eq!(files(&active_dir(&rw).join("r1")), mine);
        assert_eq!(files(&parked_dir(&rw).join("r1")).len(), 1);
        fs::remove_dir_all(rw).unwrap();
    }

    #[test]
    fn only_a_plain_folder_name_is_accepted() {
        let rw = setup("names");
        for bad in ["", ".", "..", "r1/..", "../Routes", r"r1\Scenarios", "C:", "/r1", "r1/"] {
            assert!(matches!(move_route(&rw, bad, true), Err(ParkError::BadName)), "{bad:?}");
        }
        assert!(matches!(move_route(&rw, "r3", true), Err(ParkError::Missing)));
        assert_eq!(files(&active_dir(&rw)).len(), 4);
        fs::remove_dir_all(rw).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_route_in_use_stays_whole() {
        let rw = setup("open");
        let before = files(&active_dir(&rw));
        let held = fs::File::open(active_dir(&rw).join("r1").join("Scenarios").join("s1").join("Scenario.bin")).unwrap();
        assert!(matches!(move_route(&rw, "r1", true), Err(ParkError::Io(_))));
        drop(held);
        assert_eq!(files(&active_dir(&rw)), before);
        fs::remove_dir_all(rw).unwrap();
    }

    #[test]
    fn the_game_is_recognised_in_the_process_list() {
        assert!(is_game_in("\"explorer.exe\",\"1\"\r\n\"RailWorks64.exe\",\"2\",\"Console\"\r\n"));
        assert!(!is_game_in("\"RailWorks64.exe.bak\",\"2\"\r\n\"OpenTS-Tools.exe\",\"3\""));
    }
}
