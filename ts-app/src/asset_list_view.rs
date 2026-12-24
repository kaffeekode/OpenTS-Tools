//! "Build List of Assets" page (Asset Editor): folder + options, "Add to List", filter/find, a
//! multi-select table (Provider / Product / Path / Name / In Scene / Category / Blueprint) and menu-like button groups that run
//! the existing `ts-core` asset modules on the selected rows (Edit Rolling Stock, Edit Assets, Check Assets).
//!
//! Behaviour not verified against a real RailWorks run: layout and button grouping are our own. The actions call
//! the ts-core modules unchanged (their own verification status applies, see their module docs). All file work runs in one
//! background thread at a time; every action works on the `.bin` files of the selected rows and keeps a `.bak`.

use super::*;
use crate::theme::*;
use eframe::egui::{Align2, FontId, Margin, Sense, Stroke, Vec2};
use std::path::Path;
use ts_core::asset_edit;
use ts_core::asset_files::{self, FileFilter};
use ts_core::asset_tools;
use ts_core::asset_list::{self, AssetRow, ChildEntry, ScanOptions, Selection};

const ROW_H: f32 = 22.0;
const COLS: [(&str, f32); 7] = [("Provider", 110.0), ("Product", 130.0), ("Path", 330.0), ("Name", 240.0), ("In Scene", 70.0), ("Category", 100.0), ("Blueprint", 130.0)];

enum Msg {
    Rows(Vec<AssetRow>, String),
    Status(String),
    Children(Vec<(PathBuf, String, Vec<ChildEntry>)>),
    Zero(Vec<PathBuf>),
    Where(String),
}

pub(crate) struct AssetListState {
    folder: String,
    rolling_only: bool,
    exclude_preload: bool,
    quick: bool,
    rows: Vec<AssetRow>,
    sel: Selection,
    anchor: Option<usize>,
    filter: String,
    find: String,
    found: Option<usize>,
    scroll_to: Option<usize>,
    list_file: String,
    new_name: String,
    lod_min: String,
    lod_max: String,
    smoke_name: String,
    category: String,
    children: Vec<(PathBuf, String, Vec<ChildEntry>)>,
    /// Ticked child entries (asset, entry) and the variant code of the copy.
    child_ticked: std::collections::BTreeSet<(usize, usize)>,
    child_variant: usize,
    zero: Vec<PathBuf>,
    reskin_folder: String,
    /// The folders "Delete Selected Folders" asks about, fixed at the click.
    ask_folders: Option<FolderPlan>,
    where_report: String,
    /// File pattern of "Add to List" (`*.bin;*.xml`, `=0` = empty files; empty = `*.bin`).
    pattern: String,
    /// Columns hidden by the header's context menu.
    hidden: [bool; 7],
    /// The plan of "Ausgewählte Dateien löschen …" while its question is open.
    ask_delete: Option<asset_files::DeletePlan>,
    /// The blueprint the vehicle picture was looked up for, and the picture if there is one.
    pic_for: Option<PathBuf>,
    pic: Option<(PathBuf, egui::TextureHandle)>,
    busy: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for AssetListState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            folder: String::new(),
            rolling_only: false,
            exclude_preload: true,
            quick: false,
            rows: Vec::new(),
            sel: Selection::default(),
            anchor: None,
            filter: String::new(),
            find: String::new(),
            found: None,
            scroll_to: None,
            list_file: String::new(),
            new_name: String::new(),
            lod_min: String::new(),
            lod_max: String::new(),
            smoke_name: String::new(),
            category: String::new(),
            children: Vec::new(),
            child_ticked: Default::default(),
            child_variant: 0,
            zero: Vec::new(),
            reskin_folder: String::new(),
            ask_folders: None,
            where_report: String::new(),
            pattern: String::new(),
            hidden: [false; 7],
            ask_delete: None,
            pic_for: None,
            pic: None,
            busy: false,
            tx,
            rx,
        }
    }
}

/// Folders to delete with what is in them.
#[derive(Clone)]
struct FolderPlan {
    dirs: Vec<PathBuf>,
    files: usize,
    bytes: u64,
}

type Action = Box<dyn Fn(&Path, &Path, &Path) -> std::result::Result<bool, String> + Send + 'static>;

impl App {
    fn al_drain(&mut self) {
        while let Ok(m) = self.alist.rx.try_recv() {
            match m {
                Msg::Rows(rows, note) => {
                    let known: std::collections::HashSet<String> = self.alist.rows.iter().map(|r| format!("{}\\{}\\{}", r.provider, r.product, r.path).to_lowercase()).collect();
                    let before = self.alist.rows.len();
                    for r in rows {
                        if !known.contains(&format!("{}\\{}\\{}", r.provider, r.product, r.path).to_lowercase()) {
                            self.alist.rows.push(r);
                        }
                    }
                    self.status = crate::i18n::tf("{}: {} neue Zeilen, {} insgesamt.", &[&crate::i18n::tr(&note), &(self.alist.rows.len() - before), &self.alist.rows.len()]);
                    self.alist.busy = false;
                }
                Msg::Status(s) => {
                    self.status = s;
                    self.alist.busy = false;
                }
                Msg::Children(c) => {
                    self.alist.children = c;
                    self.alist.child_ticked.clear();
                    self.status = crate::i18n::tr("Child-Einträge gelesen.");
                    self.alist.busy = false;
                }
                Msg::Where(r) => {
                    self.status = crate::i18n::tr("Where is it used: fertig.");
                    self.alist.where_report = r;
                    self.alist.busy = false;
                }
                Msg::Zero(z) => {
                    self.status = crate::i18n::tf("{} Dateien mit Länge 0 gefunden.", &[&z.len()]);
                    self.alist.zero = z;
                    self.alist.busy = false;
                }
            }
        }
    }

