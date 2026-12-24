//! The picture viewer inside the editor's preview card (greyscale, flip, rotate, zoom, pan) and the settings card for the
//! two external image programs. The pixel work lives in `ts_core::image_view`; this file only draws and keeps the state.
//! Not looked at on screen yet (no UI run): layout and mouse handling are untested.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::{self, *};
use eframe::egui::{Color32, Sense, Vec2};
use ts_core::image_apps::{self, Block, ImageApps};
use ts_core::image_view::{self, Image, Transform};

/// Largest side the viewer hands to the graphics card.
const MAX_SIDE: usize = 8192;
const VIEW_H: f32 = 380.0;

pub(crate) struct Viewer {
    name: String,
    base: Image,
    tf: Transform,
    /// The transform the texture was made with.
    shown: Transform,
    tex: egui::TextureHandle,
    zoom: f32,
    pan: Vec2,
    /// Fit to the view (the state after opening, a rotation and a double click).
    fit: bool,
}

/// Texture of an image (shared with the asset list's vehicle picture).
pub(crate) fn texture_of(ctx: &egui::Context, name: &str, img: &Image) -> Result<egui::TextureHandle, String> {
    if img.w > MAX_SIDE || img.h > MAX_SIDE {
        return Err(tf("Bild zu groß ({} × {} Pixel)", &[&img.w, &img.h]));
    }
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba);
    Ok(ctx.load_texture(name, ci, egui::TextureOptions::LINEAR))
}

impl Viewer {
    pub(crate) fn new(ctx: &egui::Context, name: String, base: Image) -> Result<Viewer, String> {
        let tex = texture_of(ctx, "preview", &base)?;
        Ok(Viewer { name, base, tf: Transform::default(), shown: Transform::default(), tex, zoom: 1.0, pan: Vec2::ZERO, fit: true })
    }

    pub(crate) fn size(&self) -> (usize, usize) {
        (self.base.w, self.base.h)
    }

    /// Draws the controls and the picture. Returns `true` when "Schließen" was clicked.
    fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&self.name).monospace().size(12.0).color(MUTED));
            if ui.small_button(tr("Schließen")).clicked() {
                close = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(&mut self.tf.grey, tr("Graustufen"));
            ui.toggle_value(&mut self.tf.flip_h, tr("Horizontal spiegeln"));
            ui.toggle_value(&mut self.tf.flip_v, tr("Vertikal spiegeln"));
            if ui.button(tr("90° drehen")).clicked() {
                self.tf.rotate();
                self.fit = true;
            }
            if ui.button(tr("Einpassen")).clicked() {
                self.fit = true;
            }
            ui.label(RichText::new(format!("{} %", (self.zoom * 100.0).round())).color(MUTED).size(12.5));
        });
        if self.tf != self.shown {
            let img = self.tf.apply(&self.base);
            if let Ok(tex) = texture_of(ui.ctx(), "preview", &img) {
                self.tex = tex;
                self.shown = self.tf;
            }
        }
        let (w, h) = (ui.available_width().min(760.0).max(200.0), VIEW_H);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
        let resp = resp.on_hover_text(tr("Mausrad: Zoom · Ziehen: Verschieben · Doppelklick: Einpassen")).on_hover_cursor(egui::CursorIcon::Grab);
        let img = self.tex.resolution_vec2();
        let view = (rect.width(), rect.height());
        if resp.double_clicked() {
            self.fit = true;
        }
        if self.fit {
            self.zoom = image_view::fit_zoom((img.x, img.y), view);
            self.pan = Vec2::ZERO;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
                let c = ui.input(|i| i.pointer.hover_pos()).map(|p| p - rect.center()).unwrap_or(Vec2::ZERO);
                let (z, p) = image_view::zoom_at(self.zoom, (self.pan.x, self.pan.y), (c.x, c.y), (scroll * 0.0015).exp());
                self.zoom = z;
                self.pan = Vec2::new(p.0, p.1);
                self.fit = false;
            }
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
            self.fit = false;
        }
        let p = image_view::clamp_pan((self.pan.x, self.pan.y), (img.x, img.y), self.zoom, view);
        self.pan = Vec2::new(p.0, p.1);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, Color32::from_gray(22));
        let image_rect = egui::Rect::from_center_size(rect.center() + self.pan, img * self.zoom);
        painter.image(self.tex.id(), image_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        close
    }
}

/// State of the viewer and of the two external programs.
pub(crate) struct ImageUi {
    pub viewer: Option<Viewer>,
    pub apps: ImageApps,
}

fn settings_file() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default().join(image_apps::FILE)
}

impl Default for ImageUi {
    fn default() -> Self {
        ImageUi { viewer: None, apps: std::fs::read_to_string(settings_file()).map(|t| image_apps::parse(&t)).unwrap_or_default() }
    }
}

/// Why a program cannot be started, as a text for the disabled button.
pub(crate) fn block_text(b: Block, file: &std::path::Path) -> String {
    match b {
        Block::NoProgram => tr("Erst in den Einstellungen ein Programm eintragen."),
        Block::ProgramMissing => tr("Das in den Einstellungen eingetragene Programm gibt es nicht."),
        Block::NoFile => tf("Die Datei {} gibt es noch nicht. Erst .TgPcDx → .dds umwandeln.", &[&file.display()]),
    }
}

impl App {
    /// Loads a picture (`.TgPcDx`, `.dds`, `.tga`, `.png`) into the viewer.
    pub(crate) fn open_image(&mut self, ctx: &egui::Context, path: &std::path::Path, serz: &std::path::Path, work: &std::path::Path) {
        let loaded = image_view::load_image(path, serz, work).map_err(|e| e.to_string()).and_then(|img| Viewer::new(ctx, path.display().to_string(), img));
        match loaded {
            Ok(v) => {
                let (w, h) = v.size();
                self.ed.message = tf("{} × {} Pixel", &[&w, &h]);
                self.imgui.viewer = Some(v);
            }
            Err(e) => self.ed.message = tf("Fehler: {}", &[&e]),
        }
    }

    /// The preview card of the editor (only while a picture is open).
    pub(crate) fn preview_card(&mut self, ui: &mut egui::Ui) {
        let Some(v) = &mut self.imgui.viewer else { return };
        ui.add_space(8.0);
        let close = theme::card(ui, |ui| v.show(ui));
        if close {
            self.imgui.viewer = None;
        }
    }

    /// Settings: the two external image programs. They only start after a click in the converter area of the editor.
    pub(crate) fn image_apps_card(&mut self, ui: &mut egui::Ui) {
        theme::titled_card(ui, &tr("Bildprogramme"), &tr("Zum Öffnen der umgewandelten .dds im Editor. Nichts startet von selbst."), |ui| {
            let mut changed = false;
            for (label, hint, field) in [
                (tr("Bildbetrachter"), tr("Pfad der .exe zum Ansehen"), &mut self.imgui.apps.viewer),
                (tr("Bildprogramm"), tr("Pfad der .exe zum Bearbeiten"), &mut self.imgui.apps.editor),
            ] {
                ui.label(RichText::new(label).strong().size(13.0));
                changed |= ui.add(egui::TextEdit::singleline(field).hint_text(hint).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8))).changed();
            }
            if changed {
                if let Err(e) = std::fs::write(settings_file(), image_apps::format(&self.imgui.apps)) {
                    self.status = tf("Speichern fehlgeschlagen: {}", &[&e]);
                }
            }
        });
    }
}
