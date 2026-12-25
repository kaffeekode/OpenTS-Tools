//! Preview pictures of vehicles (`LocoInformation\image.png`, loose or in an `.ap`): read, decoded and shrunk in a
//! background thread, one at a time, so that arrowing through a list starts no pile of threads; the textures are kept
//! per blueprint folder, "no picture" included. The cache is dropped when the asset index or the `Assets` folder changes.

use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Weak};
use ts_core::asset_files::{picture_folder, vehicle_picture};
use ts_core::image_view::{self, Image};
use ts_core::route::BlueprintRef;
use ts_core::AssetIndex;

/// Textures are shrunk (by a whole factor) until they fit into this.
const MAX_W: usize = 640;
const MAX_H: usize = 360;
/// Cached folders before the cache starts over.
const MAX_CACHED: usize = 128;
/// The same two limits for the small pictures in the vehicle tiles: many more of them are on screen at once.
const THUMB: (usize, usize) = (320, 180);
const MAX_THUMBS: usize = 512;

pub(crate) struct Picture {
    pub tex: egui::TextureHandle,
    /// The file or archive entry it was read from.
    pub source: String,
}

type Loaded = Option<Arc<Picture>>;

#[derive(Default)]
pub(crate) struct Pictures {
    /// What the cache was filled from. The `Weak` keeps the address of a dropped index from being reused.
    index: Weak<AssetIndex>,
    assets: PathBuf,
    cache: HashMap<String, Loaded>,
    busy: Option<(String, Receiver<Loaded>)>,
    thumbs: bool,
}

impl Pictures {
    pub(crate) fn thumbnails() -> Self {
        Pictures { thumbs: true, ..Default::default() }
    }

    /// The picture of `bp`; `None` while it is being read and when there is none. Never blocks.
    pub(crate) fn get(&mut self, ctx: &egui::Context, index: Option<&Arc<AssetIndex>>, assets: &Path, bp: &BlueprintRef) -> Option<Arc<Picture>> {
        self.lookup(ctx, index, assets, bp).flatten()
    }

    /// Like [`Self::get`], but tells the two apart: `None` while it is being read, `Some(None)` when there is none.
    pub(crate) fn lookup(&mut self, ctx: &egui::Context, index: Option<&Arc<AssetIndex>>, assets: &Path, bp: &BlueprintRef) -> Option<Option<Arc<Picture>>> {
        let now = index.map(Arc::downgrade).unwrap_or_default();
        if !now.ptr_eq(&self.index) || self.assets != assets {
            *self = Pictures { index: now, assets: assets.to_path_buf(), thumbs: self.thumbs, ..Default::default() };
        }
        if let Some((key, rx)) = &self.busy {
            let done = match rx.try_recv() {
                Ok(p) => Some(p),
                // the thread died: as good as no picture
                Err(TryRecvError::Disconnected) => Some(None),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(p) = done {
                if self.cache.len() >= if self.thumbs { MAX_THUMBS } else { MAX_CACHED } {
                    self.cache.clear();
                }
                self.cache.insert(key.clone(), p);
                self.busy = None;
            }
        }
        let Some(folder) = picture_folder(bp) else { return Some(None) };
        if let Some(p) = self.cache.get(&folder) {
            return Some(p.clone());
        }
        if self.busy.is_none() {
            let (tx, rx) = channel();
            let (ctx, index, assets, key) = (ctx.clone(), index.cloned(), self.assets.clone(), folder.clone());
            let max = if self.thumbs { THUMB } else { (MAX_W, MAX_H) };
            let spawned = std::thread::Builder::new().name("vehicle-picture".into()).spawn(move || {
                let _ = tx.send(load(&ctx, index.as_deref(), &assets, &key, max));
                ctx.request_repaint();
            });
            if spawned.is_ok() {
                self.busy = Some((folder, rx));
            }
        }
        None
    }
}

fn load(ctx: &egui::Context, index: Option<&AssetIndex>, assets: &Path, folder: &str, max: (usize, usize)) -> Loaded {
    let (bytes, source) = vehicle_picture(index, assets, folder)?;
    let img = shrink(image_view::decode_png(&bytes).ok()?, max.0, max.1);
    let tex = crate::image_viewer::texture_of(ctx, "vehicle_picture", &img).ok()?;
    Some(Arc::new(Picture { tex, source }))
}

/// Averages blocks of `f`×`f` pixels, with the smallest `f` that brings the image into `max_w`×`max_h`.
fn shrink(img: Image, max_w: usize, max_h: usize) -> Image {
    let f = img.w.div_ceil(max_w).max(img.h.div_ceil(max_h));
    if f <= 1 {
        return img;
    }
    let (w, h) = ((img.w / f).max(1), (img.h / f).max(1));
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut n) = ([0usize; 4], 0usize);
            for sy in y * f..((y + 1) * f).min(img.h) {
                for sx in x * f..((x + 1) * f).min(img.w) {
                    let p = &img.rgba[(sy * img.w + sx) * 4..][..4];
                    sum.iter_mut().zip(p).for_each(|(s, v)| *s += *v as usize);
                    n += 1;
                }
            }
            rgba.extend(sum.map(|s| (s / n.max(1)) as u8));
        }
    }
    Image { w, h, rgba }
}

