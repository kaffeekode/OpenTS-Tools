//! The open scenario: its state, the tab "Eigenschaften" of the workspace (`scenario_workspace`) and the windows of
//! its actions.
//!
//! Sub-tabs of "Eigenschaften": general (names, texts, duration, date), weather and time (start time, season,
//! weather, class), actions on all trains (`scenario_editor_consists`), file and backup (restore, save game, make
//! standard, delete, used items). Every changed value is only marked (the fields show the marked values); "Speichern"
//! writes them. Restore, save game and deleting the scenario are file operations and act at once.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_consists::Train;
use ts_core::scenario_marks::TrainOp;
use crate::scenario_list_view::{dialog, items_table, poll_slot, spawn_slot, to_msg, Msg, Page, ScenUi, Slot};
use crate::theme::{self, *};
use ts_core::scenario_consists::ScenarioConsist;
use ts_core::scenario_fields::{self as sf, ScenarioFields};
use ts_core::scenario_items as si;
use ts_core::scenario_marks::{PropsMarks, Refusal, ScenarioMarks};
use ts_core::scenario_props as sp;
use ts_core::weather::WeatherRef;

/// The tab of the workspace: "Fahrzeuge", or a sub-tab of "Eigenschaften".
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    #[default]
    Vehicles,
    General,
    Weather,
    Trains,
    File,
    /// The player's stops and their times (see `timetable_view`).
    Timetable,
    /// The route map (development builds only, see `map_view`).
    #[cfg(feature = "dev")]
    Map,
}

