//! Helpers of the asset list: the file pattern (`*.bin;*.xml`, `?`, `*`, `=0` for empty files), the category derived from a
//! path, the vehicle picture next to a blueprint, and deleting selected loose files safely.
//!
//! * Pattern: terms separated by `;` or `,`, any of them matching is enough; a term is matched against the file name like
//!   [`crate::tools::wildcard_match`] (case-insensitive, `*` and `?`; a term without a wildcard matches when it is part of the
//!   name, so `.cost` finds every `.cost` file); the term `=0` matches files of length 0. Empty pattern = `*.bin`.
//! * Category from the path: the first known content folder below `Assets\<Provider>\<Product>` (or below
//!   `Content\Routes\<Route>`): `RailVehicles\<sub folder>`, `Scenery`, `Networks`, `Audio`, ... Empty when none is known.
//! * Deleting: only plain files inside the given root (at least `<Provider>\<Product>\<file>` deep), no `..`, no links,
//!   never anything inside an archive (rows are files on disk).
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::assets::{normalize, AssetIndex, Location};
use crate::route::BlueprintRef;
use crate::tools::wildcard_match;

/// The pattern of "Add to List".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilter {
    terms: Vec<String>,
}

impl Default for FileFilter {
    fn default() -> Self {
        FileFilter::parse("")
    }
}

impl FileFilter {
    pub fn parse(text: &str) -> FileFilter {
        let mut terms: Vec<String> = text.split([';', ',']).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        if terms.is_empty() {
            terms.push("*.bin".to_string());
        }
        FileFilter { terms }
    }

    /// Whether any term looks at the file length (so the caller only reads it when needed).
    pub fn needs_len(&self) -> bool {
        self.terms.iter().any(|t| t == "=0")
    }

    /// Whether a file called `name` with length `len` (`None` = not read) is wanted.
    pub fn matches(&self, name: &str, len: Option<u64>) -> bool {
        self.terms.iter().any(|t| if t == "=0" { len == Some(0) } else { wildcard_match(t, name) })
    }
}

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

const TOPS: [&str; 17] = [
    "RailVehicles",
    "Scenery",
    "Networks",
    "RailNetwork",
    "Audio",
    "Scenarios",
    "Environment",
    "Weather",
    "TimeOfDay",
    "InputMappers",
    "Lights",
    "Particles",
    "Scripts",
    "PreLoad",
    "RouteMarkers",
    "TemplateRoutes",
    "Textures",
];

/// Category of a file from its path (see the module docs). The file name itself is never looked at.
pub fn category_of_path(path: &str) -> String {
    let mut segs: Vec<&str> = path.split(is_sep).filter(|s| !s.is_empty()).collect();
    segs.pop(); // the file name
    let mut start = 0;
    if let Some(i) = segs.iter().position(|s| s.eq_ignore_ascii_case("Assets")) {
        start = (i + 3).min(segs.len()); // Assets, Provider, Product
    } else if let Some(i) = segs.iter().position(|s| s.eq_ignore_ascii_case("Content")) {
        start = i + 1;
        if segs.get(start).is_some_and(|s| s.eq_ignore_ascii_case("Routes")) {
            start = (start + 2).min(segs.len()); // Routes, <Route>
        }
    }
    for (k, seg) in segs.iter().enumerate().skip(start) {
        if let Some(top) = TOPS.iter().find(|t| t.eq_ignore_ascii_case(seg)) {
            if *top == "RailVehicles" {
                if let Some(sub) = segs.get(k + 1) {
                    return format!("RailVehicles\\{sub}");
                }
            }
            return (*top).to_string();
        }
    }
    String::new()
}