/// `view_settings.txt` next to the program.
fn settings_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default().join("view_settings.txt")
}

/// Pictures in the vehicle tiles: on unless switched off.
pub(crate) fn tile_pictures_setting() -> bool {
    setting("tile_pictures").as_deref() != Some("0")
}

pub(crate) fn save_tile_pictures_setting(on: bool) -> std::io::Result<()> {
    save_setting("tile_pictures", &u8::from(on).to_string())
}

/// Size of the whole interface (egui zoom factor): 1.0 unless chosen otherwise.
pub(crate) fn ui_scale_setting() -> f32 {
    setting("ui_scale").and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map_or(1.0, |v| v.clamp(0.5, 3.0))
}

pub(crate) fn save_ui_scale_setting(scale: f32) -> std::io::Result<()> {
    save_setting("ui_scale", &format!("{scale:.2}"))
}

pub(crate) fn setting(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(settings_path()).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=').map(str::to_string))
}

/// Replaces one `key=value` line and keeps the others.
pub(crate) fn save_setting(key: &str, value: &str) -> std::io::Result<()> {
    let old = std::fs::read_to_string(settings_path()).unwrap_or_default();
    std::fs::write(settings_path(), with_setting(&old, key, value))
}

fn with_setting(old: &str, key: &str, value: &str) -> String {
    let mut out: String = old.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).map(|l| format!("{l}\n")).collect();
    out.push_str(&format!("{key}={value}\n"));
    out
}

/// `size` scaled down (never up) to fit into `max`, keeping its shape.
pub(crate) fn fit(size: egui::Vec2, max: egui::Vec2) -> egui::Vec2 {
    size * (max.x / size.x).min(max.y / size.y).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_setting_keeps_the_others() {
        assert_eq!(with_setting("tile_pictures=0\nui_scale=1.00\n", "ui_scale", "1.30"), "tile_pictures=0\nui_scale=1.30\n");
    }

    #[test]
    fn large_pictures_are_shrunk_by_averaging() {
        let img = Image { w: 4, h: 2, rgba: [[0u8, 0, 0, 255], [100, 0, 0, 255]].repeat(4).concat() };
        let s = shrink(img, 2, 2);
        assert_eq!((s.w, s.h, &s.rgba[..4]), (2, 1, &[50u8, 0, 0, 255][..]));
        let same = shrink(Image { w: 2, h: 1, rgba: vec![7; 8] }, 640, 360);
        assert_eq!((same.w, same.h), (2, 1));
    }

    #[test]
    fn pictures_fit_without_growing() {
        assert_eq!(fit(egui::vec2(400.0, 200.0), egui::vec2(200.0, 200.0)), egui::vec2(200.0, 100.0));
        assert_eq!(fit(egui::vec2(100.0, 50.0), egui::vec2(200.0, 200.0)), egui::vec2(100.0, 50.0));
    }
}
