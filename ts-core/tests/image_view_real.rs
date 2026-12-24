//! Opt-in (TS_RAILWORKS): decodes real .tga and vehicle .png files and checks the asset list helpers on the real Assets folder.
//! Read-only.
use std::path::Path;
use ts_core::asset_files::{category_of_path, vehicle_image};
use ts_core::image_view::{decode_png, decode_tga, Transform};

fn walk(dir: &Path, ext: &str, out: &mut Vec<std::path::PathBuf>, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= max {
            return;
        }
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out, max);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

#[test]
fn real_tga_and_png_files_decode() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let assets = rw.join("Assets");
    let (mut tgas, mut pngs) = (Vec::new(), Vec::new());
    walk(&assets, "tga", &mut tgas, 25);
    walk(&assets, "png", &mut pngs, 25);
    let mut ok = 0;
    for p in &tgas {
        let img = decode_tga(&std::fs::read(p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        assert_eq!(img.rgba.len(), img.w * img.h * 4);
        let t = Transform { grey: true, flip_h: true, flip_v: false, turns: 1 }.apply(&img);
        assert_eq!((t.w, t.h), (img.h, img.w));
        ok += 1;
    }
    for p in &pngs {
        let img = decode_png(&std::fs::read(p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        assert_eq!(img.rgba.len(), img.w * img.h * 4);
        ok += 1;
    }
    eprintln!("decoded {ok} real images ({} tga, {} png)", tgas.len(), pngs.len());
}

fn first_picture(dir: &Path) -> Option<std::path::PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if e.file_name().to_string_lossy().eq_ignore_ascii_case("LocoInformation") {
                if let Some(png) = ["image.png", "Image.png"].iter().map(|n| p.join(n)).find(|f| f.is_file()) {
                    return Some(png);
                }
            } else if let Some(f) = first_picture(&p) {
                return Some(f);
            }
        }
    }
    None
}

#[test]
fn real_vehicle_picture_is_found_next_to_a_blueprint() {
    let Some(rw) = ts_core::testenv::railworks() else { eprintln!("skipped: set TS_RAILWORKS"); return };
    let assets = rw.join("Assets");
    let Some(pic) = first_picture(&assets) else {
        eprintln!("skipped: no LocoInformation picture installed");
        return;
    };
    // a blueprint placed next to the LocoInformation folder finds exactly this picture
    let bin = pic.parent().unwrap().parent().unwrap().join("Some.bin");
    assert_eq!(vehicle_image(&bin, &assets).map(|p| p.to_string_lossy().to_lowercase()), Some(pic.to_string_lossy().to_lowercase()));
    // and the category of a path inside Assets is read below Provider\Product
    assert_eq!(category_of_path(&assets.join("P").join("Q").join("RailVehicles").join("Engine").join("x.bin").display().to_string()), "RailVehicles\\Engine");
}