/// The picture of the vehicle behind a blueprint: `LocoInformation\image.png` in the blueprint's folder or in one of the
/// folders above it, up to and including the product folder. `assets` is the `Assets` folder, `bin` the blueprint.
pub fn vehicle_image(bin: &Path, assets: &Path) -> Option<PathBuf> {
    let rel = bin.strip_prefix(assets).ok()?;
    let depth = rel.components().count(); // Provider, Product, ..., file
    if depth < 3 {
        return None;
    }
    let mut dir = bin.parent()?;
    for _ in 0..depth - 2 {
        for name in ["image.png", "Image.png"] {
            let cand = dir.join("LocoInformation").join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
        dir = dir.parent()?;
    }
    None
}

/// Pictures larger than this are not shown.
const PICTURE_LIMIT: u64 = 16 << 20;

/// The folder a blueprint's picture is searched from (normalised, relative to `Assets`), `None` for a path without
/// provider, product and file or one with `..`. Blueprints of one folder share their picture.
pub fn picture_folder(bp: &BlueprintRef) -> Option<String> {
    let path = normalize(&bp.path());
    let segs: Vec<&str> = path.split('\\').collect();
    if segs.len() < 3 || segs.iter().any(|s| s.is_empty() || *s == "." || *s == "..") || segs.iter().any(|s| s.contains(':')) {
        return None;
    }
    Some(segs[..segs.len() - 1].join("\\"))
}

/// The picture of a blueprint folder ([`picture_folder`]) like [`vehicle_image`], also from `.ap` archives: the nearest
/// `LocoInformation\image.png` up to the product folder, a loose file before an archived one. Without an `index` only
/// loose files are found. Returns the file's bytes and where they are from.
pub fn vehicle_picture(index: Option<&AssetIndex>, assets: &Path, folder: &str) -> Option<(Vec<u8>, String)> {
    let mut segs: Vec<&str> = folder.split('\\').collect();
    while segs.len() >= 2 {
        let rel = format!("{}\\locoinformation\\image.png", segs.join("\\"));
        let loose = assets.join(rel.replace('\\', "/"));
        if let Ok(m) = std::fs::metadata(&loose) {
            if m.is_file() {
                if m.len() > PICTURE_LIMIT {
                    return None;
                }
                return Some((std::fs::read(&loose).ok()?, loose.display().to_string()));
            }
        }
        if let Some(Location::Archive { ap, entry }) = index.and_then(|i| i.locate(&rel)) {
            let source = format!("{} › {entry}", ap.display());
            return Some((archived_picture(&ap, &entry)?, source));
        }
        segs.pop();
    }
    None
}

/// Entry `entry` (normalised name) of the archive `ap`, found by its name in the central directory.
fn archived_picture(ap: &Path, entry: &str) -> Option<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(ap).ok()?).ok()?;
    let name = zip.file_names().filter_map(|n| n.ok()).find(|n| normalize(n) == entry)?.to_string();
    let file = zip.by_name(&name).ok()?;
    if file.size() > PICTURE_LIMIT {
        return None;
    }
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, PICTURE_LIMIT), &mut buf).ok()?;
    Some(buf)
}

/// Why a file is not deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// Not below the root, too shallow, or containing `..`.
    OutsideRoot,
    /// Missing, a folder or a link.
    NotAFile,
}

/// What a deletion would do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeletePlan {
    pub files: Vec<PathBuf>,
    pub rejected: Vec<(PathBuf, Reject)>,
}

fn check_one(root: &Path, file: &Path) -> std::result::Result<(), Reject> {
    if file.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err(Reject::OutsideRoot);
    }
    let rel = file.strip_prefix(root).map_err(|_| Reject::OutsideRoot)?;
    if rel.components().count() < 3 {
        return Err(Reject::OutsideRoot);
    }
    match fs::symlink_metadata(file) {
        Ok(m) if m.is_file() => Ok(()),
        _ => Err(Reject::NotAFile),
    }
}

