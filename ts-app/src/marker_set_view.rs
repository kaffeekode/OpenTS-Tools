//! "Marker-Set erstellen": the marker file of the editor as `.dcsv` plus marker-set blueprint in a route's
//! `RouteMarkers` folder below `Assets`.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::{self, *};

#[derive(Clone)]
pub(crate) struct MarkerSetDlg {
    source: PathBuf,
    provider: String,
    product: String,
    name: String,
    line: bool,
    colour: [u8; 3],
    error: String,
}

impl MarkerSetDlg {
    pub(crate) fn new(source: PathBuf) -> Self {
        let name = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        Self { source, provider: String::new(), product: String::new(), name, line: false, colour: [0, 0, 0], error: String::new() }
    }
}

impl App {
    pub(crate) fn marker_set_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ed.marker_set.clone() else { return };
        let (mut create, mut cancel) = (false, false);
        let r = egui::Modal::new(egui::Id::unique("marker_set_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new(tr("Marker-Set erstellen")).size(16.0).strong());
            ui.label(RichText::new(tf("Schreibt <Name>.dcsv und <Name>.bin nach Assets\\Provider\\Product\\RouteMarkers. Quelle: {}", &[&d.source.display()])).color(MUTED).size(12.5));
            ui.add_space(8.0);
            egui::Grid::new("marker_set_grid").num_columns(2).show(ui, |ui| {
                for (label, value) in [("Provider", &mut d.provider), ("Product", &mut d.product), ("Name", &mut d.name)] {
                    ui.label(tr(label));
                    ui.add(egui::TextEdit::singleline(value).desired_width(280.0));
                    ui.end_row();
                }
            });
            ui.checkbox(&mut d.line, tr("Als Linie (Series Marker) zeichnen"));
            if d.line {
                ui.horizontal(|ui| {
                    ui.label(tr("Linienfarbe:"));
                    ui.color_edit_button_srgb(&mut d.colour);
                });
            }
            if !d.error.is_empty() {
                ui.label(RichText::new(&d.error).color(BAD));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                create = theme::primary_button(ui, &tr("Erstellen")).clicked();
                cancel = ui.button(tr("Abbrechen")).clicked();
            });
        });
        if create {
            let rw = PathBuf::from(self.railworks.trim());
            let work = std::env::temp_dir().join("ts-tools-markerset");
            let colour = d.line.then(|| [d.colour[0] as f32 / 255.0, d.colour[1] as f32 / 255.0, d.colour[2] as f32 / 255.0, 0.0]);
            let result = ts_core::markers::read_markers(&d.source).and_then(|rows| {
                ts_core::markers::write_marker_set(&rw.join("Assets"), d.provider.trim(), d.product.trim(), d.name.trim(), &rows, colour, &rw.join("serz64.exe"), &work)
            });
            match result {
                Ok(path) => {
                    self.ed.message = tf("Gespeichert als {}", &[&path.display()]);
                    self.ed.marker_set = None;
                    return;
                }
                Err(e) => d.error = tf("Fehler: {}", &[&e]),
            }
        }
        self.ed.marker_set = (!cancel && !r.should_close()).then_some(d);
    }
}
