//! Additional check after the main asset check: the geometry, audio and
//! texture files that the used blueprints themselves point to.
//!
//! Every used blueprint is located (loose or inside an `.ap`), converted to XML
//! with `serz64.exe` and read for `GeometryID`, `ProxyName` and `...TextureID`
//! style fields. The files those name are then looked up in the asset index.
//!
//! Which tags count is derived from sampled blueprints; it was not compared with any other tool's report.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::Reader;
use rayon::prelude::*;

use crate::assets::{normalize, Location};
use crate::content::convert;
use crate::error::Result;
use crate::route::{fix_serz_text, resolve_ref, BlueprintRef};
use crate::AssetIndex;

/// One kind of file (geometry, audio, textures): what is used and what is missing.
#[derive(Debug, Default)]
pub struct FileList {
    pub used: Vec<String>,
    pub missing: Vec<String>,
}

#[derive(Debug, Default)]
pub struct ExtraReport {
    pub geometry: FileList,
    pub audio: FileList,
    pub textures: FileList,
    /// Blueprints that could not be located or converted, so their files were not read.
    pub unreadable: Vec<String>,
}

#[derive(Default)]
struct Found {
    geometry: BTreeSet<String>,
    audio: BTreeSet<String>,
    textures: BTreeSet<String>,
}

/// Runs the additional check for the blueprints a route uses.
pub fn check_extras(
    blueprints: &[BlueprintRef],
    index: &AssetIndex,
    serz: &Path,
    work: &Path,
    cache: &Path,
) -> Result<ExtraReport> {
    let work = PathBuf::from(work.to_string_lossy().replace('/', "\\"));
    let serz = PathBuf::from(serz.to_string_lossy().replace('/', "\\"));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    fs::create_dir_all(cache)?;

    // 1) Locate the compiled file of every blueprint.
    let mut report = ExtraReport::default();
    let mut located: Vec<(String, Location)> = Vec::new();
    for b in blueprints {
        match locate_compiled(&b.path(), index) {
            Some(loc) => located.push((b.path(), loc)),
            None => report.unreadable.push(b.path()),
        }
    }

    // 2) Archived blueprints are extracted, one archive per task.
    let mut sources: Vec<(String, PathBuf, String)> = Vec::new();
    let mut by_archive: BTreeMap<PathBuf, Vec<(String, String)>> = BTreeMap::new();
    for (path, loc) in located {
        match loc {
            Location::Loose(file) => {
                let meta = fs::metadata(&file).ok();
                let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let mtime = mtime_nanos(meta.as_ref());
                let key = format!("loose|{}|{len}|{mtime}", file.display());
                sources.push((path, file, key));
            }
            Location::Archive { ap, entry } => by_archive.entry(ap).or_default().push((path, entry)),
        }
    }
    let archives: Vec<(PathBuf, Vec<(String, String)>)> = by_archive.into_iter().collect();
    let extracted: Vec<(Vec<(String, PathBuf, String)>, Vec<String>)> = archives
        .into_par_iter()
        .enumerate()
        .map(|(n, (ap, wanted))| extract_entries(&ap, wanted, &work, n))
        .collect();
    for (ok, failed) in extracted {
        sources.extend(ok);
        report.unreadable.extend(failed);
    }

    // 3) Convert to XML and read, in parallel.
    let results: Vec<std::result::Result<Found, String>> = sources
        .par_iter()
        .map(|(path, file, key)| {
            let xml = convert(&serz, file, key, cache).map_err(|_| path.clone())?;
            let text = fs::read_to_string(&xml).map_err(|_| path.clone())?;
            read_fields(&text).map_err(|_| path.clone())
        })
        .collect();
    let mut found = Found::default();
    for r in results {
        match r {
            Ok(f) => {
                found.geometry.extend(f.geometry);
                found.audio.extend(f.audio);
                found.textures.extend(f.textures);
            }
            Err(path) => report.unreadable.push(path),
        }
    }

    // 4) Exact lookup of the named files.
    report.geometry = check_files(&found.geometry, &["geopcdx"], index);
    report.audio = check_files(&found.audio, &["proxybin", "proxyxml"], index);
    report.textures = check_files(&found.textures, &["tgpcdx", "dds", "png", "tga"], index);
    report.unreadable.sort();
    report.unreadable.dedup();
    Ok(report)
}

/// The compiled spelling first (`.bin`, `.proxybin`), then the name as written.
fn locate_compiled(path: &str, index: &AssetIndex) -> Option<Location> {
    let lower = path.to_ascii_lowercase();
    let compiled = if lower.ends_with(".proxyxml") {
        Some(format!("{}.proxybin", &path[..path.len() - ".proxyxml".len()]))
    } else if lower.ends_with(".xml") {
        Some(format!("{}.bin", &path[..path.len() - ".xml".len()]))
    } else {
        None
    };
    compiled
        .and_then(|c| index.locate(&c))
        .or_else(|| index.locate(path))
}