    fn al_paths(&self) -> Vec<(PathBuf, String)> {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        self.alist.sel.0.iter().filter_map(|&i| self.alist.rows.get(i)).map(|r| (r.abs(&assets), r.name.clone())).collect()
    }

    /// Runs `f(bin, serz, work)` for every selected row in a background thread; `Ok(true)` = changed, `Ok(false)` = not applicable.
    fn al_run(&mut self, ctx: &egui::Context, label: &str, f: Action) {
        let items = self.al_paths();
        if items.is_empty() {
            self.status = crate::i18n::tr("Nichts ausgewählt.");
            return;
        }
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-alist");
        let (tx, ctx, label) = (self.alist.tx.clone(), ctx.clone(), label.to_string());
        self.alist.busy = true;
        self.status = crate::i18n::tf("{} …", &[&crate::i18n::tr(&label)]);
        let job = crate::close_guard::WriteJob::start();
        thread::spawn(move || {
            let _job = job;
            let (mut ok, mut skipped, mut errs) = (0, 0, Vec::new());
            for (bin, _) in &items {
                match f(bin, &serz, &work) {
                    Ok(true) => ok += 1,
                    Ok(false) => skipped += 1,
                    Err(e) => errs.push(format!("{}: {e}", bin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())),
                }
            }
            let mut s = crate::i18n::tf("{}: {} geändert, {} nicht anwendbar, {} Fehler.", &[&crate::i18n::tr(&label), &ok, &skipped, &errs.len()]);
            if let Some(e) = errs.first() {
                s.push_str(&crate::i18n::tf(" Erster Fehler: {}", &[e]));
            }
            let _ = tx.send(Msg::Status(s));
            ctx.request_repaint();
        });
    }

    fn al_add_to_list(&mut self, ctx: &egui::Context) {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let folder = if self.alist.folder.trim().is_empty() { assets.clone() } else { PathBuf::from(self.alist.folder.trim()) };
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let work = std::env::temp_dir().join("ts-tools-alist-scan");
        let (rolling, quick, opts) = (self.alist.rolling_only, self.alist.quick, ScanOptions { exclude_preload: self.alist.exclude_preload });
        let filter = FileFilter::parse(&self.alist.pattern);
        let (tx, ctx) = (self.alist.tx.clone(), ctx.clone());
        self.alist.busy = true;
        self.status = crate::i18n::tf("Durchsuche {} …", &[&folder.display()]);
        thread::spawn(move || {
            let mut rows = asset_list::scan_folder_filtered(&assets, &folder, opts, &filter);
            if !quick || rolling {
                rows.retain_mut(|r| {
                    let stock = asset_list::classify_row(r, &assets, &serz, &work);
                    stock || !rolling
                });
            }
            let _ = tx.send(Msg::Rows(rows, "Add to List".into()));
            ctx.request_repaint();
        });
    }

    /// Opens the question for "Ausgewählte Dateien löschen …" with the plan for the selected rows.
    fn al_ask_delete(&mut self) {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let files: Vec<PathBuf> = self.al_paths().into_iter().map(|(p, _)| p).collect();
        if files.is_empty() {
            self.status = crate::i18n::tr("Nichts ausgewählt.");
            return;
        }
        self.alist.ask_delete = Some(asset_files::plan_delete(&assets, &files));
    }

