//! "Suchen und Ersetzen" card on the tools page: search and replace across many loose files (text and `.bin`).
//! Preview first (background thread, cancel, progress), then "Ersetzen …" behind a confirm dialog.
//! Logic: `ts_core::multi_replace`. Layout is our own; not verified in a real RailWorks run.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::*;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use ts_core::multi_replace::{self as mr, Fail, Outcome, Progress, Query, Scan, Skip};

enum Done {
    Scan(Scan),
    Apply(Vec<(PathBuf, Outcome)>),
}

struct Job {
    progress: Arc<Progress>,
    slot: Arc<Mutex<Option<Done>>>,
    applying: bool,
}

/// The preview, with the inputs it was made from.
struct Preview {
    scan: Scan,
    selected: Vec<bool>,
    query: Query,
    folder: String,
    pattern: String,
    recursive: bool,
}

pub(crate) struct MultiReplaceState {
    pub(crate) folder: String,
    pub(crate) find: String,
    pattern: String,
    replace: String,
    case_sensitive: bool,
    whole_word: bool,
    recursive: bool,
    preview: Option<Preview>,
    job: Option<Job>,
    confirm: bool,
    /// The dialog opened this frame: the key press that opened it must not confirm it.
    confirm_fresh: bool,
    report: Vec<(PathBuf, Outcome)>,
}

impl Default for MultiReplaceState {
    fn default() -> Self {
        Self {
            folder: String::new(),
            find: String::new(),
            pattern: "*.xml;*.bin".into(),
            replace: String::new(),
            case_sensitive: true,
            whole_word: false,
            recursive: true,
            preview: None,
            job: None,
            confirm: false,
            confirm_fresh: false,
            report: Vec::new(),
        }
    }
}

impl MultiReplaceState {
    fn query(&self) -> Query {
        Query { find: self.find.clone(), replace: self.replace.clone(), case_sensitive: self.case_sensitive, whole_word: self.whole_word }
    }

    /// The preview still belongs to the current inputs.
    fn preview_current(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| p.query == self.query() && p.folder == self.folder && p.pattern == self.pattern && p.recursive == self.recursive)
    }

    fn start(&mut self, applying: bool, run: impl FnOnce(&Progress) -> Done + Send + 'static) {
        let progress = Arc::new(Progress::default());
        let slot = Arc::new(Mutex::new(None));
        let (p, s) = (progress.clone(), slot.clone());
        let job = applying.then(crate::close_guard::WriteJob::start);
        thread::spawn(move || {
            let _job = job;
            let r = run(&p);
            if let Ok(mut g) = s.lock() {
                *g = Some(r);
            }
        });
        self.job = Some(Job { progress, slot, applying });
    }
}

fn skip_text(s: &Skip) -> String {
    match s {
        Skip::Binary => tr("Binärdatei oder UTF-16"),
        Skip::NotUtf8 => tr("kein UTF-8-Text"),
        Skip::TooLarge => tr("zu groß"),
        Skip::NotSerz => tr(".bin ohne SERZ-Kopf"),
        Skip::Markup => tr("Suchtext oder Ersatz enthält < > & \" ' (in .bin nicht erlaubt)"),
        Skip::NoSerz => tr("serz64.exe fehlt"),
        Skip::Convert(e) => tf("Umwandlung fehlgeschlagen: {}", &[e]),
        Skip::Unreadable(e) => tf("nicht lesbar: {}", &[e]),
        Skip::Changed => tr("seit der Vorschau geändert"),
        Skip::Cancelled => tr("abgebrochen"),
    }
}

fn fail_text(f: &Fail) -> String {
    match f {
        Fail::Compile(e) => tf("Übersetzen fehlgeschlagen, Datei unverändert: {}", &[e]),
        Fail::Backup(e) => tf("Sicherung fehlgeschlagen, Datei unverändert: {}", &[e]),
        Fail::Write { why, restored: true } => tf("Prüfung fehlgeschlagen, Original zurückgeschrieben: {}", &[why]),
        Fail::Write { why, restored: false } => tf("Prüfung fehlgeschlagen, Zurückschreiben fehlgeschlagen – aus .bak wiederherstellen: {}", &[why]),
    }
}

fn rel(root: &str, p: &Path) -> String {
    p.strip_prefix(root.trim()).unwrap_or(p).display().to_string()
}

