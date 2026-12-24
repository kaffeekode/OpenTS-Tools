//! "Kleine Werkzeuge" card on the tools page: report viewer + Excel + Print, `.ap` search / single file extraction,
//! Find MainContent.ap / Scenario.ap, Generate GUID, Set DCSV Precision, Route Thumbnail, Route Template,
//! Run RailWorks with a selected save. Logic: `ts_core::small_tools`.
//!
//! Layout and behaviour are our own; not verified in a real RailWorks run.

use super::*;
use crate::theme::*;
use std::sync::Mutex;
use ts_core::small_tools::{self as st, ApKind, Era, Location};

type Hits = Arc<Mutex<Option<Vec<(PathBuf, String, u64)>>>>;

pub(crate) struct SmallState {
    msg: String,
    ap_root: String,
    ap_needle: String,
    ap_hits: Vec<(PathBuf, String, u64)>,
    ap_pending: Hits,
    ap_dest: String,
    guids: String,
    dcsv: String,
    decimals: u32,
    dds: String,
    thumb_name: String,
    meta_name: String,
    preload: String,
    route_name: String,
    route_guid: String,
    loc: usize,
    era: usize,
    tpl_name: String,
    tpl_lon: String,
    tpl_lat: String,
    tpl_us: bool,
    tpl_dir: String,
    /// "Erweitert …" dialog of the route template: open flag and the 18 values.
    tpl_adv_open: bool,
    tpl_adv: [String; 18],
}

impl Default for SmallState {
    fn default() -> Self {
        Self {
            msg: String::new(),
            ap_root: String::new(),
            ap_needle: String::new(),
            ap_hits: Vec::new(),
            ap_pending: Default::default(),
            ap_dest: String::new(),
            guids: String::new(),
            dcsv: String::new(),
            decimals: 4,
            dds: String::new(),
            thumb_name: String::new(),
            meta_name: String::new(),
            preload: String::new(),
            route_name: String::new(),
            route_guid: String::new(),
            loc: 3,
            era: 0,
            tpl_name: String::new(),
            tpl_lon: String::new(),
            tpl_lat: String::new(),
            tpl_us: false,
            tpl_dir: String::new(),
            tpl_adv_open: false,
            tpl_adv: st::default_advanced(false),
        }
    }
}

const LOCATIONS: [(&str, Location); 6] = [
    ("Africa", Location::Africa),
    ("Asia", Location::Asia),
    ("Australia", Location::Australia),
    ("Europe", Location::Europe),
    ("North America", Location::NorthAmerica),
    ("South America", Location::SouthAmerica),
];
const ERAS: [(&str, Era); 3] = [("Modern", Era::Modern), ("Historic", Era::Historic), ("Heritage", Era::Heritage)];

fn field(ui: &mut egui::Ui, label: &str, text: &mut String, width: f32) {
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr(label));
        ui.add(egui::TextEdit::singleline(text).desired_width(width));
    });
}

/// A path field with "Wählen …": a folder (`None`) or a file with these extensions.
fn path_field(ui: &mut egui::Ui, label: &str, text: &mut String, extensions: Option<&[&str]>) {
    path_field_or(ui, label, text, extensions, "");
}

/// [`path_field`] whose hint names what is used while the field is empty.
fn path_field_or(ui: &mut egui::Ui, label: &str, text: &mut String, extensions: Option<&[&str]>, fallback: &str) {
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr(label));
        ui.add(egui::TextEdit::singleline(text).hint_text(fallback).desired_width(460.0));
        match extensions {
            None => crate::pick::folder(ui, text),
            Some(e) => crate::pick::file(ui, text, e),
        }
    });
}

