//! The list of QD consists over all shown `PreLoad` folders, with "save list" and "load list".

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::*;
use ts_core::qd_batch::{self, GridLine};

#[derive(Clone, Default)]
pub(crate) struct QdGrid {
    lines: Arc<Vec<GridLine>>,
    /// Filled by the background read.
    result: Arc<Mutex<Option<Vec<GridLine>>>>,
    done: Arc<AtomicUsize>,
    total: usize,
}

impl App {
    /// Collapsible part of the QD window. Folders are those the folder search on the page shows.
    pub(crate) fn qd_grid_ui(&mut self, ui: &mut egui::Ui, g: &mut QdGrid) {
        egui::CollapsingHeader::new(tr("Gesamtliste über mehrere Ordner")).id_salt("qd_grid").show(ui, |ui| {
            if let Some(lines) = g.result.lock().ok().and_then(|mut r| r.take()) {
                g.lines = Arc::new(lines);
                g.total = 0;
            }
            let root = PathBuf::from(self.railworks.trim());
            let assets = root.join("Assets");
            let filter = self.cons.filter.to_lowercase();
            let folders: Vec<PathBuf> = self.cons.folders.iter().filter(|f| f.strip_prefix(&assets).unwrap_or(f).to_string_lossy().to_lowercase().contains(&filter)).cloned().collect();
            let file = PathBuf::from(self.out_dir.trim()).join("QD_Grid.tsv");
            ui.horizontal_wrapped(|ui| {
                let busy = g.total > 0;
                let read = tf("{} Ordner lesen", &[&folders.len()]);
                if ui.add_enabled(!busy && !folders.is_empty(), egui::Button::new(read)).on_hover_text(tr("Alle Ordner, die die Ordnersuche links gerade zeigt. Beim ersten Mal langsam.")).clicked() {
                    g.total = folders.len();
                    g.done.store(0, Ordering::Relaxed);
                    let (result, done, serz, ctx) = (g.result.clone(), g.done.clone(), root.join("serz64.exe"), ui.ctx().clone());
                    thread::spawn(move || {
                        let work = std::env::temp_dir().join("ts-tools-qd-grid");
                        let lines = qd_batch::grid_of(&folders, &serz, &work, &done);
                        if let Ok(mut r) = result.lock() {
                            *r = Some(lines);
                        }
                        ctx.request_repaint();
                    });
                }
                if ui.add_enabled(!g.lines.is_empty(), egui::Button::new(tr("Liste speichern"))).on_hover_text(file.display().to_string()).clicked() {
                    let _ = std::fs::create_dir_all(self.out_dir.trim());
                    self.status = match std::fs::write(&file, qd_batch::grid_to_text(&g.lines)) {
                        Ok(()) => tf("Gespeichert als {}", &[&file.display()]),
                        Err(e) => tf("Fehler: {}", &[&e]),
                    };
                }
                if ui.add_enabled(!busy && file.is_file(), egui::Button::new(tr("Liste laden"))).on_hover_text(file.display().to_string()).clicked() {
                    match std::fs::read_to_string(&file) {
                        Ok(text) => g.lines = Arc::new(qd_batch::grid_from_text(&text)),
                        Err(e) => self.status = tf("Fehler: {}", &[&e]),
                    }
                }
                if busy {
                    ui.spinner();
                    ui.label(RichText::new(format!("{}/{}", g.done.load(Ordering::Relaxed), g.total)).color(MUTED));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                }
            });
            if g.lines.is_empty() {
                return;
            }
            let lines = g.lines.clone();
            let height = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().id_salt("qd_grid_rows").max_height(200.0).show_rows(ui, height, lines.len(), |ui, range| {
                for l in &lines[range] {
                    let rel = l.folder.strip_prefix(&assets).unwrap_or(&l.folder).display().to_string();
                    let text = format!("{} · {} · {} · {} · {}", l.name, l.loco, l.vehicles, l.kind, rel);
                    if ui.selectable_label(false, text).on_hover_text(tr("Klick: diesen Ordner öffnen")).clicked() {
                        self.cons.selected = Some(l.folder.clone());
                        self.cons.files.clear();
                        self.load_consists();
                    }
                }
            });
        });
    }
}