/// Sorts `files` into those that may be deleted and those that may not (duplicates are dropped).
pub fn plan_delete(root: &Path, files: &[PathBuf]) -> DeletePlan {
    let mut plan = DeletePlan::default();
    for f in files {
        if plan.files.contains(f) || plan.rejected.iter().any(|(r, _)| r == f) {
            continue;
        }
        match check_one(root, f) {
            Ok(()) => plan.files.push(f.clone()),
            Err(r) => plan.rejected.push((f.clone(), r)),
        }
    }
    plan
}

/// Deletes the files of a plan (checked again right before each removal). One result per file.
pub fn delete_files(root: &Path, files: &[PathBuf]) -> Vec<(PathBuf, io::Result<()>)> {
    files
        .iter()
        .map(|f| {
            let r = match check_one(root, f) {
                Ok(()) => fs::remove_file(f),
                Err(_) => Err(io::Error::other("not a loose file inside the asset folder")),
            };
            (f.clone(), r)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_terms_wildcards_and_empty_files() {
        let f = FileFilter::parse("*.bin; *.xml");
        assert!(f.matches("a.BIN", None) && f.matches("b.xml", None) && !f.matches("c.txt", None));
        assert!(FileFilter::parse("").matches("x.bin", None));
        assert!(!FileFilter::default().matches("x.xml", None));
        let b = FileFilter::parse("*.bak*");
        assert!(b.matches("a.bak", None) && b.matches("a.bak12", None) && !b.matches("a.bin", None));
        assert!(FileFilter::parse(".cost,.tgt").matches("Foo.cost", None));
        assert!(FileFilter::parse("a?c.bin").matches("abc.bin", None) && !FileFilter::parse("a?c.bin").matches("abbc.bin", None));
        let z = FileFilter::parse("=0");
        assert!(z.needs_len() && !f.needs_len());
        assert!(z.matches("x.bin", Some(0)) && !z.matches("x.bin", Some(5)) && !z.matches("x.bin", None));
        assert!(FileFilter::parse("*.cost;=0").matches("x.zzz", Some(0)));
    }

    #[test]
    fn category_from_loose_and_archive_paths() {
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\RailVehicles\Engine\Loco.bin"), "RailVehicles\\Engine");
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\railvehicles\Wagon\Cars\x.bin"), "RailVehicles\\Wagon");
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\Scenery\Tree\t.bin"), "Scenery");
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\Audio\Sound\a.xml"), "Audio");
        assert_eq!(category_of_path(r"C:\RW\Content\Routes\0001\Networks\Road.bin"), "Networks");
        assert_eq!(category_of_path(r"C:\RW\Content\Routes\0001\Scenarios\S1\Scenario.bin"), "Scenarios");
        // provider/product names that look like folders do not count
        assert_eq!(category_of_path(r"C:\RW\Assets\Scenery\Audio\RailVehicles\Wagon\x.bin"), "RailVehicles\\Wagon");
        // inside an archive entry (no anchor)
        assert_eq!(category_of_path("Scenery/Tile/a.bin"), "Scenery");
        assert_eq!(category_of_path("RailVehicles/Engine/x.bin"), "RailVehicles\\Engine");
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\Unknown\x.bin"), "");
        assert_eq!(category_of_path("x.bin"), "");
        assert_eq!(category_of_path(r"C:\RW\Assets\Prov\Prod\Scenery"), "", "the last part is the file name");
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ts_afiles_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_the_vehicle_picture_up_the_folders() {
        let assets = tmp("img").join("Assets");
        let prod = assets.join("P").join("Q");
        fs::create_dir_all(prod.join("RailVehicles").join("Engine").join("LocoInformation")).unwrap();
        fs::create_dir_all(prod.join("RailVehicles").join("Engine").join("Sub")).unwrap();
        let bin = prod.join("RailVehicles").join("Engine").join("Sub").join("L.bin");
        fs::write(&bin, b"x").unwrap();
        assert_eq!(vehicle_image(&bin, &assets), None);
        let png = prod.join("RailVehicles").join("Engine").join("LocoInformation").join("image.png");
        fs::write(&png, b"x").unwrap();
        assert_eq!(vehicle_image(&bin, &assets), Some(png));
        // a picture above the product folder is not looked at
        fs::create_dir_all(assets.join("P").join("LocoInformation")).unwrap();
        fs::write(assets.join("P").join("LocoInformation").join("image.png"), b"x").unwrap();
        let other = assets.join("P").join("Z").join("a.bin");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, b"x").unwrap();
        assert_eq!(vehicle_image(&other, &assets), None);
        assert_eq!(vehicle_image(Path::new("C:\\elsewhere\\a.bin"), &assets), None);
        let _ = fs::remove_dir_all(assets.parent().unwrap());
    }

    #[test]
    fn the_picture_is_read_loose_or_from_an_archive_nearest_first() {
        let assets = tmp("pic").join("Assets");
        let prod = assets.join("P").join("Q");
        fs::create_dir_all(&prod).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(prod.join("a.ap")).unwrap());
        for (name, data) in [("RailVehicles/Engine/LocoInformation/Image.png", "near"), ("LocoInformation/image.png", "product")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            io::Write::write_all(&mut zip, data.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let index = AssetIndex::scan(&assets).unwrap();
        let bp = |id: &str| BlueprintRef { provider: "P".into(), product: "Q".into(), id: id.into() };
        let read = |index: Option<&AssetIndex>, id: &str| vehicle_picture(index, &assets, &picture_folder(&bp(id)).unwrap()).map(|(b, _)| String::from_utf8(b).unwrap());
        // the nearest folder wins; without an index archives are not seen
        assert_eq!(read(Some(&index), "RailVehicles\\Engine\\l.xml").as_deref(), Some("near"));
        assert_eq!(read(Some(&index), "RailVehicles\\Wagon\\w.xml").as_deref(), Some("product"));
        assert_eq!(read(None, "RailVehicles\\Engine\\l.xml"), None);
        // a loose file replaces the archived one of the same folder
        let dir = prod.join("RailVehicles").join("Engine").join("LocoInformation");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("image.png"), b"loose").unwrap();
        assert_eq!(read(Some(&index), "RailVehicles/Engine/l.xml").as_deref(), Some("loose"));
        assert_eq!(picture_folder(&bp("..\\..\\x.xml")), None);
        let _ = fs::remove_dir_all(assets.parent().unwrap());
    }

    #[test]
    fn delete_only_loose_files_inside_the_root() {
        let base = tmp("del");
        let assets = base.join("Assets");
        let d = assets.join("P").join("Q");
        fs::create_dir_all(d.join("sub")).unwrap();
        let (a, b) = (d.join("a.bak"), d.join("sub").join("b.bak1"));
        fs::write(&a, b"x").unwrap();
        fs::write(&b, b"x").unwrap();
        let outside = base.join("keep.bak");
        fs::write(&outside, b"x").unwrap();
        let shallow = assets.join("top.bak");
        fs::write(&shallow, b"x").unwrap();
        let dotdot = d.join("..").join("..").join("..").join("keep.bak");
        let folder = d.join("sub");
        let missing = d.join("gone.bak");
        let plan = plan_delete(&assets, &[a.clone(), b.clone(), a.clone(), outside.clone(), shallow.clone(), dotdot, folder, missing]);
        assert_eq!(plan.files, vec![a.clone(), b.clone()]);
        let why: Vec<Reject> = plan.rejected.iter().map(|r| r.1).collect();
        assert_eq!(why, vec![Reject::OutsideRoot, Reject::OutsideRoot, Reject::OutsideRoot, Reject::NotAFile, Reject::NotAFile]);
        let res = delete_files(&assets, &plan.files);
        assert!(res.iter().all(|r| r.1.is_ok()));
        assert!(!a.exists() && !b.exists() && outside.exists() && shallow.exists());
        // a second call (and an outside file) is refused, nothing else is touched
        assert!(delete_files(&assets, &[a, outside.clone()]).iter().all(|r| r.1.is_err()));
        assert!(outside.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