    /// The question before the files are really deleted: count, some names, what is skipped.
    fn al_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.alist.ask_delete.clone() else { return };
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("asset_list_delete_files")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(crate::i18n::tr("Dateien löschen")).size(16.0).strong());
            if plan.files.is_empty() {
                ui.label(crate::i18n::tr("Keine der gewählten Zeilen ist eine lose Datei im Assets-Ordner."));
            } else {
                ui.label(crate::i18n::tf("{} Dateien werden gelöscht, endgültig und ohne Sicherung:", &[&plan.files.len()]));
                for f in plan.files.iter().take(8) {
                    ui.label(RichText::new(f.strip_prefix(&assets).unwrap_or(f).display().to_string()).monospace().size(12.0));
                }
                if plan.files.len() > 8 {
                    ui.label(RichText::new(crate::i18n::tf("… und {} weitere", &[&(plan.files.len() - 8)])).color(MUTED));
                }
            }
            if !plan.rejected.is_empty() {
                ui.label(RichText::new(crate::i18n::tf("{} Zeilen werden übersprungen (keine lose Datei im Assets-Ordner).", &[&plan.rejected.len()])).color(WARN).size(12.5));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!plan.files.is_empty(), egui::Button::new(crate::i18n::tr("Löschen"))).clicked() {
                    answer = Some(true);
                }
                if ui.button(crate::i18n::tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                let res = asset_files::delete_files(&assets, &plan.files);
                let gone: std::collections::HashSet<PathBuf> = res.iter().filter(|(_, r)| r.is_ok()).map(|(p, _)| p.clone()).collect();
                let errs = res.len() - gone.len();
                self.alist.rows.retain(|r| !gone.contains(&r.abs(&assets)));
                self.alist.sel.clear();
                self.alist.anchor = None;
                self.alist.found = None;
                self.alist.pic_for = None;
                self.alist.ask_delete = None;
                self.status = crate::i18n::tf("{} Dateien gelöscht, {} Fehler.", &[&gone.len(), &errs]);
            }
            Some(false) => self.alist.ask_delete = None,
            None => {}
        }
    }

    /// Fixes the `Provider\\Product` folders of the selected rows and what they hold, for the question.
    fn al_ask_delete_folders(&mut self) {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let mut seen = std::collections::HashSet::new();
        let mut plan = FolderPlan { dirs: Vec::new(), files: 0, bytes: 0 };
        for &i in self.alist.sel.0.iter() {
            let Some(r) = self.alist.rows.get(i) else { continue };
            let d = assets.join(&r.provider).join(&r.product);
            if seen.insert(d.to_string_lossy().to_lowercase()) {
                let sum = ts_core::tools::delete_summary(&d);
                plan.files += sum.files;
                plan.bytes += sum.bytes;
                plan.dirs.push(d);
            }
        }
        if plan.dirs.is_empty() {
            self.status = crate::i18n::tr("Nichts ausgewählt.");
            return;
        }
        self.alist.ask_folders = Some(plan);
    }

    /// The question before whole folders are deleted: their names, the number of files and the size.
    fn al_delete_folders_dialog(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.alist.ask_folders.clone() else { return };
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let mut answer = None;
        let r = egui::Modal::new(egui::Id::unique("asset_list_delete_folders")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(crate::i18n::tr("Ordner löschen")).size(16.0).strong());
            let mb = format!("{:.1}", plan.bytes as f64 / 1_048_576.0);
            ui.label(crate::i18n::tf("{} Ordner mit {} Dateien ({} MB) werden endgültig und ohne Sicherung gelöscht:", &[&plan.dirs.len(), &plan.files, &mb]));
            egui::ScrollArea::vertical().id_salt("delete_folders").max_height(220.0).show(ui, |ui| {
                for d in &plan.dirs {
                    ui.label(RichText::new(d.strip_prefix(&assets).unwrap_or(d).display().to_string()).monospace().size(12.0));
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::danger_button(ui, &crate::i18n::tr("Ja, löschen")).clicked() {
                    answer = Some(true);
                }
                if ui.button(crate::i18n::tr("Abbrechen")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && r.should_close() {
            answer = Some(false);
        }
        let Some(yes) = answer else { return };
        self.alist.ask_folders = None;
        if !yes {
            return;
        }
        let res = asset_tools::delete_selected_folders(&assets, &plan.dirs);
        let ok: Vec<PathBuf> = res.iter().filter(|(_, r)| r.is_ok()).map(|(p, _)| p.clone()).collect();
        let errs = res.len() - ok.len();
        let gone: Vec<String> = ok.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
        self.alist.rows.retain(|r| !gone.contains(&assets.join(&r.provider).join(&r.product).to_string_lossy().to_lowercase()));
        self.alist.sel.clear();
        self.alist.anchor = None;
        self.alist.found = None;
        self.alist.pic_for = None;
        self.status = crate::i18n::tf("Delete Selected Folders: {} gelöscht, {} Fehler.", &[&ok.len(), &errs]);
    }

    /// Looks the vehicle picture up when exactly one row is selected (once per selection, not per frame).
    fn al_update_picture(&mut self, ctx: &egui::Context, assets: &Path) {
        let one = if self.alist.sel.0.len() == 1 { self.alist.sel.0.iter().next().and_then(|&i| self.alist.rows.get(i)).map(|r| r.abs(assets)) } else { None };
        if one == self.alist.pic_for {
            return;
        }
        self.alist.pic = one.as_deref().and_then(|bin| asset_files::vehicle_image(bin, assets)).and_then(|png| {
            let small = std::fs::metadata(&png).is_ok_and(|m| m.len() <= 16 << 20);
            let img = small.then(|| std::fs::read(&png).ok()).flatten().and_then(|b| ts_core::image_view::decode_png(&b).ok())?;
            let tex = crate::image_viewer::texture_of(ctx, "vehicle_picture", &img).ok()?;
            Some((png, tex))
        });
        self.alist.pic_for = one;
    }

    fn al_open_in_editor(&mut self) {
        let Some((bin, _)) = self.al_paths().into_iter().next() else {
            self.status = crate::i18n::tr("Nichts ausgewählt.");
            return;
        };
        self.ed_open(bin, true);
    }

    pub(crate) fn asset_list_ui(&mut self, ui: &mut egui::Ui) {
        self.al_drain();
        let ctx = ui.ctx().clone();
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        egui::CentralPanel::default().frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(24, 18))).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(crate::i18n::tr("Asset-Liste")).size(26.0).strong());
                theme::chip(ui, crate::i18n::tf("{} Zeilen", &[&self.alist.rows.len()]), MUTED);
                theme::chip(ui, crate::i18n::tf("{} ausgewählt", &[&self.alist.sel.0.len()]), ACCENT);
                if self.alist.busy {
                    ui.spinner();
                }
            });
            ui.label(RichText::new(crate::i18n::tr("Ordner einlesen, Zeilen auswählen, Funktionen auf die Auswahl anwenden. Änderungen an .bin-Dateien behalten eine .bak-Sicherung. Nicht gegen einen echten RailWorks-Lauf geprüft.")).color(MUTED).size(12.5));
            ui.add_space(6.0);

            theme::card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.alist.folder).hint_text(crate::i18n::tr("Ordner (leer = ganzes Assets-Verzeichnis)")).desired_width(300.0).margin(Margin::symmetric(8, 6)));
                    if self.alist.folder.is_empty() {
                        // the dialog starts in Assets while nothing is chosen
                        if ui.button(crate::i18n::tr("Wählen …")).clicked() {
                            let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                            self.alist.folder = crate::pick::ask_folder(&assets.display().to_string()).unwrap_or_default();
                        }
                    } else {
                        crate::pick::folder(ui, &mut self.alist.folder);
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.alist.pattern).hint_text(crate::i18n::tr("Dateimuster, z. B. *.bin;*.xml")).desired_width(170.0).margin(Margin::symmetric(8, 6)))
                        .on_hover_text(crate::i18n::tr("Mehrere Muster mit ; trennen. * = beliebig viele, ? = ein Zeichen, =0 = leere Dateien. Leer = *.bin. Beispiele: *.bak*  ·  .cost;.tgt  ·  =0"));
                    ui.checkbox(&mut self.alist.rolling_only, crate::i18n::tr("Rolling Stock Only"));
                    ui.checkbox(&mut self.alist.exclude_preload, crate::i18n::tr("Exclude PreLoad"));
                    ui.checkbox(&mut self.alist.quick, crate::i18n::tr("ohne serz (nur Dateinamen)"));
                    ui.add_enabled_ui(!self.alist.busy, |ui| {
                        if ui.button(crate::i18n::tr("Add to List")).clicked() {
                            self.al_add_to_list(&ctx);
                        }
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.alist.list_file).hint_text(crate::i18n::tr("Listendatei (.csv)")).desired_width(380.0).margin(Margin::symmetric(8, 6)));
                    crate::pick::file(ui, &mut self.alist.list_file, &["csv"]);
                    if ui.button(crate::i18n::tr("Save List")).clicked() {
                        if self.alist.list_file.trim().is_empty() {
                            self.alist.list_file = crate::pick::ask_save(&self.out_dir, "csv").unwrap_or_default();
                        }
                        self.status = match asset_list::save_list(Path::new(self.alist.list_file.trim()), &self.alist.rows) {
                            Ok(()) => crate::i18n::tf("{} Zeilen gespeichert.", &[&self.alist.rows.len()]),
                            Err(e) => crate::i18n::tf("Speichern fehlgeschlagen: {}", &[&e]),
                        };
                    }
                    if ui.button(crate::i18n::tr("Print List")).clicked() {
                        let tmp = std::env::temp_dir().join("ts-tools-asset-list.csv");
                        self.status = match asset_list::save_list(&tmp, &self.alist.rows) {
                            Ok(()) => {
                                let (p, a) = asset_tools::print_list_command(&tmp);
                                match std::process::Command::new(p).args(a).spawn() {
                                    Ok(_) => crate::i18n::tr("Liste im Standardprogramm geöffnet."),
                                    Err(e) => crate::i18n::tf("Öffnen fehlgeschlagen: {}", &[&e]),
                                }
                            }
                            Err(e) => crate::i18n::tf("Speichern fehlgeschlagen: {}", &[&e]),
                        };
                    }
                    if ui.button(crate::i18n::tr("Load List")).clicked() {
                        match asset_list::load_list(Path::new(self.alist.list_file.trim())) {
                            Ok(r) => {
                                self.status = crate::i18n::tf("{} Zeilen geladen.", &[&r.len()]);
                                self.alist.rows = r;
                                self.alist.sel.clear();
                            }
                            Err(e) => self.status = crate::i18n::tf("Laden fehlgeschlagen: {}", &[&e]),
                        }
                    }
                    if ui.button(crate::i18n::tr("Clear List")).clicked() {
                        self.alist.rows.clear();
                        self.alist.sel.clear();
                        self.alist.children.clear();
                    }
                    if ui.button(crate::i18n::tr("Delete Selected (nur Liste)")).on_hover_text(crate::i18n::tr("Entfernt nur die Zeilen aus der Liste. Keine Datei wird gelöscht.")).clicked() {
                        let mut sel = std::mem::take(&mut self.alist.sel);
                        sel.remove_from(&mut self.alist.rows);
                        self.alist.sel = sel;
                    }
                    let can_delete = !self.alist.busy && !self.alist.sel.0.is_empty();
                    if ui.add_enabled(can_delete, egui::Button::new(crate::i18n::tr("Ausgewählte Dateien löschen …"))).on_hover_text(crate::i18n::tr("Löscht die Dateien der gewählten Zeilen wirklich, nach einer Rückfrage.")).on_disabled_hover_text(crate::i18n::tr("Nichts ausgewählt.")).clicked() {
                        self.al_ask_delete();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.alist.filter).hint_text(crate::i18n::tr("Filter …")).desired_width(200.0).margin(Margin::symmetric(8, 6)));
                    if ui.button(crate::i18n::tr("Show All")).clicked() {
                        self.alist.filter.clear();
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.alist.find).hint_text(crate::i18n::tr("Find (Name/Pfad)")).desired_width(200.0).margin(Margin::symmetric(8, 6)));
                    let visible = asset_list::filter_indices(&self.alist.rows, &self.alist.filter);
                    if ui.button(crate::i18n::tr("Find")).clicked() {
                        self.alist.found = asset_list::find_next(&self.alist.rows, &visible, &self.alist.find, self.alist.found);
                        if let Some(i) = self.alist.found {
                            self.alist.sel.clear();
                            self.alist.sel.toggle(i);
                            self.alist.scroll_to = visible.iter().position(|&v| v == i);
                        }
                    }
                    if ui.button(crate::i18n::tr("Select All")).clicked() {
                        self.alist.sel.select_all(&visible);
                    }
                    if ui.button(crate::i18n::tr("Unselect All")).clicked() {
                        self.alist.sel.clear();
                    }
                });
            });

            ui.add_space(6.0);
            let enabled = !self.alist.busy && !self.alist.sel.0.is_empty();
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button(crate::i18n::tr("Edit Rolling Stock"), |ui| {
                        if ui.button(crate::i18n::tr("Make Dead (_Dead.bin kopieren)")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Make Dead", Box::new(|b, s, w| ts_core::dead::make_dead_file(b, s, w).map(|_| true).map_err(|e| e.to_string())));
                        }
                        if ui.button(crate::i18n::tr("Add Wheelslip")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Add Wheelslip", Box::new(|b, s, w| ts_core::slip::slip_file(b, s, w).map(|_| true).map_err(|e| e.to_string())));
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("Open in Editor (Physik-Tabelle dort)")).clicked() {
                            ui.close();
                            self.al_open_in_editor();
                        }
                    });
                    ui.menu_button(crate::i18n::tr("Edit Assets"), |ui| {
                        if ui.button(crate::i18n::tr("Make English Only")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Make English Only", Box::new(|b, s, w| asset_edit::edit_file(b, s, w, asset_edit::english_only_xml).map_err(|e| e.to_string())));
                        }
                        if ui.button(crate::i18n::tr("Use in Scenarios: ja")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Use in Scenarios", Box::new(|b, s, w| asset_edit::edit_file(b, s, w, |x| asset_edit::set_valid_in_scenarios_xml(x, true)).map_err(|e| e.to_string())));
                        }
                        if ui.button(crate::i18n::tr("Use in Scenarios: nein")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Use in Scenarios", Box::new(|b, s, w| asset_edit::edit_file(b, s, w, |x| asset_edit::set_valid_in_scenarios_xml(x, false)).map_err(|e| e.to_string())));
                        }
                        if ui.button(crate::i18n::tr("Zero EmissiveAsVec")).clicked() {
                            ui.close();
                            self.al_run(&ctx, "Zero EmissiveAsVec", Box::new(|b, s, w| asset_edit::edit_file(b, s, w, asset_edit::zero_emissive_xml).map_err(|e| e.to_string())));
                        }
                        if ui.button(crate::i18n::tr("Show files used (Bericht öffnen)")).clicked() {
                            ui.close();
                            let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                            self.al_run(&ctx, "Show files used", Box::new(move |b, s, w| {
                                let (prov, prod, _) = asset_tools::split_asset_path(b, &assets).ok_or_else(|| crate::i18n::tr("Pfad nicht unter Assets"))?;
                                let xml = open_document(b, s, w).map_err(|e| e.to_string())?;
                                let rep = asset_tools::used_files_report(&xml, &prov, &prod, |rel| assets.join(rel).exists());
                                let out = std::env::temp_dir().join("ts-tools-files-used.txt");
                                std::fs::write(&out, rep).map_err(|e| e.to_string())?;
                                let (p, a) = asset_tools::print_list_command(&out);
                                std::process::Command::new(p).args(a).spawn().map_err(|e| e.to_string())?;
                                Ok(false)
                            }));
                        }
                        ui.separator();
                        // asset_edit2 (not verified in a real RailWorks run): LODs, Smoke Stack.
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.alist.lod_min).hint_text(crate::i18n::tr("LOD min")).desired_width(60.0));
                            ui.add(egui::TextEdit::singleline(&mut self.alist.lod_max).hint_text(crate::i18n::tr("LOD max")).desired_width(60.0));
                        });
                        if ui.button(crate::i18n::tr("Change LODs")).clicked() {
                            ui.close();
                            let (mn, mx, assets) = (self.alist.lod_min.clone(), self.alist.lod_max.clone(), assets.clone());
                            self.al_run(&ctx, "Change LODs", Box::new(move |b, s, w| ts_core::asset_edit2::change_lods_file(&assets, b, s, w, &mn, &mx).map_err(|e| e.to_string())));
                        }
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.alist.smoke_name).hint_text(crate::i18n::tr("Smoke-Stack-Name")).desired_width(120.0));
                        });
                        if ui.button(crate::i18n::tr("Correct Selected Smoke Stack")).clicked() {
                            ui.close();
                            let n = self.alist.smoke_name.clone();
                            self.al_run(&ctx, "Smoke Stack", Box::new(move |b, s, w| ts_core::asset_edit2::edit_file(b, s, w, |x| ts_core::asset_edit2::rename_smoke_stack_xml(x, &n)).map_err(|e| e.to_string())));
                        }
                    });
                    ui.menu_button(crate::i18n::tr("Check Assets"), |ui| {
                        if ui.button(crate::i18n::tr("Display Child Entries")).clicked() {
                            ui.close();
                            let items = self.al_paths();
                            let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
                            let work = std::env::temp_dir().join("ts-tools-alist-ch");
                            let (tx, c) = (self.alist.tx.clone(), ctx.clone());
                            self.alist.busy = true;
                            thread::spawn(move || {
                                let out = items
                                    .iter()
                                    .map(|(b, n)| (b.clone(), n.clone(), asset_list::child_entries_file(b, &serz, &work).unwrap_or_default()))
                                    .collect();
                                let _ = tx.send(Msg::Children(out));
                                c.request_repaint();
                            });
                        }
                        if ui.button(crate::i18n::tr("Find Zero Length Files (Ordner)")).clicked() {
                            ui.close();
                            let folder = if self.alist.folder.trim().is_empty() { assets.clone() } else { PathBuf::from(self.alist.folder.trim()) };
                            let (tx, c) = (self.alist.tx.clone(), ctx.clone());
                            self.alist.busy = true;
                            thread::spawn(move || {
                                let _ = tx.send(Msg::Zero(asset_list::find_zero_length(&folder)));
                                c.request_repaint();
                            });
                        }
                    });
                    ui.add(egui::TextEdit::singleline(&mut self.alist.new_name).hint_text(crate::i18n::tr("Neuer Name")).desired_width(120.0));
                    if ui.button(crate::i18n::tr("Clone")).on_hover_text(crate::i18n::tr("Ordner des Assets kopieren und umbenennen (Clone Selected Asset / rolling-stock)")).clicked() && !self.alist.new_name.trim().is_empty() {
                        // one new name: a second row would go to the same folder
                        if self.alist.sel.0.len() != 1 {
                            self.status = crate::i18n::tr("Clone: genau eine Zeile wählen.");
                        } else {
                            let name = self.alist.new_name.trim().to_string();
                            let pak = assets.join("BluePrints.pak");
                            self.al_run(&ctx, "Clone", Box::new(move |b, s, w| ts_core::clone::clone_rolling_stock_file(b, &name, &name, &name, s, w, Some(&pak)).map(|_| true).map_err(|e| e.to_string())));
                        }
                    }
                    if ui.button(crate::i18n::tr("Rename Selected")).on_hover_text(crate::i18n::tr("Name und Anzeigename im Blueprint ändern")).clicked() && !self.alist.new_name.trim().is_empty() {
                        let name = self.alist.new_name.trim().to_string();
                        self.al_run(&ctx, "Change Name", Box::new(move |b, s, w| asset_edit::edit_file(b, s, w, |x| asset_edit::change_name_xml(x, &name)).map_err(|e| e.to_string())));
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.alist.category).hint_text(crate::i18n::tr("Category")).desired_width(90.0));
                    if ui.button(crate::i18n::tr("Category setzen")).clicked() && !self.alist.category.trim().is_empty() {
                        let c = self.alist.category.trim().to_string();
                        self.al_run(&ctx, "Category", Box::new(move |b, s, w| asset_edit::edit_file(b, s, w, |x| asset_edit::set_category_xml(x, &c)).map_err(|e| e.to_string())));
                    }
                    ui.separator();
                    // Clone for Reskin (clone_reskin.rs, not verified in a real RailWorks run)
                    ui.add(egui::TextEdit::singleline(&mut self.alist.reskin_folder).hint_text(crate::i18n::tr("Reskin-Zielordner (voll, unter ...\\Assets\\Provider\\Product)")).desired_width(260.0));
                    crate::pick::folder(ui, &mut self.alist.reskin_folder);
                    if ui.button(crate::i18n::tr("Clone for Reskin")).on_hover_text(crate::i18n::tr("Blueprint + Geometrie + Texturen (_Wi/_sm/_nm/_nmc/_night) in den Zielordner kopieren; Name = Feld 'Neuer Name' (leer: Ordnername). Nur eine Zeile.")).clicked() {
                        let folder = self.alist.reskin_folder.trim().to_string();
                        if self.alist.sel.0.len() != 1 || folder.is_empty() {
                            self.status = crate::i18n::tr("Clone for Reskin: genau eine Zeile wählen und Zielordner eintragen.");
                        } else {
                            let name = if self.alist.new_name.trim().is_empty() { folder.trim_end_matches('\\').rsplit('\\').next().unwrap_or("").to_string() } else { self.alist.new_name.trim().to_string() };
                            let (assets, pak) = (assets.clone(), assets.join("BluePrints.pak"));
                            let app = std::env::temp_dir().join("ts-tools-reskin");
                            self.al_run(&ctx, "Clone for Reskin", Box::new(move |b, s, w| {
                                let r = ts_core::clone_reskin::clone_reskin_file(b, &assets, Path::new(&folder), &name, &app, s, w, Some(&pak)).map_err(|e| e.to_string())?;
                                if !r.missing.is_empty() {
                                    return Err(crate::i18n::tf("{} Texturen fehlen, z. B. {}", &[&r.missing.len(), &r.missing[0]]));
                                }
                                Ok(true)
                            }));
                        }
                    }
                    // Where is it used? (where_used.rs: Scenario.bin of all loose scenarios + ConsistTemplates.bin; layout not verified)
                    if ui.button(crate::i18n::tr("Where is it used?")).on_hover_text(crate::i18n::tr("Sucht die erste gewählte Zeile in Scenario.bin aller Strecken und in ConsistTemplates.bin")).clicked() {
                        if let Some(r) = self.alist.sel.0.iter().next().and_then(|&i| self.alist.rows.get(i)).cloned() {
                            let rw = PathBuf::from(self.railworks.trim());
                            let serz = rw.join("serz64.exe");
                            let work = std::env::temp_dir().join("ts-tools-where");
                            let (tx, c) = (self.alist.tx.clone(), ctx.clone());
                            self.alist.busy = true;
                            self.status = crate::i18n::tr("Where is it used … (liest alle Szenarien)");
                            thread::spawn(move || {
                                let bp = r.path.trim_end_matches(".bin").to_string();
                                let hits = ts_core::where_used::where_used(&rw, &r.provider, &r.product, &bp, &serz, &work, |_| {});
                                let _ = tx.send(Msg::Where(ts_core::where_used::report(&r.name, &hits)));
                                c.request_repaint();
                            });
                        }
                    }
                    // Delete Selected Folders.
                    if ui.button(crate::i18n::tr("Delete Selected Folders")).on_hover_text(crate::i18n::tr("Löscht Assets\\Provider\\Product der gewählten Zeilen (mit Rückfrage; nur unterhalb von Assets)")).clicked() && !self.alist.busy {
                        self.al_ask_delete_folders();
                    }
                });
            });
            ui.add_space(6.0);

            // Table.
            let visible = asset_list::filter_indices(&self.alist.rows, &self.alist.filter);
            let cols: Vec<usize> = (0..COLS.len()).filter(|&c| !self.alist.hidden[c]).collect();
            let total_w: f32 = cols.iter().map(|&c| COLS[c].1).sum();
            self.al_update_picture(&ctx, &assets);
            let pic_h = if self.alist.pic.is_some() { 190.0 } else { 0.0 };
            let mut delete_req = false;
            egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
                let (hr, hresp) = ui.allocate_exact_size(Vec2::new(total_w, ROW_H), Sense::click());
                let mut x = hr.left();
                for &c in &cols {
                    ui.painter().text(egui::pos2(x + 4.0, hr.center().y), Align2::LEFT_CENTER, &crate::i18n::tr(COLS[c].0), FontId::proportional(13.0), MUTED);
                    x += COLS[c].1;
                }
                hresp.on_hover_text(crate::i18n::tr("Rechtsklick: Spalten ein- und ausblenden")).context_menu(|ui| {
                    for c in 0..COLS.len() {
                        let mut shown = !self.alist.hidden[c];
                        // at least one column stays
                        let last = shown && cols.len() == 1;
                        if ui.add_enabled(!last, egui::Checkbox::new(&mut shown, crate::i18n::tr(COLS[c].0))).changed() {
                            self.alist.hidden[c] = !shown;
                        }
                    }
                });
                let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 140.0 - pic_h).max(160.0));
                if let Some(pos) = self.alist.scroll_to.take() {
                    scroll = scroll.vertical_scroll_offset((pos as f32 * ROW_H - 80.0).max(0.0));
                }
                scroll.show_rows(ui, ROW_H, visible.len(), |ui, range| {
                    for vi in range {
                        let i = visible[vi];
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, ROW_H), Sense::click());
                        let selected = self.alist.sel.contains(i);
                        if selected {
                            ui.painter().rect_filled(rect, 2.0, ACCENT.gamma_multiply(0.30));
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 2.0, BORDER.gamma_multiply(0.4));
                        }
                        let r = &self.alist.rows[i];
                        let cells = [&r.provider, &r.product, &r.path, &r.name, &r.in_scene, &r.category, &r.blueprint];
                        let mut x = rect.left();
                        for &c in &cols {
                            let w = COLS[c].1;
                            let clip = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(w - 4.0, ROW_H));
                            ui.painter_at(clip).text(egui::pos2(x + 4.0, rect.center().y), Align2::LEFT_CENTER, cells[c].as_str(), FontId::proportional(13.0), Color32::from_gray(225));
                            x += w;
                        }
                        if resp.secondary_clicked() && !selected {
                            self.alist.sel.clear();
                            self.alist.sel.toggle(i);
                            self.alist.anchor = Some(i);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(crate::i18n::tr("Ausgewählte Dateien löschen …")).clicked() {
                                ui.close();
                                delete_req = true;
                            }
                        });
                        if resp.clicked() {
                            let m = ui.input(|inp| inp.modifiers);
                            if m.shift {
                                if let Some(a) = self.alist.anchor.and_then(|a| visible.iter().position(|&v| v == a)) {
                                    let (lo, hi) = (a.min(vi), a.max(vi));
                                    self.alist.sel.select_all(&visible[lo..=hi]);
                                }
                            } else if m.command {
                                self.alist.sel.toggle(i);
                                self.alist.anchor = Some(i);
                            } else {
                                self.alist.sel.clear();
                                self.alist.sel.toggle(i);
                                self.alist.anchor = Some(i);
                            }
                        }
                    }
                });
            });
            if delete_req && !self.alist.busy {
                self.al_ask_delete();
            }
            if let Some((png, tex)) = &self.alist.pic {
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let size = tex.resolution_vec2();
                        let scale = (260.0 / size.x).min(150.0 / size.y).min(1.0);
                        ui.add(egui::Image::new(tex).fit_to_exact_size(size * scale));
                        ui.label(RichText::new(png.display().to_string()).monospace().size(11.5).color(MUTED));
                    });
                });
            }

            if !self.alist.children.is_empty() {
                egui::CollapsingHeader::new(crate::i18n::tr("Child-Einträge")).id_salt("Child-Einträge").default_open(true).show(ui, |ui| {
                    for (a, (_, name, ch)) in self.alist.children.iter().enumerate() {
                        ui.label(RichText::new(crate::i18n::tf("{}: {} Kinder", &[name, &ch.len()])).strong());
                        for (i, c) in ch.iter().enumerate() {
                            let mut on = self.alist.child_ticked.contains(&(a, i));
                            if ui.checkbox(&mut on, RichText::new(format!("{}  ->  {}", c.child_name, c.blueprint)).monospace()).changed() {
                                if on {
                                    self.alist.child_ticked.insert((a, i));
                                } else {
                                    self.alist.child_ticked.remove(&(a, i));
                                }
                            }
                        }
                    }
                    if !self.alist.child_ticked.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::tr("Variante:"));
                            for (i, code) in ts_core::dead::VARIANTS.iter().enumerate() {
                                ui.radio_value(&mut self.alist.child_variant, i, *code);
                            }
                            let hint = crate::i18n::tr("Schreibt eine Kopie ohne die angekreuzten Einträge neben die Fahrzeug-.bin; das Original bleibt unverändert.");
                            if ui.button(crate::i18n::tr("Ausgewählte Einträge entfernen (Kopie)")).on_hover_text(hint).clicked() {
                                let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
                                let work = std::env::temp_dir().join("ts-tools-alist-ch");
                                let suffix = ts_core::dead::VARIANTS[self.alist.child_variant];
                                let mut lines = Vec::new();
                                for (a, (bin, name, _)) in self.alist.children.iter().enumerate() {
                                    let remove: Vec<usize> = self.alist.child_ticked.iter().filter(|t| t.0 == a).map(|t| t.1).collect();
                                    if remove.is_empty() {
                                        continue;
                                    }
                                    lines.push(match ts_core::dead::remove_children_file(bin, &remove, suffix, &serz, &work) {
                                        Ok(p) => crate::i18n::tf("Gespeichert als {}", &[&p.display()]),
                                        Err(e) => format!("{name}: {e}"),
                                    });
                                }
                                self.status = lines.join(" · ");
                                self.alist.child_ticked.clear();
                            }
                        });
                    }
                    if ui.small_button(crate::i18n::tr("Schliessen")).clicked() {
                        self.alist.children.clear();
                    }
                });
            }
            if !self.alist.where_report.is_empty() {
                egui::CollapsingHeader::new(crate::i18n::tr("Where is it used?")).id_salt("Where is it used?").default_open(true).show(ui, |ui| {
                    for l in self.alist.where_report.lines() {
                        ui.monospace(l);
                    }
                    if ui.small_button(crate::i18n::tr("Schliessen")).clicked() {
                        self.alist.where_report.clear();
                    }
                });
            }
            if !self.alist.zero.is_empty() {
                egui::CollapsingHeader::new(crate::i18n::tr("Dateien mit Länge 0")).id_salt("Dateien mit Länge 0").default_open(true).show(ui, |ui| {
                    for p in &self.alist.zero {
                        ui.monospace(p.display().to_string());
                    }
                    if ui.small_button(crate::i18n::tr("Schliessen")).clicked() {
                        self.alist.zero.clear();
                    }
                });
            }
        });
        self.al_delete_dialog(&ctx);
        self.al_delete_folders_dialog(&ctx);
        let _ = Stroke::NONE;
    }
}