impl Section {
    /// The sub-tabs of "Eigenschaften" with their labels.
    pub const PROPERTIES: [(Section, &'static str); 4] = [(Section::General, "Allgemein"), (Section::Weather, "Wetter & Zeit"), (Section::Trains, "Züge-Aktionen"), (Section::File, "Datei & Sicherung")];

    /// Whether the tab belongs to "Eigenschaften" (not "Fahrzeuge", not "Karte").
    pub fn is_props(self) -> bool {
        !matches!(self, Section::Vehicles | Section::Timetable) && !self.is_map()
    }

    #[cfg(feature = "dev")]
    pub fn is_map(self) -> bool {
        self == Section::Map
    }

    #[cfg(not(feature = "dev"))]
    pub fn is_map(self) -> bool {
        false
    }
}

/// A modal window waiting for input or confirmation.
pub(crate) enum Dialog {
    Train(Train),
    RestoreProps,
    DeleteSave,
    /// Path of the file that replaces `CurrentSave.bin`.
    ReplaceSave(String),
    DeleteScenario,
    /// Save the running save as a named copy: name, overwrite an existing copy.
    SaveCopyAs(String, bool),
    /// Take a copy as the running save: its file and name.
    RestoreCopy(PathBuf, String),
    /// Delete a copy: its file and name.
    DeleteCopy(PathBuf, String),
}

/// Shown names of `sp::SEASONS`, in the same order.
const SEASON_NAMES: [&str; 4] = ["Frühling", "Sommer", "Herbst", "Winter"];

/// The texts and numbers of `ScenarioProperties.xml` as typed (shown with the marked values).
#[derive(Default)]
struct FieldsEdit {
    name: String,
    description: String,
    briefing: String,
    author: String,
    duration: String,
    day: String,
    month: String,
    year: String,
}

/// What `ScenarioProperties.xml` holds now.
#[derive(Default)]
pub(crate) struct FileProps {
    /// Display name per language, the UI language first.
    names: Vec<(String, String)>,
    /// `None` when the file is not loose (the scenario lies in an `.ap`): only the names can change then.
    fields: Option<ScenarioFields>,
    pub start: Option<f32>,
    /// The start of the scenario also when it only lies in an archive; stop and order times count from it.
    pub time_base: Option<f32>,
    season: Option<String>,
    weather: Option<WeatherRef>,
    class: String,
}

/// State of the edit page; reset whenever a scenario is opened.
#[derive(Default)]
pub(crate) struct EditState {
    pub section: Section,
    /// The last sub-tab of "Eigenschaften" (opened again by that tab).
    pub props_section: Option<Section>,
    /// Show all languages in the names card, not only those with a text and the UI language.
    show_all_names: bool,
    /// What the folder button in the header opens (loose folder or the `.ap` holding the scenario).
    pub open_path: Option<PathBuf>,
    pub msg: Msg,
    pub dialog: Option<Dialog>,
    pub loaded: bool,
    pub file: FileProps,
    /// The generation of the marks the input buffers were filled for; `None` = fill them again.
    synced: Option<u64>,
    /// (language, typed) in display order.
    names: Vec<(String, String)>,
    names_err: Option<String>,
    fields: Option<FieldsEdit>,
    fields_err: Option<String>,
    time: String,
    /// Shift the trains along with the scenario start time: the box as shown.
    shift_trains: bool,
    /// The box as the user clicked it; `None` = it sets itself for a later scenario start.
    shift_choice: Option<bool>,
    /// Why the times of the trains cannot follow the marks, as of this generation of the marks.
    time_check: Option<(u64, Option<String>)>,
    /// Search text of the weather dropdown.
    weather_filter: String,
    pub consists: Option<Vec<ScenarioConsist>>,
    pub consists_pending: Option<Slot<(Vec<ScenarioConsist>, ts_core::scenario_details::ScenarioExtras)>>,
    /// Vehicle details and work order of the loaded consists (read together with them).
    pub extras: ts_core::scenario_details::ScenarioExtras,
    /// The open "Details" window of a vehicle and the "Arbeitsauftrag" window.
    pub details: Option<crate::scenario_details_view::Details>,
    pub orders_open: bool,
    pub consists_err: Option<String>,
    /// Selected consist (`ScenarioConsist::index`, 1-based) and vehicles (`ScenarioVehicle::pos`, 1-based; several with
    /// Ctrl/Shift), with the vehicle a Shift click extends from.
    pub consist_sel: Option<usize>,
    pub vehicles_sel: std::collections::BTreeSet<usize>,
    pub vehicle_anchor: Option<usize>,
    /// Distinct missing vehicle blueprints of the loaded consists (`None` until consists and asset index are there).
    pub missing: Option<Vec<ts_core::vehicle_swap::MissingGroup>>,
    /// The file before the last swap and the message of that swap: "Rückgängig" in the message bar.
    pub undo: Option<(sp::ScenarioSnapshot, String)>,
    /// Marks, scope, folded runs and replacement list of the "Fahrzeuge" tab.
    pub ws: crate::scenario_workspace::WsState,
    /// The "Fahrplan" tab.
    pub timetable: crate::timetable_view::TimetableUi,
    /// Read the consists again on the next frame.
    pub reload_consists: bool,
    /// "Neu laden": read the installed assets again too (a vehicle may have been installed just now).
    pub rescan_assets: bool,
    items: Option<Vec<si::ItemRow>>,
    items_pending: Option<Slot<Vec<si::ItemRow>>>,
}

/// The marks for the start time `t` typed into the card, `file` being the one in the file. The trains move along
/// as the user clicked (`choice`), else only when the scenario starts later: the computer trains' times would otherwise
/// easily lie before the start.
fn mark_start(m: &mut ScenarioMarks, file: f32, t: f32, choice: Option<bool>, toggled: bool) {
    let old = m.props.start.unwrap_or(file);
    m.props.start = (t != file).then_some(t);
    let card = m.ops.iter().find_map(|o| match o {
        TrainOp::Shift { secs, card: true, .. } => Some(*secs),
        _ => None,
    });
    let secs = if !choice.unwrap_or(t > file) {
        0
    } else {
        match card {
            Some(card) if !toggled => card + (t - old).round() as i64,
            _ => (t - file).round() as i64 - m.shifted_with_start(),
        }
    };
    m.set_card_shift(secs);
}

/// The number fields with their label and the values they allow.
const NUMBERS: [(&str, std::ops::RangeInclusive<i32>); 4] = [("Dauer", 0..=100_000), ("Tag", 1..=31), ("Monat", 1..=12), ("Jahr", 1..=9999)];

/// The names the single "Name" field stands for.
const NAME_LANGS: [&str; 5] = ["English", "French", "Italian", "German", "Spanish"];

/// The first filled of [`NAME_LANGS`] among `names`.
fn first_name(names: &[(String, String)]) -> String {
    NAME_LANGS.iter().filter_map(|l| names.iter().find(|(x, t)| x == l && !t.is_empty())).map(|(_, t)| t.clone()).next().unwrap_or_default()
}

impl EditState {
    /// The label of a field whose changed text cannot be written (saving waits for it to be corrected).
    pub(crate) fn invalid_field(&self) -> Option<String> {
        // the buffers are filled when "Eigenschaften" is first shown; until then nothing was typed
        self.synced?;
        if let (Some(fe), Some(f)) = (&self.fields, &self.file.fields) {
            let typed = [(&fe.duration, f.duration_mins), (&fe.day, f.day), (&fe.month, f.month), (&fe.year, f.year)];
            for ((label, range), (text, file)) in NUMBERS.into_iter().zip(typed) {
                let text = text.trim();
                if text != file.to_string() && !text.parse().is_ok_and(|n| range.contains(&n)) {
                    return Some(tr(label));
                }
            }
        }
        let file_time = self.file.start.map(sp::format_clock).unwrap_or_default();
        (self.file.fields.is_some() && self.time != file_time && sp::parse_clock(&self.time).is_none()).then(|| tr("Startzeit"))
    }

    /// Fills the input buffers from the file and the marks `m`, unless they are of this `generation` already.
    fn sync(&mut self, m: &PropsMarks, generation: u64) {
        if self.synced == Some(generation) {
            return;
        }
        self.synced = Some(generation);
        self.names = self.file.names.iter().map(|(l, t)| (l.clone(), m.names.get(l).unwrap_or(t).clone())).collect();
        self.fields = self.file.fields.as_ref().map(|f| FieldsEdit {
            name: if m.names.is_empty() { f.display_name.clone() } else { first_name(&self.names) },
            description: m.description.clone().unwrap_or_else(|| f.description.clone()),
            briefing: m.briefing.clone().unwrap_or_else(|| f.briefing.clone()),
            author: m.author.clone().unwrap_or_else(|| f.author.clone()),
            duration: m.duration.unwrap_or(f.duration_mins).to_string(),
            day: m.day.unwrap_or(f.day).to_string(),
            month: m.month.unwrap_or(f.month).to_string(),
            year: m.year.unwrap_or(f.year).to_string(),
        });
        self.time = m.start.or(self.file.start).map(sp::format_clock).unwrap_or_default();
    }
}

impl App {
    /// Reads names, fields, start time, season, weather and class of the scenario into the edit state.
    pub(crate) fn load_scenario_edit(&self, ed: &mut EditState, folder: &str) {
        let route_dir = self.route_dir();
        ed.loaded = true;
        ed.synced = None;
        ed.time_check = None;
        ed.shift_trains = false;
        ed.shift_choice = None;
        ed.open_path = ts_core::open_path::scenario_open_paths(&route_dir, &[folder.to_string()]).remove(folder);
        ed.file = FileProps::default();
        ed.names_err = None;
        match sf::read_names(&route_dir, folder) {
            Ok(map) => {
                let mut order: Vec<&str> = vec![self.language.as_str()];
                order.extend(ts_core::LANGUAGES.iter().copied().filter(|l| *l != self.language));
                ed.file.names = order.into_iter().filter(|l| ts_core::LANGUAGES.contains(l)).map(|l| (l.to_string(), map.get(l).cloned().unwrap_or_default())).collect();
            }
            Err(e) => ed.names_err = Some(tf("Lesen fehlgeschlagen: {}", &[&e])),
        }
        match sf::read_fields_in(&route_dir, folder) {
            Ok(v) => {
                ed.file.fields = Some(v);
                ed.fields_err = None;
            }
            Err(e) => ed.fields_err = Some(tf("Lesen fehlgeschlagen: {}", &[&e])),
        }
        let xml = std::fs::read_to_string(route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml")).unwrap_or_default();
        ed.file.start = sp::start_time(&xml);
        ed.file.time_base = ed.file.start.or_else(|| sf::scenario_start(&route_dir, folder));
        ed.file.season = sp::season(&xml);
        ed.file.class = sp::scenario_class(&xml);
        ed.file.weather = ts_core::weather::route_weather(&xml);
    }

    /// Marks a value of the scenario; the input buffers stay as typed.
    fn mark_prop(st: &mut ScenUi, tag: &str, f: impl FnOnce(&mut PropsMarks)) {
        st.ed.ws.pend.change(Some(tag), |m| f(&mut m.props));
        st.ed.synced = Some(st.ed.ws.pend.generation());
    }

    /// The tab "Eigenschaften": its sub-tabs and the cards of the chosen one (scrolling on their own).
    pub(crate) fn properties_tab(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, sc: &ts_core::tools::ScenarioEntry) {
        let mut save = false;
        ui.horizontal(|ui| {
            for (s, label) in Section::PROPERTIES {
                if theme::tab_text(ui, &tr(label), None, st.ed.section == s).clicked() && st.ed.section != s {
                    st.ed.section = s;
                    st.ed.props_section = Some(s);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                save = crate::scenario_pending::save_controls(ui, &mut st.ed.ws.pend);
            });
        });
        if save {
            self.start_save(st, folder, None);
        }
        let generation = st.ed.ws.pend.generation();
        let marks = st.ed.ws.pend.swaps().scenario().props.clone();
        st.ed.sync(&marks, generation);
        ui.add_space(8.0);
        // a running save drops every mark when it is done: nothing can be marked meanwhile
        if st.ed.ws.pend.is_saving() {
            ui.disable();
        }
        egui::ScrollArea::vertical().id_salt(("props", st.ed.section as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            match st.ed.section {
                Section::General => self.section_general(ui, st, folder),
                Section::Weather => self.section_weather(ui, st, &sc.class),
                Section::Trains => self.section_train_actions(ui, st, folder, &sc.name),
                Section::File => {
                    self.section_file(ui, st, folder, &sc.class);
                    self.section_items(ui, st, folder);
                }
                Section::Vehicles | Section::Timetable => {}
                #[cfg(feature = "dev")]
                Section::Map => {}
            }
        });
    }

    /// The open window of an action of the scenario; runs it on OK.
    pub(crate) fn editor_dialogs(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, sc: &ts_core::tools::ScenarioEntry) {
        self.details_windows(ui, st);
        // the open dialog
        let route_dir = self.route_dir();
        let answer = match &mut st.ed.dialog {
            None => None,
            Some(Dialog::SaveCopyAs(name, overwrite)) => crate::scenario_saves_view::save_as_dialog(ui.ctx(), name, overwrite, crate::scenario_saves_view::copy_exists(&route_dir, folder, name)),
            Some(Dialog::RestoreCopy(_, name)) => crate::scenario_saves_view::restore_dialog(ui.ctx(), name),
            Some(Dialog::DeleteCopy(_, name)) => crate::scenario_saves_view::delete_dialog(ui.ctx(), name),
            Some(Dialog::Train(t)) => self.train_dialog(ui, t, folder),
            Some(Dialog::RestoreProps) => dialog(ui.ctx(), &tr("Sicherung wiederherstellen?"), &tr("Stellt ScenarioProperties.xml aus der einmaligen Sicherung wieder her (Zeit, Jahreszeit, Wetter, Klasse, Texte). Der jetzige Stand wird vorher als .bak1, .bak2 … gesichert."), &tr("Wiederherstellen"), true, |_| {}),
            Some(Dialog::DeleteSave) => dialog(ui.ctx(), &tr("Spielstand löschen?"), &tr("CurrentSave.bin dieses Szenarios wird gelöscht."), &tr("Löschen"), true, |_| {}),
            Some(Dialog::ReplaceSave(src)) => dialog(ui.ctx(), &tr("Spielstand ersetzen?"), &tr("CurrentSave.bin dieses Szenarios wird durch die gewählte Datei ersetzt. Der bisherige Spielstand wird vorher als CurrentSave.bin.bak (oder .bak1 …) gesichert."), &tr("Ersetzen"), true, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(src).hint_text(tr("Datei, die CurrentSave.bin ersetzen soll")).desired_width(420.0));
                    crate::pick::file(ui, src, &["bin"]);
                });
            }),
            Some(Dialog::DeleteScenario) => dialog(ui.ctx(), &tf("Szenario «{}» löschen?", &[&sc.name]), &tr("Der Ordner wird endgültig gelöscht."), &tr("Löschen"), true, |_| {}),
        };
        match answer {
            Some(false) => st.ed.dialog = None,
            Some(true) => {
                if let Some(d) = st.ed.dialog.take() {
                    self.run_dialog(st, folder, d);
                }
            }
            None => {}
        }
    }

    fn run_dialog(&mut self, st: &mut ScenUi, folder: &str, d: Dialog) {
        let route_dir = self.route_dir();
        match d {
            Dialog::Train(t) => self.run_train(st, folder, t),
            d @ (Dialog::SaveCopyAs(..) | Dialog::RestoreCopy(..) | Dialog::DeleteCopy(..)) => st.ed.msg = to_msg(crate::scenario_saves_view::run_save_dialog(&route_dir, folder, d)),
            Dialog::RestoreProps => {
                let f = route_dir.join("Scenarios").join(folder).join("ScenarioProperties.xml");
                st.ed.msg = Some(match ts_core::tools::restore_from_bak(&f) {
                    Ok(true) => (tr("ScenarioProperties.xml aus .bak wiederhergestellt."), true),
                    Ok(false) => (tr("Keine .bak vorhanden: nichts geändert."), false),
                    Err(e) => (tf("Wiederherstellen fehlgeschlagen: {}", &[&e]), false),
                });
                st.ed.undo = None;
                self.reload_scenario(st);
            }
            Dialog::DeleteSave => {
                st.ed.msg = Some(match ts_core::savefile::delete_current_save(&route_dir, folder) {
                    Ok(true) => (tr("Spielstand gelöscht."), true),
                    Ok(false) => (tr("Es gab keinen Spielstand."), false),
                    Err(e) => (tf("Löschen fehlgeschlagen: {}", &[&e]), false),
                });
            }
            Dialog::ReplaceSave(src) => {
                st.ed.msg = to_msg(if src.trim().is_empty() {
                    Err(tr("Bitte die Datei angeben, die CurrentSave.bin ersetzen soll."))
                } else {
                    ts_core::savefile::replace_current_save(&route_dir, folder, std::path::Path::new(src.trim())).map(|()| tr("Spielstand ersetzt.")).map_err(|e| tf("Ersetzen fehlgeschlagen: {}", &[&e]))
                });
            }
            Dialog::DeleteScenario => match delete_scenario(&route_dir, folder) {
                Ok(()) => {
                    self.scenarios = list_scenarios(&route_dir, &self.language);
                    st.page = Page::List;
                    st.ed = EditState::default();
                    st.ticked.remove(folder);
                    st.msg = Some((tf("Szenario {} gelöscht.", &[&folder]), true));
                }
                Err(e) => st.ed.msg = Some((tf("Löschen fehlgeschlagen: {}", &[&e]), false)),
            },
        }
    }

    fn section_general(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, _folder: &str) {
        theme::titled_card(ui, &tr("Namen"), &tr("Anzeigename je Sprache; leer = Sprache leeren. Liegt das Szenario nur in einer .ap-Datei, legt „Speichern“ eine lose Überschreibungskopie Scenarios\\<id>\\ScenarioProperties.xml im Routenordner an (die .ap bleibt unverändert)."), |ui| {
            if let Some(e) = &st.ed.names_err {
                ui.colored_label(BAD, e);
                return;
            }
            // languages with a text (saved or typed) and the UI language; the empty rest folded away
            let ui_lang = self.language.clone();
            let filled: Vec<bool> = st.ed.names.iter().zip(&st.ed.file.names).map(|((l, t), (_, o))| *l == ui_lang || !o.trim().is_empty() || !t.trim().is_empty()).collect();
            let hidden = filled.iter().filter(|x| !**x).count();
            let show_all = st.ed.show_all_names;
            let mut changed = None;
            egui::Grid::new("scen_names").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                for (i, n) in st.ed.names.iter_mut().enumerate() {
                    if !show_all && !filled.get(i).copied().unwrap_or(true) {
                        continue;
                    }
                    ui.label(n.0.as_str());
                    if ui.add(egui::TextEdit::singleline(&mut n.1).desired_width(480.0)).changed() {
                        changed = Some(n.clone());
                    }
                    ui.end_row();
                }
            });
            if let Some((lang, text)) = changed {
                let unchanged = st.ed.file.names.iter().any(|(l, t)| *l == lang && *t == text);
                Self::mark_prop(st, &format!("name:{lang}"), |m| {
                    if unchanged {
                        m.names.remove(&lang);
                    } else {
                        m.names.insert(lang, text);
                    }
                });
                if let Some(fe) = &mut st.ed.fields {
                    fe.name = first_name(&st.ed.names);
                }
            }
            if hidden > 0 {
                let label = if show_all { tr("− weniger Sprachen") } else { tf("+ weitere Sprachen ({})", &[&hidden]) };
                if ui.add(egui::Button::new(RichText::new(label).color(ACCENT).size(12.5)).frame(false)).clicked() {
                    st.ed.show_all_names = !show_all;
                }
            }
        });

        theme::titled_card(ui, &tr("Texte, Dauer und Datum"), &tr("Name, Beschreibung, Briefing, Autor, Dauer und Startdatum stehen in ScenarioProperties.xml (nur lose Dateien). Name, Beschreibung und Briefing gelten für Englisch/Französisch/Italienisch/Deutsch/Spanisch, der Autor für alle Sprachen."), |ui| {
            if let Some(e) = &st.ed.fields_err {
                ui.colored_label(BAD, e);
            }
            let Some(fe) = &mut st.ed.fields else { return };
            // which field changed (only one can per frame)
            let mut changed = "";
            let mut edit = |ui: &mut egui::Ui, id: &'static str, e: egui::TextEdit| {
                let r = ui.add(e);
                if r.changed() {
                    changed = id;
                }
                r
            };
            egui::Grid::new("scen_fields").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label(tr("Name"));
                edit(ui, "name", egui::TextEdit::singleline(&mut fe.name).desired_width(480.0)).on_hover_text(tr("Setzt alle fünf Sprachen auf denselben Text. Einzelne Sprachen bearbeitest du in der Karte „Namen“."));
                ui.end_row();
                ui.label(tr("Beschreibung"));
                edit(ui, "description", egui::TextEdit::multiline(&mut fe.description).desired_width(480.0).desired_rows(3));
                ui.end_row();
                ui.label(tr("Briefing"));
                edit(ui, "briefing", egui::TextEdit::multiline(&mut fe.briefing).desired_width(480.0).desired_rows(6));
                ui.end_row();
                ui.label(tr("Autor"));
                edit(ui, "author", egui::TextEdit::singleline(&mut fe.author).desired_width(480.0));
                ui.end_row();
                ui.label(tr("Dauer (Minuten)"));
                edit(ui, "duration", egui::TextEdit::singleline(&mut fe.duration).desired_width(80.0));
                ui.end_row();
                ui.label(tr("Datum (Tag / Monat / Jahr)"));
                ui.horizontal(|ui| {
                    edit(ui, "day", egui::TextEdit::singleline(&mut fe.day).desired_width(56.0));
                    edit(ui, "month", egui::TextEdit::singleline(&mut fe.month).desired_width(56.0));
                    edit(ui, "year", egui::TextEdit::singleline(&mut fe.year).desired_width(80.0));
                });
                ui.end_row();
            });
            if let Some(f) = st.ed.invalid_field() {
                ui.colored_label(BAD, tf("Ungültige Eingabe: {}", &[&f]));
            }
            if !changed.is_empty() {
                Self::mark_field(st, changed);
            }
        });
    }

    /// Marks the value typed into field `id` of the texts card; back to the file's value removes the mark. A number
    /// that cannot be written keeps the mark as it was (and blocks saving).
    fn mark_field(st: &mut ScenUi, id: &str) {
        let (Some(fe), Some(file)) = (&st.ed.fields, &st.ed.file.fields) else { return };
        let text = |t: &str, old: &str| (t != old).then(|| t.to_string());
        let number = |t: &str, old: i32, i: usize| t.trim().parse::<i32>().ok().filter(|n| *n == old || NUMBERS[i].1.contains(n)).map(|n| (n != old).then_some(n));
        match id {
            "name" => {
                let name = fe.name.clone();
                let same = name == file.display_name;
                let names = st.ed.file.names.clone();
                for n in st.ed.names.iter_mut().filter(|n| NAME_LANGS.contains(&n.0.as_str())) {
                    n.1 = if same { names.iter().find(|x| x.0 == n.0).map(|x| x.1.clone()).unwrap_or_default() } else { name.clone() };
                }
                Self::mark_prop(st, id, |m| {
                    for l in NAME_LANGS {
                        if same || names.iter().any(|(x, t)| x == l && *t == name) {
                            m.names.remove(l);
                        } else {
                            m.names.insert(l.to_string(), name.clone());
                        }
                    }
                });
            }
            "description" => {
                let v = text(&fe.description, &file.description);
                Self::mark_prop(st, id, |m| m.description = v);
            }
            "briefing" => {
                let v = text(&fe.briefing, &file.briefing);
                Self::mark_prop(st, id, |m| m.briefing = v);
            }
            "author" => {
                let v = text(fe.author.trim(), &file.author);
                Self::mark_prop(st, id, |m| m.author = v);
            }
            "duration" => {
                if let Some(v) = number(&fe.duration, file.duration_mins, 0) {
                    Self::mark_prop(st, id, |m| m.duration = v);
                }
            }
            "day" => {
                if let Some(v) = number(&fe.day, file.day, 1) {
                    Self::mark_prop(st, id, |m| m.day = v);
                }
            }
            "month" => {
                if let Some(v) = number(&fe.month, file.month, 2) {
                    Self::mark_prop(st, id, |m| m.month = v);
                }
            }
            "year" => {
                if let Some(v) = number(&fe.year, file.year, 3) {
                    Self::mark_prop(st, id, |m| m.year = v);
                }
            }
            _ => {}
        }
    }

    /// Marks the start time typed into the card and, if the box says so, the same shift of all train starts.
    /// `toggled` = the checkbox was clicked.
    fn mark_start_time(st: &mut ScenUi, toggled: bool) {
        let Some(file) = st.ed.file.start else { return };
        // the file's own text stays unmarked (it may not survive the trip through HH:MM:SS)
        let t = if st.ed.time == sp::format_clock(file) { Some(file) } else { sp::parse_clock(&st.ed.time) };
        let Some(t) = t else { return };
        let choice = st.ed.shift_choice;
        st.ed.ws.pend.change(Some(if toggled { "start-toggle" } else { "start" }), |m| mark_start(m, file, t, choice, toggled));
        st.ed.synced = Some(st.ed.ws.pend.generation());
    }

    fn section_weather(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, class: &str) {
        self.ensure_weather(false);
        // only names can change in a scenario that lies in an .ap
        let loose = st.ed.file.fields.is_some();
        let marks = st.ed.ws.pend.swaps().scenario().clone();
        theme::titled_card(ui, &tr("Startzeit und Jahreszeit"), &tr("Stehen in ScenarioProperties.xml (nur lose Dateien)."), |ui| {
            if let (false, Some(e)) = (loose, &st.ed.fields_err) {
                ui.colored_label(BAD, e);
            }
            ui.add_enabled_ui(loose, |ui| {
                st.ed.shift_trains = match marks.props.start {
                    Some(_) => marks.has_card_shift(),
                    None => st.ed.shift_choice.unwrap_or(false),
                };
                let mut time_changed = false;
                let mut season = None;
                egui::Grid::new("scen_time").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label(tr("Startzeit"));
                    time_changed = ui.add(egui::TextEdit::singleline(&mut st.ed.time).desired_width(90.0).hint_text("HH:MM")).changed();
                    ui.end_row();
                    ui.label(tr("Jahreszeit"));
                    let shown = marks.props.season.as_ref().or(st.ed.file.season.as_ref()).and_then(|x| sp::SEASONS.iter().position(|y| y == x));
                    egui::ComboBox::from_id_salt("scen_season").selected_text(shown.map(|i| tr(SEASON_NAMES[i])).unwrap_or_default()).show_ui(ui, |ui| {
                        for (i, name) in SEASON_NAMES.iter().enumerate() {
                            if ui.selectable_label(shown == Some(i), tr(name)).clicked() {
                                season = Some(sp::SEASONS[i].to_string());
                            }
                        }
                    });
                    ui.end_row();
                });
                let toggled = ui
                    .checkbox(&mut st.ed.shift_trains, tr("Züge und Fahrpläne um die Differenz mitverschieben"))
                    .on_hover_text(tr("Aus: KI-Züge behalten ihre Uhrzeiten, der Spielerfahrplan wandert mit dem Szenariostart. An: Verschiebt die Startzeiten aller Züge (Scenario.bin) um dieselbe Differenz, alle Fahrpläne wandern mit."))
                    .changed();
                if toggled {
                    st.ed.shift_choice = Some(st.ed.shift_trains);
                }
                let later = marks.props.start.zip(st.ed.file.start).is_some_and(|(t, file)| t > file);
                if st.ed.shift_choice.is_none() && later && marks.has_card_shift() {
                    ui.label(RichText::new(tr("Von selbst gesetzt, weil der Szenariostart später liegt: KI-Zeiten könnten sonst vor dem Start liegen.")).color(MUTED));
                }
                if let Some(f) = st.ed.invalid_field().filter(|f| *f == tr("Startzeit")) {
                    ui.colored_label(BAD, tf("Ungültige Eingabe: {}", &[&f]));
                }
                let file = st.ed.consists.clone().unwrap_or_default();
                if marks.preview(&file).iter().filter_map(|c| c.service.as_ref()).any(|s| s.start_secs < 0.0) {
                    ui.colored_label(BAD, tr("Verschieben nicht möglich: eine Zugstartzeit würde negativ."));
                }
                if time_changed || toggled {
                    Self::mark_start_time(st, toggled);
                }
                // a dry run of the write, only when the marks have changed
                let generation = st.ed.ws.pend.generation();
                if st.ed.time_check.as_ref().is_none_or(|c| c.0 != generation) && !st.ed.extras.xml.is_empty() {
                    let p = st.ed.ws.pend.swaps();
                    let why = match p.scenario().props.start.map(|_| p.check(&st.ed.extras.xml, st.ed.file.time_base)) {
                        Some(Err(Refusal::Time(why))) => Some(crate::scenario_vehicle_swap::time_refusal(why)),
                        _ => None,
                    };
                    st.ed.time_check = Some((generation, why));
                }
                if let Some((_, Some(why))) = &st.ed.time_check {
                    ui.colored_label(BAD, why);
                }
                if let Some(s) = season {
                    let old = st.ed.file.season.clone();
                    Self::mark_prop(st, "season", |m| m.season = (Some(&s) != old.as_ref()).then_some(s));
                }
            });
        });

        let mut set_weather: Option<WeatherRef> = None;
        let mut rescan = false;
        theme::titled_card(ui, &tr("Wetter"), &tr("Ändert das Wetter-Blueprint in ScenarioProperties.xml. Gelistet werden Wetterdateien aus Assets, auch aus .ap-Archiven."), |ui| {
            match &st.ed.file.weather {
                Some(c) => ui.label(RichText::new(tf("Aktuell: {} / {} / {}", &[&c.provider, &c.product, &c.id])).color(MUTED)),
                None => ui.label(RichText::new(tr("Kein Wetter-Blueprint gefunden")).color(MUTED)),
            };
            match &self.weather_list {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Wetterdateien werden gesucht …")).color(MUTED));
                    });
                }
                Some(list) if list.is_empty() => {
                    ui.label(tr("Keine Wetterdateien in Assets gefunden."));
                }
                Some(list) => {
                    let label = |w: &WeatherRef| format!("{} · {}", w.provider, w.id.rsplit(char::from(92)).next().unwrap_or("").trim_end_matches(".xml"));
                    let shown = marks.props.weather.as_ref().or(st.ed.file.weather.as_ref()).cloned();
                    ui.horizontal(|ui| {
                    ui.add_enabled_ui(loose && st.ed.file.weather.is_some(), |ui| {
                        // stays open on a click inside, for the search field
                        egui::ComboBox::from_id_salt("scen_weather").width(340.0).height(420.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).selected_text(shown.as_ref().map(label).unwrap_or_default()).show_ui(ui, |ui| {
                            let search = ui.add(egui::TextEdit::singleline(&mut st.ed.weather_filter).hint_text(tr("Suchen …")).desired_width(f32::INFINITY));
                            if ui.memory(|m| m.focused().is_none()) {
                                search.request_focus();
                            }
                            let words: Vec<String> = st.ed.weather_filter.to_lowercase().split_whitespace().map(str::to_string).collect();
                            let mut any = false;
                            for w in list.iter() {
                                let text = label(w);
                                let low = format!("{text} {}", w.product).to_lowercase();
                                if !words.iter().all(|x| low.contains(x)) {
                                    continue;
                                }
                                any = true;
                                if ui.selectable_label(shown.as_ref() == Some(w), text).clicked() {
                                    set_weather = Some(w.clone());
                                    st.ed.weather_filter.clear();
                                    ui.close();
                                }
                            }
                            if !any {
                                ui.label(RichText::new(tr("Nichts gefunden")).color(MUTED));
                            }
                        });
                    });
                    if ui.add_enabled(!self.weather_loading, egui::Button::new(tr("Neu einlesen"))).on_hover_text(tr("Liest die Wetterdateien aus Assets noch einmal, zum Beispiel nach dem Installieren.")).clicked() {
                        rescan = true;
                    }
                    if self.weather_loading {
                        ui.spinner();
                    }
                    });
                }
            }
        });
        if rescan {
            self.ensure_weather(true);
        }
        if let Some(w) = set_weather {
            let old = st.ed.file.weather.clone();
            Self::mark_prop(st, "weather", |m| m.weather = (Some(&w) != old.as_ref()).then_some(w));
        }

        theme::titled_card(ui, &tr("Szenario-Klasse"), &tr("Steht in ScenarioProperties.xml (nur lose Szenarien). Geändert wird nur die Klasse."), |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Aktuell:"));
                theme::outline_tag(ui, &class_label(class), ACCENT);
            });
            let chosen = marks.props.class.clone().unwrap_or_else(|| st.ed.file.class.clone());
            let mut pick = None;
            ui.horizontal(|ui| {
                ui.label(tr("Neue Klasse"));
                ui.add_enabled_ui(loose, |ui| {
                    egui::ComboBox::from_id_salt("scen_class").selected_text(class_label(&chosen)).show_ui(ui, |ui| {
                        for c in sp::KNOWN_CLASSES {
                            if ui.selectable_label(chosen == c, class_label(c)).clicked() {
                                pick = Some(c.to_string());
                            }
                        }
                    });
                });
            });
            if chosen != sp::STANDARD {
                ui.colored_label(WARN, tr("Andere Klassen als Standard brauchen eventuell weitere Dateien oder Einträge (z. B. Fahrplan- oder Karrieredaten), die hier nicht angelegt werden. Im Spiel noch nicht geprüft."));
            }
            if let Some(c) = pick {
                let old = st.ed.file.class.clone();
                Self::mark_prop(st, "class", |m| m.class = (c != old).then_some(c));
            }
        });
    }

    fn section_items(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str) {
        if let Some(r) = poll_slot(ui, &mut st.ed.items_pending) {
            match r {
                Ok(rows) => st.ed.items = Some(rows),
                Err(e) => st.ed.msg = Some((tf("Items auflisten fehlgeschlagen: {}", &[&e]), false)),
            }
        }
        theme::titled_card(ui, &tr("Verwendete Objekte"), &tr("Alle vom Szenario benutzten Blueprints (Provider/Product/BlueprintID), nicht nur fehlende."), |ui| {
            ui.horizontal(|ui| {
                let label = if st.ed.items.is_some() { tr("Neu auflisten") } else { tr("Auflisten") };
                if ui.add_enabled(st.ed.items_pending.is_none(), egui::Button::new(label)).clicked() {
                    let (rd, fl, serz, index) = (self.route_dir(), vec![folder.to_string()], PathBuf::from(self.railworks.trim()).join("serz64.exe"), self.index.clone());
                    st.ed.items_pending = Some(spawn_slot(move || si::items_used(&rd, &fl, &serz, &std::env::temp_dir().join("ts-tools-scen-items"), index.as_deref()).map_err(|e| e.to_string())));
                }
                if let Some(rows) = &st.ed.items {
                    if ui.button(tr("Als CSV speichern")).clicked() {
                        st.ed.msg = to_msg(self.write_out_csv("scenario_items", si::CSV_HEADER, &si::csv_rows(rows)));
                    }
                    ui.label(RichText::new(tf("{} benutzte Items", &[&rows.len()])).color(MUTED));
                }
                if st.ed.items_pending.is_some() {
                    ui.spinner();
                    ui.label(RichText::new(tr("Items werden gelesen …")).color(MUTED));
                }
            });
            if let Some(rows) = &st.ed.items {
                items_table(ui, "scen_items_one", rows);
            }
        });
    }

    fn section_file(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, class: &str) {
        let route_dir = self.route_dir();
        theme::titled_card(ui, &tr("Sicherung"), &tr("Jedes Speichern legt vorher eine nummerierte Sicherung an."), |ui| {
            // it writes at once and would pull the file from under the marks
            if ui.add_enabled(st.ed.ws.pend.swaps().is_empty(), egui::Button::new(tr("ScenarioProperties aus .bak zurück …"))).on_disabled_hover_text(tr("Erst speichern oder verwerfen")).clicked() {
                st.ed.dialog = Some(Dialog::RestoreProps);
            }
        });
        theme::titled_card(ui, &tr("Spielstand (CurrentSave.bin)"), &tr("Der laufende Spielstand dieses Szenarios."), |ui| {
            let has = ts_core::savefile::current_save(&route_dir, folder).is_some();
            ui.label(RichText::new(tr(if has { "Dieses Szenario hat einen laufenden Spielstand." } else { "Kein laufender Spielstand vorhanden." })).color(MUTED));
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(has, |ui| {
                    if ui.button(tr("Kopie in den Ausgabeordner")).clicked() {
                        let out = PathBuf::from(self.out_dir.trim());
                        st.ed.msg = to_msg(
                            ts_core::savefile::export_current_save(&route_dir, folder, &out)
                                .map(|(file, n)| tf("Spielstand kopiert ({} Bytes) nach {}", &[&n, &file.display()]))
                                .map_err(|e| tf("Kopieren fehlgeschlagen: {}", &[&e])),
                        );
                    }
                    if ui.button(RichText::new(tr("Löschen …")).color(BAD)).clicked() {
                        st.ed.dialog = Some(Dialog::DeleteSave);
                    }
                });
                if ui.button(tr("Ersetzen …")).on_hover_text(tr("Ersetzt CurrentSave.bin durch eine andere Datei.")).clicked() {
                    st.ed.dialog = Some(Dialog::ReplaceSave(String::new()));
                }
            });
            crate::scenario_saves_view::saves_block(ui, st, &route_dir, folder, has);
        });
        theme::titled_card(ui, &tr("Als Standard setzen"), &tr("Karriere- und Fahrplan-Szenarien lassen sich als Standard-Szenario umstellen."), |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Aktuell:"));
                theme::outline_tag(ui, &class_label(class), ACCENT);
                let marked = st.ed.ws.pend.swaps().scenario().props.class.clone().unwrap_or_else(|| st.ed.file.class.clone());
                let can = st.ed.file.fields.is_some() && matches!(marked.as_str(), "eCareerScenarioClass" | "eTimetableScenarioClass");
                if ui.add_enabled(can, egui::Button::new(tr("Zum Standard machen"))).clicked() {
                    let old = st.ed.file.class.clone();
                    Self::mark_prop(st, "class", |m| m.class = (old != sp::STANDARD).then(|| sp::STANDARD.to_string()));
                }
            });
        });
        theme::titled_card(ui, &tr("Szenario löschen"), &tr("Löscht den Szenario-Ordner endgültig (nur lose Szenarien)."), |ui| {
            if theme::danger_button(ui, &tr("Szenario löschen …")).clicked() {
                st.ed.dialog = Some(Dialog::DeleteScenario);
            }
        });
    }
}