impl App {
    /// The "Erweitert …" dialog of the route template: the 18 values of the advanced template (provider, product and
    /// blueprint id of the four skies, the weather and the terrain). Name, longitude, latitude and target folder
    /// come from the simple form, which stays as it is.
    fn template_advanced_dialog(ctx: &egui::Context, s: &mut SmallState, out: &std::path::Path) {
        if !s.tpl_adv_open {
            return;
        }
        use crate::i18n::tr;
        let mut open = true;
        let mut write = false;
        egui::Window::new(tr("Route Template erweitert"))
            .id(egui::Id::unique("tpl_adv_window"))
            .open(&mut open)
            .default_width(760.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(tr("Name, Längen- und Breitengrad und Zielordner stehen im Formular darüber.")).color(MUTED).size(12.0));
                egui::Grid::new("tpl_adv_grid").num_columns(4).spacing([10.0, 6.0]).show(ui, |ui| {
                    for h in ["", "Provider", "Product", "BlueprintID"] {
                        ui.label(RichText::new(h).color(MUTED).size(12.0));
                    }
                    ui.end_row();
                    for (i, part) in st::ADVANCED_PARTS.iter().enumerate() {
                        ui.label(tr(part));
                        for (j, w) in [130.0, 150.0, 300.0].iter().enumerate() {
                            ui.add(egui::TextEdit::singleline(&mut s.tpl_adv[i * 3 + j]).desired_width(*w));
                        }
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button(tr("EU-Standard")).clicked() {
                        s.tpl_adv = st::default_advanced(false);
                    }
                    if ui.button(tr("US-Standard")).clicked() {
                        s.tpl_adv = st::default_advanced(true);
                    }
                    if theme::primary_button(ui, &tr("Template erzeugen")).clicked() {
                        write = true;
                    }
                });
            });
        if write {
            let dir = if s.tpl_dir.trim().is_empty() { out.join("TemplateRoutes") } else { PathBuf::from(s.tpl_dir.trim()) };
            s.msg = match st::check_advanced(&s.tpl_adv)
                .and_then(|_| st::route_template_xml(&s.tpl_name, &s.tpl_lon, &s.tpl_lat, false, Some(&s.tpl_adv)))
                .and_then(|x| st::write_route_template(&dir, &s.tpl_name, &x))
            {
                Ok(p) => crate::i18n::tf("Template geschrieben: {}", &[&p.display()]),
                Err(e) => e.to_string(),
            };
        }
        s.tpl_adv_open = open;
    }

    /// Single hook of the tools page.
    pub(crate) fn small_tools_section(&mut self, ui: &mut egui::Ui) {
        let rw = PathBuf::from(self.railworks.trim());
        let out = PathBuf::from(self.out_dir.trim());
        let serz = rw.join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-small");
        if let Some(h) = self.small.ap_pending.lock().ok().and_then(|mut g| g.take()) {
            self.small.msg = crate::i18n::tf("{} Treffer", &[&h.len()]);
            self.small.ap_hits = h;
        }
        let mut routes: Vec<(String, String)> = self.routes.iter().map(|r| (r.display_name(&self.language).to_string(), r.folder.clone())).collect();
        routes.sort_by_key(|r| r.0.to_lowercase());
        let s = &mut self.small;
        theme::titled_card(ui, &crate::i18n::tr("Kleine Werkzeuge"), &crate::i18n::tr("Nicht gegen einen echten RailWorks-Lauf geprüft."), |ui| {
            if !s.msg.is_empty() {
                ui.label(RichText::new(&s.msg).color(MUTED));
            }
            if ui.button(crate::i18n::tr("Berichtsordner")).clicked() {
                let _ = std::fs::create_dir_all(&out);
                s.msg = st::open_default(&out).err().map(|e| e.to_string()).unwrap_or_default();
            }
            egui::CollapsingHeader::new(crate::i18n::tr(".ap suchen / einzelne Datei entpacken")).id_salt(".ap suchen / einzelne Datei entpacken").show(ui, |ui| {
                path_field(ui, "Ordner", &mut s.ap_root, None);
                if s.ap_root.is_empty() {
                    s.ap_root = rw.display().to_string();
                }
                ui.horizontal_wrapped(|ui| {
                    for (text, kind) in [("Alle .ap", ApKind::All), ("MainContent.ap", ApKind::MainContent), ("Scenario.ap", ApKind::Scenario)] {
                        if ui.button(crate::i18n::tf("Finde {}", &[&text])).clicked() {
                            let list = st::find_ap(std::path::Path::new(s.ap_root.trim()), kind);
                            s.ap_hits = list.iter().map(|p| (p.clone(), String::new(), std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))).collect();
                            s.msg = crate::i18n::tf("{} Dateien", &[&list.len()]);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Name enthält"));
                    ui.add(egui::TextEdit::singleline(&mut s.ap_needle).desired_width(200.0));
                    if ui.button(&crate::i18n::tr("In .ap suchen")).clicked() && !s.ap_needle.trim().is_empty() {
                        let (root, needle, slot) = (PathBuf::from(s.ap_root.trim()), s.ap_needle.trim().to_string(), s.ap_pending.clone());
                        s.msg = crate::i18n::tr("Suche läuft …");
                        thread::spawn(move || {
                            let hits = st::search_ap(&st::find_ap(&root, ApKind::All), &needle, 500);
                            if let Ok(mut g) = slot.lock() {
                                *g = Some(hits);
                            }
                        });
                    }
                });
                path_field_or(ui, "Zielordner", &mut s.ap_dest, None, &out.join("ap_extract").display().to_string());
                let dest = if s.ap_dest.trim().is_empty() { out.join("ap_extract") } else { PathBuf::from(s.ap_dest.trim()) };
                let mut extract: Option<(PathBuf, String)> = None;
                egui::ScrollArea::vertical().id_salt("small_ap").max_height(200.0).show(ui, |ui| {
                    for (ap, entry, size) in s.ap_hits.iter().take(500) {
                        ui.horizontal(|ui| {
                            if !entry.is_empty() && ui.small_button(&crate::i18n::tr("Entpacken")).clicked() {
                                extract = Some((ap.clone(), entry.clone()));
                            }
                            ui.label(format!("{}  {}  ({} B)", ap.display(), entry, size));
                        });
                    }
                });
                if let Some((ap, entry)) = extract {
                    s.msg = match st::extract_ap_entry(&ap, &entry, &dest) {
                        Ok(p) => crate::i18n::tf("Entpackt: {}", &[&p.display()]),
                        Err(e) => e.to_string(),
                    };
                }
            });
            egui::CollapsingHeader::new(crate::i18n::tr("GUID erzeugen")).id_salt("GUID erzeugen").show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Erzeugen")).clicked() {
                        s.guids = st::generate_guids(1, false, false).concat();
                    }
                    if !s.guids.is_empty() {
                        ui.add(egui::TextEdit::singleline(&mut s.guids).font(egui::TextStyle::Monospace).desired_width(330.0));
                    }
                });
            });
            egui::CollapsingHeader::new(crate::i18n::tr("DCSV-Genauigkeit setzen")).id_salt("DCSV-Genauigkeit setzen").show(ui, |ui| {
                path_field(ui, ".dcsv-Datei", &mut s.dcsv, Some(&["dcsv"]));
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Nachkommastellen"));
                    ui.add(egui::DragValue::new(&mut s.decimals).range(1..=8));
                    if ui.add_enabled(!s.dcsv.trim().is_empty(), egui::Button::new(crate::i18n::tr("Anwenden (mit Sicherung)"))).clicked() {
                        s.msg = match st::set_dcsv_precision(std::path::Path::new(s.dcsv.trim()), s.decimals, &serz, &work) {
                            Ok(n) => crate::i18n::tf("{} Zeilen gerundet, Sicherung angelegt", &[&n]),
                            Err(e) => e.to_string(),
                        };
                    }
                });
            });
            egui::CollapsingHeader::new(crate::i18n::tr("Vorschau- und Ladebild einer Strecke")).id_salt("Vorschau- und Ladebild einer Strecke").show(ui, |ui| {
                ui.label(RichText::new(crate::i18n::tr("Bild: 256*128, DXT1, 6 Mipmaps (.dds). Schreibt .TgPcDx und Metadata-.bin in den PreLoad-Ordner.")).color(MUTED).size(12.0));
                path_field(ui, ".dds-Datei", &mut s.dds, Some(&["dds"]));
                path_field(ui, "PreLoad-Ordner", &mut s.preload, None);
                field(ui, "Thumbnail-Name", &mut s.thumb_name, 220.0);
                field(ui, "Metadata-Name", &mut s.meta_name, 220.0);
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Strecke"));
                    let chosen = routes.iter().find(|(_, folder)| *folder == s.route_guid).map(|(name, _)| name.clone());
                    egui::ComboBox::from_id_salt("small_route").width(320.0).selected_text(chosen.unwrap_or_else(|| crate::i18n::tr("Wählen …"))).show_ui(ui, |ui| {
                        for (name, folder) in &routes {
                            if ui.selectable_label(*folder == s.route_guid, name).clicked() {
                                s.route_name = name.clone();
                                s.route_guid = folder.clone();
                            }
                        }
                    });
                });
                field(ui, "Streckenname", &mut s.route_name, 220.0);
                field(ui, "Strecken-GUID", &mut s.route_guid, 320.0);
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("small_loc").selected_text(LOCATIONS[s.loc].0).show_ui(ui, |ui| {
                        for (i, (n, _)) in LOCATIONS.iter().enumerate() {
                            ui.selectable_value(&mut s.loc, i, *n);
                        }
                    });
                    egui::ComboBox::from_id_salt("small_era").selected_text(ERAS[s.era].0).show_ui(ui, |ui| {
                        for (i, (n, _)) in ERAS.iter().enumerate() {
                            ui.selectable_value(&mut s.era, i, *n);
                        }
                    });
                    let ready = !s.dds.trim().is_empty() && !s.preload.trim().is_empty();
                    if ui.add_enabled(ready, egui::Button::new(crate::i18n::tr("Erzeugen"))).clicked() {
                        s.msg = match st::add_route_thumbnail(
                            std::path::Path::new(s.dds.trim()),
                            std::path::Path::new(s.preload.trim()),
                            s.thumb_name.trim(),
                            s.meta_name.trim(),
                            s.route_name.trim(),
                            s.route_guid.trim(),
                            LOCATIONS[s.loc].1,
                            ERAS[s.era].1,
                            &serz,
                            &work.join("thumb"),
                        ) {
                            Ok((a, b)) => crate::i18n::tf("Geschrieben: {} und {}", &[&a.display(), &b.display()]),
                            Err(e) => e.to_string(),
                        };
                    }
                });
            });
            egui::CollapsingHeader::new(crate::i18n::tr("Streckenvorlage")).id_salt("Streckenvorlage").show(ui, |ui| {
                field(ui, "Name", &mut s.tpl_name, 260.0);
                field(ui, "Längengrad", &mut s.tpl_lon, 120.0);
                field(ui, "Breitengrad", &mut s.tpl_lat, 120.0);
                ui.checkbox(&mut s.tpl_us, crate::i18n::tr("US (Wetter/Produkt)"));
                path_field_or(ui, "Zielordner", &mut s.tpl_dir, None, &out.join("TemplateRoutes").display().to_string());
                ui.horizontal(|ui| {
                    if ui.add_enabled(!(s.tpl_name.trim().is_empty() || s.tpl_lon.trim().is_empty() || s.tpl_lat.trim().is_empty()), egui::Button::new(crate::i18n::tr("Vorlage erzeugen"))).clicked() {
                        let dir = if s.tpl_dir.trim().is_empty() { out.join("TemplateRoutes") } else { PathBuf::from(s.tpl_dir.trim()) };
                        s.msg = match st::route_template_xml(&s.tpl_name, &s.tpl_lon, &s.tpl_lat, s.tpl_us, None)
                            .and_then(|x| st::write_route_template(&dir, &s.tpl_name, &x))
                        {
                            Ok(p) => crate::i18n::tf("Template geschrieben: {}", &[&p.display()]),
                            Err(e) => e.to_string(),
                        };
                    }
                    if ui.button(crate::i18n::tr("Erweitert …")).on_hover_text(crate::i18n::tr("Himmel, Wetter und Gelände des Templates selbst wählen.")).clicked() {
                        s.tpl_adv_open = true;
                    }
                });
            });
            Self::template_advanced_dialog(ui.ctx(), s, &out);
        });
    }
}