impl App {
    /// Single hook of the tools page.
    pub(crate) fn multi_replace_section(&mut self, ui: &mut egui::Ui) {
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let s = &mut self.mr;
        let finished = s.job.as_ref().and_then(|j| j.slot.lock().ok().and_then(|mut g| g.take()));
        match finished {
            Some(Done::Scan(scan)) => {
                let selected = vec![true; scan.files.len()];
                s.preview = Some(Preview { scan, selected, query: s.query(), folder: s.folder.clone(), pattern: s.pattern.clone(), recursive: s.recursive });
                s.job = None;
            }
            Some(Done::Apply(r)) => {
                s.report = r;
                s.preview = None;
                s.job = None;
            }
            None => {}
        }
        let mut confirmed = false;
        theme::titled_card(ui, &tr("Suchen und Ersetzen"), &tr("In vielen losen Dateien auf einmal: erst Vorschau, dann Ersetzen. .ap-Archive werden nicht durchsucht."), |ui| {
            egui::Grid::new("mr_inputs").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Ordner"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut s.folder).desired_width(520.0));
                    crate::pick::folder(ui, &mut s.folder);
                });
                ui.end_row();
                ui.label(tr("Dateimuster"));
                ui.add(egui::TextEdit::singleline(&mut s.pattern).desired_width(220.0).hint_text("*.xml;*.bin"));
                ui.end_row();
                ui.label(tr("Suchen"));
                ui.add(egui::TextEdit::singleline(&mut s.find).desired_width(520.0));
                ui.end_row();
                ui.label(tr("Ersetzen durch"));
                ui.add(egui::TextEdit::singleline(&mut s.replace).desired_width(520.0));
                ui.end_row();
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut s.case_sensitive, tr("Groß/klein beachten"));
                ui.checkbox(&mut s.whole_word, tr("Nur ganze Wörter"));
                ui.checkbox(&mut s.recursive, tr("Unterordner"));
            });
            ui.label(RichText::new(tr("Reiner Textersatz. In .bin wird nur in Textwerten ersetzt, nicht in Zahlen; Provider, Product und Blueprint-Pfad (mit \\) sind dort getrennte Felder: Provider- und Product-Teile nur gemeinsam ersetzen, je ein Durchlauf.")).color(MUTED).size(12.0));
            ui.add_space(4.0);

            if let Some(job) = &s.job {
                let (done, total) = (job.progress.done.load(Ordering::Relaxed), job.progress.total.load(Ordering::Relaxed));
                let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                let text = if job.applying { tf("Ersetze: {} von {} Dateien", &[&done, &total]) } else { tf("Durchsuche: {} von {} Dateien", &[&done, &total]) };
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(frac).desired_width(360.0).text(text));
                    let cancelling = job.progress.cancel.load(Ordering::Relaxed);
                    if ui.add_enabled(!cancelling, egui::Button::new(tr("Abbrechen"))).clicked() {
                        job.progress.cancel.store(true, Ordering::Relaxed);
                    }
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                let folder_ok = Path::new(s.folder.trim()).is_dir();
                let can = folder_ok && !s.find.is_empty();
                let r = ui.add_enabled(can, egui::Button::new(tr("Vorschau")));
                let r = if folder_ok { r } else { r.on_disabled_hover_text(tr("Ordner nicht gefunden")) };
                if r.clicked() {
                    s.report.clear();
                    let (root, pattern, recursive, q) = (PathBuf::from(s.folder.trim()), s.pattern.clone(), s.recursive, s.query());
                    let serz = serz.clone();
                    s.start(false, move |p| {
                        let conv = mr::Serz { exe: serz };
                        let conv: Option<&dyn mr::BinConverter> = if conv.exe.is_file() { Some(&conv) } else { None };
                        let work = std::env::temp_dir().join(format!("ts-tools-replace-scan-{}", std::process::id()));
                        Done::Scan(mr::scan(&root, &pattern, recursive, &q, conv, &work, p, mr::MAX_FILES))
                    });
                }
            }

            let current = s.preview_current();
            let busy = s.job.is_some();
            if let Some(pv) = &mut s.preview {
                ui.add_space(6.0);
                let (hits, files) = (pv.scan.total_hits(), pv.scan.files.len());
                ui.label(RichText::new(tf("{} Treffer in {} Dateien", &[&hits, &files])).strong());
                ui.label(RichText::new(tf("{} Dateien durchsucht", &[&pv.scan.scanned])).color(MUTED).size(12.5));
                if pv.scan.capped {
                    ui.label(RichText::new(tf("Nur die ersten {} Dateien durchsucht (Obergrenze).", &[&mr::MAX_FILES])).color(WARN));
                }
                if pv.scan.cancelled {
                    ui.label(RichText::new(tr("Abgebrochen: nicht alle Dateien durchsucht.")).color(WARN));
                }
                if files > 0 {
                    ui.horizontal(|ui| {
                        if ui.small_button(tr("Alle")).clicked() {
                            pv.selected.iter_mut().for_each(|b| *b = true);
                        }
                        if ui.small_button(tr("Keine")).clicked() {
                            pv.selected.iter_mut().for_each(|b| *b = false);
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("mr_files").max_height(320.0).show(ui, |ui| {
                        for (f, sel) in pv.scan.files.iter().zip(pv.selected.iter_mut()) {
                            ui.horizontal(|ui| {
                                ui.checkbox(sel, rel(&pv.folder, &f.path));
                                ui.label(RichText::new(tf("{} Treffer", &[&f.hits])).color(ACCENT));
                            });
                            for (line, text) in &f.examples {
                                ui.label(RichText::new(format!("    {line}: {text}")).monospace().size(11.5).color(MUTED));
                            }
                        }
                    });
                }
                if !pv.scan.skipped.is_empty() {
                    egui::CollapsingHeader::new(tf("{} Dateien übersprungen", &[&pv.scan.skipped.len()])).id_salt("mr_skipped").show(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("mr_skipped_list").max_height(200.0).show(ui, |ui| {
                            for (p, why) in &pv.scan.skipped {
                                ui.label(RichText::new(format!("{}: {}", rel(&pv.folder, p), skip_text(why))).size(12.0).color(MUTED));
                            }
                        });
                    });
                }
                let (sel_hits, sel_files) = pv.scan.files.iter().zip(&pv.selected).filter(|(_, s)| **s).fold((0, 0), |(h, n), (f, _)| (h + f.hits, n + 1));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let can = current && !busy && sel_files > 0;
                    if ui.add_enabled_ui(can, |ui| theme::danger_button(ui, &tr("Ersetzen …"))).inner.clicked() && can {
                        s.confirm = true;
                        s.confirm_fresh = true;
                    }
                    if !current {
                        ui.label(RichText::new(tr("Eingaben geändert: bitte neue Vorschau.")).color(WARN));
                    } else {
                        ui.label(RichText::new(tf("{} Treffer in {} Dateien ausgewählt", &[&sel_hits, &sel_files])).color(MUTED));
                    }
                });
                if s.confirm {
                    let ctx = ui.ctx().clone();
                    let fresh = std::mem::take(&mut s.confirm_fresh);
                    let r = egui::Modal::new(egui::Id::unique("multi_replace_confirm")).show(&ctx, |ui| {
                        ui.set_width(480.0);
                        ui.label(RichText::new(tr("Ersetzen bestätigen")).size(16.0).strong());
                        ui.label(tf("{} Treffer in {} Dateien ersetzen:", &[&sel_hits, &sel_files]));
                        ui.label(RichText::new(format!("„{}“ → „{}“", pv.query.find, pv.query.replace)).monospace());
                        ui.label(RichText::new(tr("Vorher bekommt jede Datei eine Sicherung (.bak, wenn schon vorhanden .bak1 …). Jede Datei wird nach dem Schreiben geprüft und bei Abweichung zurückgesetzt.")).color(MUTED).size(12.5));
                        ui.add_space(10.0);
                        let mut out = None;
                        ui.horizontal(|ui| {
                            if theme::danger_button(ui, &tr("Ersetzen")).clicked() {
                                out = Some(true);
                            }
                            if ui.button(tr("Abbrechen")).clicked() {
                                out = Some(false);
                            }
                        });
                        if out.is_none() && !fresh && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            out = Some(true);
                        }
                        out
                    });
                    match r.inner {
                        Some(true) => {
                            s.confirm = false;
                            confirmed = true;
                        }
                        Some(false) => s.confirm = false,
                        None if r.should_close() => s.confirm = false,
                        None => {}
                    }
                }
            }

            if !s.report.is_empty() {
                ui.add_space(6.0);
                let ok = s.report.iter().filter(|(_, o)| matches!(o, Outcome::Done { .. })).count();
                let failed = s.report.iter().filter(|(_, o)| matches!(o, Outcome::Failed(_))).count();
                let skipped = s.report.len() - ok - failed;
                let color = if failed > 0 { BAD } else if skipped > 0 { WARN } else { OK };
                ui.label(RichText::new(tf("Fertig: {} ersetzt, {} fehlgeschlagen, {} übersprungen", &[&ok, &failed, &skipped])).strong().color(color));
                egui::ScrollArea::vertical().id_salt("mr_report").max_height(260.0).show(ui, |ui| {
                    for (p, o) in &s.report {
                        let (text, color) = match o {
                            Outcome::Done { hits, backup } => (tf("ok, {} Treffer, Sicherung {}", &[hits, &backup.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()]), OK),
                            Outcome::Skipped(why) => (tf("übersprungen: {}", &[&skip_text(why)]), WARN),
                            Outcome::Failed(f) => (fail_text(f), BAD),
                        };
                        ui.label(RichText::new(format!("{}: {}", rel(&s.folder, p), text)).size(12.0).color(color));
                    }
                });
            }
        });
        if confirmed {
            if let Some(pv) = &s.preview {
                let files: Vec<mr::FileHits> = pv.scan.files.iter().zip(&pv.selected).filter(|(_, b)| **b).map(|(f, _)| f.clone()).collect();
                let q = pv.query.clone();
                s.start(true, move |p| {
                    let conv = mr::Serz { exe: serz };
                    let conv: Option<&dyn mr::BinConverter> = if conv.exe.is_file() { Some(&conv) } else { None };
                    let work = std::env::temp_dir().join(format!("ts-tools-replace-apply-{}", std::process::id()));
                    Done::Apply(mr::apply(&files, &q, conv, &work, p, mr::Hooks::default()))
                });
            }
        }
    }
}