fn mtime_nanos(meta: Option<&fs::Metadata>) -> u128 {
    meta.and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Extracts the wanted entries of one archive into `work`.
/// Returns `(path, extracted file, cache key)` and the paths that failed.
fn extract_entries(
    ap: &Path,
    wanted: Vec<(String, String)>,
    work: &Path,
    n: usize,
) -> (Vec<(String, PathBuf, String)>, Vec<String>) {
    let all_failed = |wanted: &[(String, String)]| wanted.iter().map(|(p, _)| p.clone()).collect();
    let Ok(file) = File::open(ap) else {
        return (Vec::new(), all_failed(&wanted));
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return (Vec::new(), all_failed(&wanted));
    };
    let mtime = mtime_nanos(fs::metadata(ap).ok().as_ref());

    // Names inside the archive are case-sensitive, our keys are not.
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index(i) {
            if let Ok(name) = entry.name() {
                by_key.insert(normalize(&name), i);
            }
        }
    }

    let mut ok = Vec::new();
    let mut failed = Vec::new();
    for (k, (path, entry_key)) in wanted.into_iter().enumerate() {
        let Some(&idx) = by_key.get(&entry_key) else {
            failed.push(path);
            continue;
        };
        let dest = work.join(format!("a{n:04}_{k:06}.bin"));
        let written = (|| -> std::io::Result<()> {
            let mut entry = zip.by_index(idx).map_err(std::io::Error::other)?;
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            fs::write(&dest, &buf)
        })();
        match written {
            Ok(()) => {
                let key = format!("ap|{}|{mtime}|{entry_key}", ap.display());
                ok.push((path, dest, key));
            }
            Err(_) => failed.push(path),
        }
    }
    (ok, failed)
}

/// Reads the geometry, audio and texture names out of one converted blueprint.
fn read_fields(xml: &str) -> Result<Found> {
    let mut reader = Reader::from_str(xml);
    let mut found = Found::default();
    let mut tag = String::new();
    let mut value = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                tag = e.local_name().as_ref().to_string();
                value.clear();
            }
            Event::Text(t) => value.push_str(&fix_serz_text(&t.into_inner())),
            Event::GeneralRef(r) => {
                if let Some(s) = resolve_ref(&r) {
                    value.push_str(&s);
                }
            }
            Event::End(_) => {
                let v = value.trim().to_string();
                if v.contains('\\') || v.contains('/') {
                    match classify_tag(&tag) {
                        Some(Kind::Geometry) => {
                            found.geometry.insert(v);
                        }
                        Some(Kind::Audio) => {
                            found.audio.insert(v);
                        }
                        Some(Kind::Texture) => {
                            found.textures.insert(v);
                        }
                        None => {}
                    }
                }
                tag.clear();
                value.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(found)
}

enum Kind {
    Geometry,
    Audio,
    Texture,
}

fn classify_tag(tag: &str) -> Option<Kind> {
    match tag {
        "GeometryID" | "CollisionGeometryID" | "InteriorGeometryID" | "InnerGeometryID"
        | "OuterGeometryID" => Some(Kind::Geometry),
        "ProxyName" => Some(Kind::Audio),
        t if t.ends_with("TextureID") || t == "ProjectedTexture" || t == "AnimTexture" => {
            Some(Kind::Texture)
        }
        _ => None,
    }
}

/// Maps the names to files (`extensions` are alternatives) and checks them.
fn check_files(names: &BTreeSet<String>, extensions: &[&str], index: &AssetIndex) -> FileList {
    let mut used = BTreeSet::new();
    let mut missing = BTreeSet::new();
    for name in names {
        let base = strip_lod(&name.replace('/', "\\"));
        used.insert(base.clone());
        if !extensions.iter().any(|ext| index.contains_exact(&format!("{base}.{ext}"))) {
            missing.insert(base);
        }
    }
    FileList {
        used: used.into_iter().collect(),
        missing: missing.into_iter().collect(),
    }
}

/// `Provider\Product\Folder\[00]name` -> `Provider\Product\Folder\name`
/// (the `[NN]` prefix is the level of detail, not part of the file name).
fn strip_lod(path: &str) -> String {
    match path.rsplit_once('\\') {
        Some((dir, file)) => format!("{dir}\\{}", strip_lod_prefix(file)),
        None => strip_lod_prefix(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_level_of_detail_prefix_only_on_the_file_name() {
        assert_eq!(strip_lod("DTG\\Pack\\Scenery\\[00]anim_excavator"), "DTG\\Pack\\Scenery\\anim_excavator");
        assert_eq!(strip_lod("A\\[1]x\\name"), "A\\[1]x\\name");
        assert_eq!(strip_lod("[00]a"), "a");
    }

    #[test]
    fn reads_geometry_audio_and_texture_fields() {
        let xml = r#"<Blueprint>
            <GeometryID>DTG\P\[00]thing</GeometryID>
            <CollisionGeometryID></CollisionGeometryID>
            <ProxyName>DTG\P\Audio\Amb</ProxyName>
            <BrowseImageTextureID>DTG\P\Icons\pic</BrowseImageTextureID>
            <Name>not a path</Name>
        </Blueprint>"#;
        let found = read_fields(xml).unwrap();
        assert_eq!(found.geometry.into_iter().collect::<Vec<_>>(), vec!["DTG\\P\\[00]thing"]);
        assert_eq!(found.audio.into_iter().collect::<Vec<_>>(), vec!["DTG\\P\\Audio\\Amb"]);
        assert_eq!(found.textures.into_iter().collect::<Vec<_>>(), vec!["DTG\\P\\Icons\\pic"]);
    }
}

fn strip_lod_prefix(file: &str) -> String {
    let b = file.as_bytes();
    if b.len() > 4 && b[0] == b'[' && b[3] == b']' && b[1].is_ascii_digit() && b[2].is_ascii_digit() {
        file[4..].to_string()
    } else {
        file.to_string()
    }
}