#[cfg(test)]
mod invalid_field_tests {
    use super::*;

    #[test]
    fn a_tab_never_shown_has_no_invalid_field() {
        let mut ed = EditState::default();
        ed.file.start = Some(3600.0);
        ed.file.fields = Some(Default::default());
        assert_eq!(ed.invalid_field(), None, "saving vehicle changes must not wait for an empty buffer");
        ed.sync(&PropsMarks::default(), 0);
        assert_eq!(ed.invalid_field(), None);
        ed.time = "25:00".into();
        assert!(ed.invalid_field().is_some());
    }
}

#[cfg(test)]
mod start_box_tests {
    use super::*;

    /// The step the trains are moved by after typing `t` with the file at 08:00.
    fn step(m: &mut ScenarioMarks, t: f32, choice: Option<bool>, toggled: bool) -> i64 {
        mark_start(m, 28800.0, t, choice, toggled);
        m.ops.iter().map(|o| if let TrainOp::Shift { secs, card: true, .. } = o { *secs } else { 0 }).sum()
    }

    #[test]
    fn the_box_sets_itself_for_a_later_start_only() {
        let mut m = ScenarioMarks::default();
        assert_eq!(step(&mut m, 29400.0, None, false), 600);
        assert_eq!(step(&mut m, 30000.0, None, false), 1200);
        assert_eq!(step(&mut m, 28200.0, None, false), 0);
        assert_eq!(step(&mut m, 29400.0, None, false), 600, "later again: the whole difference");
        assert_eq!(step(&mut m, 28800.0, None, false), 0);
        assert!(m.is_empty());
    }

    #[test]
    fn a_click_on_the_box_counts() {
        let mut m = ScenarioMarks::default();
        assert_eq!(step(&mut m, 29400.0, None, false), 600);
        assert_eq!(step(&mut m, 29400.0, Some(false), true), 0);
        assert_eq!(step(&mut m, 30000.0, Some(false), false), 0);
        assert_eq!(step(&mut m, 28200.0, Some(true), true), -600);
        assert_eq!(step(&mut m, 27600.0, Some(true), false), -1200);
    }
}
