//! External image programs (settings "Bildbetrachter" and "Bildprogramm") and opening a converted `.dds` with them.
//!
//! The two paths live in `image_programs.txt` next to the program (`viewer=...` and `editor=...`, one per line).
//! Nothing starts by itself: [`launch`] runs the program with the file as its only argument (no shell, no further
//! arguments), and [`check`] says why a start is not possible so that the button can be disabled with a reason.
use std::path::{Path, PathBuf};
use std::process::Command;

pub const FILE: &str = "image_programs.txt";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageApps {
    /// Program for looking at the picture.
    pub viewer: String,
    /// Program for painting on it.
    pub editor: String,
}

/// Which of the two programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Viewer,
    Editor,
}

impl ImageApps {
    pub fn program(&self, which: Which) -> &str {
        match which {
            Which::Viewer => &self.viewer,
            Which::Editor => &self.editor,
        }
    }
}

/// Why a program cannot be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The setting is empty.
    NoProgram,
    /// The configured path is not an existing file.
    ProgramMissing,
    /// The picture to open does not exist yet.
    NoFile,
}

fn clean(v: &str) -> String {
    v.trim().trim_matches('"').trim().to_string()
}

pub fn parse(text: &str) -> ImageApps {
    let mut a = ImageApps::default();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "viewer" => a.viewer = clean(v),
                "editor" => a.editor = clean(v),
                _ => {}
            }
        }
    }
    a
}

pub fn format(a: &ImageApps) -> String {
    let one_line = |s: &str| s.replace(['\r', '\n'], " ");
    format!("viewer={}\neditor={}\n", one_line(&clean(&a.viewer)), one_line(&clean(&a.editor)))
}

/// The `.dds` to hand to the program: the opened file itself when it is a `.dds`, otherwise the converted
/// `<name>.dds` in the output folder.
pub fn external_target(opened: &str, out_dir: &Path) -> PathBuf {
    let p = Path::new(opened.trim());
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dds")) {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    out_dir.join(format!("{stem}.dds"))
}

/// `Ok` when `program` can be started with `file`.
pub fn check(program: &str, file: &Path) -> Result<(), Block> {
    let program = clean(program);
    if program.is_empty() {
        return Err(Block::NoProgram);
    }
    if !Path::new(&program).is_file() {
        return Err(Block::ProgramMissing);
    }
    if !file.is_file() {
        return Err(Block::NoFile);
    }
    Ok(())
}

/// Starts `program` with `file` as the only argument. Does not wait for it.
pub fn launch(program: &str, file: &Path) -> Result<(), String> {
    check(program, file).map_err(|b| format!("{b:?}"))?;
    Command::new(clean(program)).arg(file).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_clean_values() {
        let a = ImageApps { viewer: "C:\\a b\\v.exe".into(), editor: "\"C:\\p.exe\"".into() };
        let b = parse(&format(&a));
        assert_eq!(b.viewer, "C:\\a b\\v.exe");
        assert_eq!(b.editor, "C:\\p.exe");
        assert_eq!(parse("viewer=C:\\x=y.exe\nfoo=1\n").viewer, "C:\\x=y.exe");
        assert_eq!(parse(""), ImageApps::default());
        assert_eq!(format(&ImageApps { viewer: "a\nb".into(), editor: String::new() }), "viewer=a\nb\neditor=\n".replace("a\nb", "a b"));
    }

    #[test]
    fn target_is_the_dds_itself_or_the_converted_one() {
        let out = Path::new("out");
        assert_eq!(external_target("C:\\t\\Foo.dds", out), PathBuf::from("C:\\t\\Foo.dds"));
        assert_eq!(external_target(" C:\\t\\Foo.TgPcDx ", out), Path::new("out").join("Foo.dds"));
    }

    #[test]
    fn check_names_the_reason() {
        let dir = std::env::temp_dir().join(format!("ts_imgapps_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prog = dir.join("p.exe");
        let pic = dir.join("a.dds");
        assert_eq!(check("", &pic), Err(Block::NoProgram));
        assert_eq!(check("  ", &pic), Err(Block::NoProgram));
        assert_eq!(check(prog.to_str().unwrap(), &pic), Err(Block::ProgramMissing));
        std::fs::write(&prog, b"x").unwrap();
        assert_eq!(check(prog.to_str().unwrap(), &pic), Err(Block::NoFile));
        std::fs::write(&pic, b"x").unwrap();
        assert_eq!(check(&format!("\"{}\"", prog.display()), &pic), Ok(()));
        assert!(launch("", &pic).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
