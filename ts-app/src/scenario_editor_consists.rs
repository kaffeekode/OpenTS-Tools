//! The trains of the open scenario: reading the consists of `Scenario.bin`, the actions on one consist, one vehicle
//! and all trains (sub-tab "Züge-Aktionen") and their windows. Every action only marks its change
//! (`ts_core::scenario_marks`); "Speichern" writes them. Only "Consist speichern" (a text file next to the program)
//! acts at once.
//!
//! Consist and vehicle numbers passed to the core are 1-based: `ScenarioConsist::index` and `ScenarioVehicle::pos`.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_view::Dialog;
use crate::scenario_list_view::{dialog, poll_slot, spawn_slot, to_msg, ScenUi, Slot};
use crate::theme::{self, *};
use ts_core::scenario_consists::{self as scc, SavedConsist, ScenarioConsist, ScenarioVehicle, VehicleKind};
use ts_core::scenario_marks::{signature, ScenarioMarks, TrainOp};
use ts_core::vehicle_swap as vs;

/// An action on the trains, with its input.
pub(crate) enum Train {
    Rename(String),
    Delete,
    StartTime(String),
    Trigger(String),
    ServiceClass,
    /// Source scenario folder, its consist number (text), the source's consists and XML once loaded.
    Transfer(Option<String>, String, Option<Source>, Option<Slot<Source>>),
    Flip,
    Duplicate,
    Number(String),
    /// Minutes, shift the train start times, shift the scenario start time.
    ShiftAll(String, bool, bool),
    /// Minutes, start speed (mph), only the player train.
    EditTrains(String, String, bool),
    DeleteEmpty,
    Unload,
    /// Make the selected consist the player's.
    SetPlayer,
    /// Set the service class of the selected train (text of the number).
    SetClass(String),
    /// Delete one vehicle: consist number, vehicle position, label and expected blueprint.
    Load,
    /// Load (true) or unload (false) only the selected vehicle.
    LoadOne(bool),
    /// Make a locomotive of the player's consist the driven one: consist number, vehicle position.
    Drive(usize, usize),
    /// Save the selected loose consist: name, overwrite an existing file.
    SaveConsist(String, bool),
    /// Insert a saved consist into the scenario.
    InsertSaved(SavedPick),
}

/// The consists of a source scenario and its converted XML (the block taken over is cut from it when marked).
pub(crate) type Source = (Vec<ScenarioConsist>, Arc<String>);

/// The state of the window "Gespeicherten Consist einfügen".
pub(crate) struct SavedPick {
    list: Vec<(PathBuf, SavedConsist)>,
    sel: Option<usize>,
    /// The entry whose delete button was pressed and waits for the second click.
    confirm: Option<usize>,
    err: Option<String>,
}

impl SavedPick {
    pub(crate) fn new() -> Self {
        SavedPick { list: scc::list_saved_consists(&saved_consists_dir()), sel: None, confirm: None, err: None }
    }
}

/// The folder of the saved consists: `saved_consists` next to the program.
pub(crate) fn saved_consists_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default().join("saved_consists")
}

/// The note every new command carries.
fn untested() -> String {
    tr("Im Spiel noch nicht geprüft.")
}

/// Entries of the train menu (right click on a train): make it the player's train, save it.
pub(crate) fn train_menu_more(ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, mark: bool) {
    let engine = c.vehicles.iter().any(|v| v.kind == VehicleKind::Engine);
    let can_drive = c.has_driver && !c.is_player && engine;
    let why = if c.is_player {
        tr("Das ist schon der Spielerzug.")
    } else if !c.has_driver {
        tr("Dieser Consist hat keinen Fahrer (loser Consist).")
    } else {
        tr("Dieser Consist hat keine Lok.")
    };
    let tip = format!("{} {}", tr("Setzt PlayerDriver dieses Fahrers auf 1 und bei allen anderen Fahrern auf 0; ScenarioProperties.xml bleibt unverändert."), untested());
    if ui.add_enabled(mark && can_drive, egui::Button::new(tr("Spielerzug setzen"))).on_hover_text(tip).on_disabled_hover_text(why).clicked() {
        // no confirmation: it is only marked
        st.ed.dialog = Some(Dialog::Train(Train::SetPlayer));
        ui.close();
    }
    // the file does not hold a replacing train yet
    let can_save = !c.has_driver && !c.vehicles.is_empty() && st.ed.ws.pend.swaps().scenario().replacement(c.index).is_none();
    let tip = format!("{} {}", tr("Speichert diesen losen Consist sofort als Textdatei (so wie er jetzt in der Datei steht, ohne Vormerkungen), um ihn später in ein Szenario derselben Strecke einzufügen."), untested());
    let r = ui.add_enabled(can_save, egui::Button::new(tr("Consist speichern …"))).on_hover_text(tip).on_disabled_hover_text(tr("Nur lose Consists (ohne Fahrer) mit Fahrzeugen lassen sich speichern: Fahrplan und Befehle eines Fahrers gehören zu seinem Szenario."));
    if r.clicked() {
        st.ed.dialog = Some(Dialog::Train(Train::SaveConsist(consist_title(c).0, false)));
        ui.close();
    }
}

/// Entry of the train menu next to "Service Class auf 0": set any class.
pub(crate) fn train_menu_class(ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, mark: bool) {
    let tip = format!("{} {}", tf("Setzt ServiceClass des gewählten Consists auf eine Zahl von 0 bis {}.", &[&scc::MAX_SERVICE_CLASS]), untested());
    let r = ui.add_enabled(mark && c.service.is_some(), egui::Button::new(tr("Service Class setzen …"))).on_hover_text(tip).on_disabled_hover_text(tr("Dieser Consist hat keinen Fahrer."));
    if r.clicked() {
        st.ed.dialog = Some(Dialog::Train(Train::SetClass(c.service.as_ref().map(|s| s.class_code.to_string()).unwrap_or_default())));
        ui.close();
    }
}

/// Entries of the vehicle menu (right click on a vehicle): load or unload this one vehicle, delete it.
pub(crate) fn vehicle_menu_load(ui: &mut egui::Ui, act: &mut Option<Train>) {
    let tip = |t: &str| format!("{} {}", tr(t), untested());
    if ui.button(tr("Beladen")).on_hover_text(tip("Setzt IsPreLoaded dieses Fahrzeugs auf an. Den Füllstand bestimmt im Spiel der Blueprint.")).clicked() {
        *act = Some(Train::LoadOne(true));
        ui.close();
    }
    if ui.button(tr("Entladen")).on_hover_text(tip("Setzt IsPreLoaded dieses Fahrzeugs auf aus (Füllstand bleibt).")).clicked() {
        *act = Some(Train::LoadOne(false));
        ui.close();
    }
}

/// Entries of the vehicle menu (right click on a vehicle): make this loco the driven one, delete this one vehicle.
/// `replacement`: the vehicle is marked to be replaced, `true` when the new one can be driven.
pub(crate) fn vehicle_menu_more(ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, v: &ScenarioVehicle, replacement: Option<bool>) {
    let why = if !c.is_player {
        Some(tr("Nur im Spielerzug wählbar."))
    } else if !replacement.unwrap_or(v.kind == VehicleKind::Engine) {
        Some(tr("Nur Loks lassen sich als gefahrene Lok setzen."))
    } else {
        None
    };
    let tip = format!("{} {}", tr("Setzt DriverEngineIndex des Spielerzugs auf diese Lok (gezählt werden nur Loks, ab 0)."), untested());
    let r = ui.add_enabled(why.is_none(), egui::Button::new(tr("Als gefahrene Lok setzen"))).on_hover_text(tip).on_disabled_hover_text(why.unwrap_or_default());
    if r.clicked() {
        // no confirmation: it is only marked
        st.ed.dialog = Some(Dialog::Train(Train::Drive(c.index, v.pos)));
        ui.close();
    }
}

/// The file name of a blueprint without folders and `.xml` (any case).
pub(crate) fn blueprint_stem(bp: &ts_core::route::BlueprintRef) -> &str {
    let file = bp.id.rsplit(['\\', '/']).next().unwrap_or("");
    let cut = file.len().saturating_sub(4);
    match file.get(cut..) {
        Some(ext) if cut > 0 && ext.eq_ignore_ascii_case(".xml") => &file[..cut],
        _ => file,
    }
}

/// The title of a train: its service name, or for a train without one the file name of its first vehicle and how many
/// more follow (`("NS_1500_Geel-Grijs", Some(7))`); "(ohne Namen)" only for an empty train.
pub(crate) fn consist_title(c: &ScenarioConsist) -> (String, Option<usize>) {
    if let Some(n) = c.service.as_ref().map(|s| s.name.clone()).filter(|n| !n.is_empty()) {
        return (n, None);
    }
    match c.vehicles.first() {
        Some(v) => (blueprint_stem(&v.blueprint).to_string(), (c.vehicles.len() > 1).then(|| c.vehicles.len() - 1)),
        None => (tr("(ohne Namen)"), None),
    }
}

/// "3 · Service name", or "3 · NS_1500_Geel-Grijs +7" for a train without a service name (see [`consist_title`]).
pub(crate) fn consist_label(c: &ScenarioConsist) -> String {
    match consist_title(c) {
        (t, Some(more)) => format!("{} · {t} +{more}", c.index),
        (t, None) => format!("{} · {t}", c.index),
    }
}

impl App {
    fn start_consist_load(st: &mut ScenUi, rw: &std::path::Path, route_dir: &std::path::Path, folder: &str) {
        let (dir, f, serz) = (route_dir.to_path_buf(), folder.to_string(), rw.join("serz64.exe"));
        st.ed.consists = None;
        st.ed.consists_err = None;
        st.ed.consists_pending = Some(spawn_slot(move || ts_core::scenario_details::read_scenario_with_extras(&dir, &f, &serz, &std::env::temp_dir().join("ts-tools-scenview")).map_err(|e| e.to_string())));
        st.ed.missing = None;
    }

    /// Reads the consists of the open scenario (once, and again after a change), works out the missing vehicles once the
    /// asset index is there and keeps the list page's count in step.
    pub(crate) fn ensure_consists(&mut self, ui: &egui::Ui, st: &mut ScenUi, folder: &str) {
        let rw = PathBuf::from(self.railworks.trim());
        let route_dir = self.route_dir();
        if std::mem::take(&mut st.ed.reload_consists) {
            Self::start_consist_load(st, &rw, &route_dir, folder);
        }
        if let Some(r) = poll_slot(ui, &mut st.ed.consists_pending) {
            match r {
                Ok((list, extras)) => {
                    st.ed.extras = extras;
                    if st.ed.consist_sel.is_some_and(|c| !list.iter().any(|x| x.index == c)) {
                        st.ed.consist_sel = None;
                    }
                    st.ed.consists = Some(list);
                }
                Err(e) => st.ed.consists_err = Some(tf("Szenario lesen fehlgeschlagen: {}", &[&e])),
            }
        }
        if st.ed.consists.is_none() && st.ed.consists_pending.is_none() && st.ed.consists_err.is_none() {
            Self::start_consist_load(st, &rw, &route_dir, folder);
        }
        if st.ed.missing.is_none() {
            if let (Some(list), Some(index)) = (&st.ed.consists, self.index.as_deref()) {
                let groups = vs::missing_groups(list, |b| !vs::is_installed(b, index));
                if let Ok(mut m) = st.missing_found.lock() {
                    m.insert(folder.to_string(), Some(groups.clone()));
                }
                st.ed.missing = Some(groups);
            }
        }
    }

    /// Sub-tab "Züge-Aktionen": the actions on all trains of the scenario and the comparison with a remembered one.
    pub(crate) fn section_train_actions(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, name: &str) {
        let busy = st.ed.consists_pending.is_some();
        let loose = self.route_dir().join("Scenarios").join(folder).join("Scenario.bin").is_file();
        let mut act: Option<Train> = None;
        theme::titled_card(ui, &tr("Alle Züge"), &tr("Änderungen werden nur vorgemerkt; „Speichern“ schreibt sie (mit nummerierter Sicherung). Verweise aus Fahrplan oder Befehlen werden nicht angepasst. Aktionen für einen Zug: Rechtsklick auf den Zug im Tab „Fahrzeuge“."), |ui| {
            if !loose {
                ui.colored_label(WARN, tr("Dieses Szenario liegt nur in einer .ap-Datei: die Züge lassen sich ansehen, aber nicht ändern. Zum Ändern das Szenario zuerst entpacken."));
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!busy && loose && st.ed.consists.is_some(), |ui| {
                    if ui.button(tr("Alle Startzeiten verschieben …")).on_hover_text(tr("Verschiebt die Startzeiten aller Züge dieses Szenarios und auf Wunsch die Szenario-Startzeit um dieselben Minuten.")).clicked() {
                        st.ed.dialog = Some(Dialog::Train(Train::ShiftAll(String::new(), true, true)));
                    }
                    if ui.button(tr("Startzeit und Geschwindigkeit ändern …")).on_hover_text(tr("Die Fahrplanzeiten von KI-Zügen wandern mit ihrer Startzeit.")).clicked() {
                        st.ed.dialog = Some(Dialog::Train(Train::EditTrains(String::new(), String::new(), true)));
                    }
                    // the rules write at once: not while marks refer to the file as it is
                    if ui.add_enabled(st.ed.ws.pend.swaps().is_empty(), egui::Button::new(tr("Tauschregeln anwenden …"))).on_hover_text(tr("Wendet gespeicherte Regeln „alt → neu“ auf dieses Szenario an, mit Vorschau.")).on_disabled_hover_text(tr("Die Tauschregeln schreiben sofort: erst speichern oder verwerfen.")).clicked() {
                        st.rules = Some(crate::scenario_swap_rules::RulesDlg::new(vec![folder.to_string()]));
                    }
                    if ui.button(tr("Alle Wagen entladen")).on_hover_text(tr("Setzt bei allen Wagen IsPreLoaded auf aus (Füllstand bleibt).")).clicked() {
                        act = Some(Train::Unload);
                    }
                    if ui.button(tr("Alle Wagen beladen")).on_hover_text(format!("{} {}", tr("Setzt IsPreLoaded bei allen unbeladenen Ladungen auf an. Den Füllstand bestimmt im Spiel der Blueprint. Welche Fahrzeuge als beladbar gelten, folgt derselben Regel wie beim Entladen: jede Ladung im Szenario, auch die von Loks."), untested())).clicked() {
                        act = Some(Train::Load);
                    }
                    if ui.button(tr("Leere Consists löschen")).clicked() {
                        st.ed.dialog = Some(Dialog::Train(Train::DeleteEmpty));
                    }
                    if ui.button(tr("Gespeicherten Consist einfügen …")).on_hover_text(format!("{} {}", tr("Fügt einen mit „Consist speichern …“ gesicherten losen Consist am Ende dieses Szenarios ein."), untested())).clicked() {
                        st.ed.dialog = Some(Dialog::Train(Train::InsertSaved(SavedPick::new())));
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(st.ed.consists.is_some(), |ui| {
                    if ui.button(tr("Als CSV (mit Wagennummern)")).clicked() {
                        let rows: Vec<String> = st.ed.consists.iter().flatten().flat_map(|c| {
                            c.vehicles.iter().map(move |v| format!("{},{},{},{}", c.index, if c.is_player { "Spieler" } else if c.has_driver { "KI" } else { "-" }, v.number.replace(',', " "), v.blueprint.path().replace(',', " ")))
                        }).collect();
                        st.ed.msg = to_msg(self.write_out_csv("scenario_stock", "Consist,Driver,Number,Blueprint", &rows));
                    }
                });
                if ui.add_enabled(!busy, egui::Button::new(tr("Neu laden"))).on_hover_text(tr("Liest das Szenario und die installierten Fahrzeuge noch einmal.")).clicked() {
                    st.ed.rescan_assets = true;
                }
                if busy {
                    ui.spinner();
                }
            });
            if let Some(e) = &st.ed.consists_err {
                ui.colored_label(BAD, e);
            }
        });
        if let (Some((an, ac)), Some(consists)) = (&st.cmp, &st.ed.consists) {
            theme::titled_card(ui, &tr("Vergleich"), &tr("Gleich = gleiche Fahrzeuge in gleicher Reihenfolge, Wagennummern ignoriert. Zahlen sind Consist-Nummern."), |ui| {
                if an == name {
                    ui.label(RichText::new(tr("Vergleich A gemerkt. Jetzt ein anderes Szenario öffnen.")).color(MUTED));
                } else {
                    let r = scc::compare_consists(ac, consists);
                    ui.label(tf("Vergleich A «{}» ↔ B «{}»: {} gleich · nur in A: {} · nur in B: {}", &[&an, &name, &r.same.len(), &format!("{:?}", r.only_a), &format!("{:?}", r.only_b)]));
                }
            });
        }
        if let Some(a) = act {
            self.run_train(st, folder, a);
        }
    }

    /// Draws the dialog of a train action; returns `Some(true)` when OK was pressed.
    pub(crate) fn train_dialog(&self, ui: &egui::Ui, t: &mut Train, folder: &str) -> Option<bool> {
        let ctx = ui.ctx().clone();
        let field = |ui: &mut egui::Ui, label: &str, text: &mut String, hint: &str, w: f32| {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(w));
            });
        };
        match t {
            Train::Rename(name) => dialog(&ctx, &tr("Consist umbenennen"), &tr("Setzt den Dienstnamen in EN/FR/IT/DE/ES."), &tr("OK"), false, |ui| field(ui, &tr("Neuer Name"), name, "", 300.0)),
            Train::StartTime(t) => dialog(&ctx, &tr("Startzeit des Consists"), &tr("4 Ziffern, höchstens 2400."), &tr("OK"), false, |ui| field(ui, &tr("Startzeit"), t, "HHMM", 70.0)),
            Train::Trigger(m) => dialog(&ctx, &tr("Startabstand (AI)"), &tr("Der AI-Consist startet, wenn der Spielerzug näher als X Meter ist. Gespeichert wird das Quadrat."), &tr("OK"), false, |ui| field(ui, &tr("Meter"), m, "500", 90.0)),
            Train::Transfer(src, n, list, pending) => {
                if let Some(r) = poll_slot(ui, pending) {
                    *list = r.ok();
                }
                let shown = src.as_ref().and_then(|f| self.scenarios.iter().find(|s| &s.folder == f)).map(|s| s.name.clone()).unwrap_or_else(|| tr("Szenario wählen …"));
                let mut picked: Option<String> = None;
                let r = dialog(&ctx, &tr("Consist von anderem Szenario übernehmen"), &tr("Ersetzt den gewählten Consist wörtlich durch den gewählten Consist des Quell-Szenarios. Das Quell-Szenario bleibt unverändert."), &tr("Übernehmen"), true, |ui| {
                    egui::Grid::new("xfer_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label(tr("Quell-Szenario"));
                        egui::ComboBox::from_id_salt("xfer_src").width(320.0).selected_text(shown).show_ui(ui, |ui| {
                            for s in self.scenarios.iter().filter(|s| s.folder != folder) {
                                if ui.selectable_label(src.as_deref() == Some(s.folder.as_str()), &s.name).clicked() {
                                    picked = Some(s.folder.clone());
                                }
                            }
                        });
                        ui.end_row();
                        ui.label(tr("Consist dort"));
                        match list {
                            Some((l, _)) if !l.is_empty() => {
                                let cur = n.parse::<usize>().ok().and_then(|i| l.iter().find(|c| c.index == i)).map(consist_label).unwrap_or_else(|| tr("Consist wählen …"));
                                egui::ComboBox::from_id_salt("xfer_n").width(320.0).selected_text(cur).show_ui(ui, |ui| {
                                    for c in l.iter() {
                                        if ui.selectable_label(n.as_str() == c.index.to_string(), format!("{} · {}", consist_label(c), tf("{} Fahrzeuge", &[&c.vehicles.len()]))).clicked() {
                                            *n = c.index.to_string();
                                        }
                                    }
                                });
                            }
                            _ => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(n).hint_text(tr("Nr.")).desired_width(60.0));
                                    if pending.is_some() {
                                        ui.spinner();
                                    }
                                });
                            }
                        }
                        ui.end_row();
                    });
                });
                if let Some(f) = picked {
                    let (dir, serz) = (self.route_dir(), PathBuf::from(self.railworks.trim()).join("serz64.exe"));
                    let ff = f.clone();
                    *src = Some(f);
                    n.clear();
                    *list = None;
                    *pending = Some(spawn_slot(move || {
                        let xml = scc::read_scenario_xml(&dir, &ff, &serz, &std::env::temp_dir().join("ts-tools-scenview-src")).map_err(|e| e.to_string())?;
                        Ok((scc::parse_scenario_consists(&xml), Arc::new(xml)))
                    }));
                }
                r
            }
            Train::Number(t) => dialog(&ctx, &tr("Fahrzeugnummer ändern"), &tr("Setzt die UniqueNumber des gewählten Fahrzeugs (mindestens 3 Zeichen)."), &tr("OK"), false, |ui| field(ui, &tr("Neue Nummer"), t, "", 200.0)),
            Train::ShiftAll(m, trains, start) => dialog(&ctx, &tr("Alle Startzeiten verschieben"), &tr("Jeder Wert wird genau einmal verschoben, ohne Umbruch bei 24 h. Die Fahrplanzeiten von KI-Zügen wandern mit deren Startzeit; wird nur der Szenariostart verschoben, behalten sie ihre Uhrzeiten. Der Spielerfahrplan wandert mit dem Szenariostart. Eine negative Startzeit oder eine Fahrplanzeit vor dem Szenariostart wird abgelehnt."), &tr("OK"), false, |ui| {
                field(ui, &tr("± Minuten"), m, &tr("z. B. 10 oder -15"), 90.0);
                ui.checkbox(trains, tr("Zugstartzeiten (mit ihren Fahrplänen)"));
                ui.checkbox(start, tr("Startzeit des Szenarios"));
            }),
            Train::EditTrains(min, mph, player) => dialog(&ctx, &tr("Startzeit und Geschwindigkeit ändern"), &tr("Die Fahrplanzeiten von KI-Zügen wandern mit ihrer Startzeit; der Spielerfahrplan und die Fahrbefehl-Timer bleiben unverändert. Leere Felder bleiben unverändert."), &tr("OK"), false, |ui| {
                field(ui, &tr("Startzeit verschieben (Min.)"), min, &tr("z. B. 10 oder -15"), 90.0);
                field(ui, &tr("Startgeschwindigkeit (mph)"), mph, &tr("z. B. 30"), 90.0);
                ui.checkbox(player, tr("Nur den Spieler-Zug ändern"));
            }),
            Train::SetClass(t) => dialog(&ctx, &tr("Service Class setzen"), &tf("Ganze Zahl von 0 bis {}. 0 = Special, 7 = Low-speed Freight; die anderen Zahlen sind Klassen des Spiels.", &[&scc::MAX_SERVICE_CLASS]), &tr("OK"), false, |ui| field(ui, &tr("Service Class"), t, "0", 70.0)),
            Train::SaveConsist(name, overwrite) => {
                let exists = scc::saved_consist_file_name(name).is_some_and(|f| saved_consists_dir().join(f).exists());
                dialog(&ctx, &tr("Consist speichern"), &format!("{} {}", tr("Speichert die Fahrzeuge dieses losen Consists (Blueprints, Nummern, Drehung, Standort auf der Strecke) als Textdatei im Ordner saved_consists neben dem Programm. Fahrplan und Befehle gehören nicht dazu."), untested()), &tr("Speichern"), false, |ui| {
                    field(ui, &tr("Name"), name, "", 300.0);
                    if exists {
                        ui.colored_label(WARN, tr("Unter diesem Namen gibt es schon einen gespeicherten Consist."));
                        ui.checkbox(overwrite, tr("Vorhandene Datei überschreiben"));
                    }
                })
            }
            Train::InsertSaved(pick) => {
                let route = self.route_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut delete: Option<usize> = None;
                let r = dialog(&ctx, &tr("Gespeicherten Consist einfügen"), &format!("{} {}", tr("Fügt den gewählten Consist wörtlich als losen Consist (ohne Fahrer) am Ende ein. Er steht an derselben Stelle der Strecke wie beim Speichern, daher nur in Szenarien derselben Strecke; steht dort schon ein Zug (etwa das Original), überlappen sie und die Wagennummern gibt es doppelt. Schon vergebene d:ids werden neu nummeriert, fehlende Produkte kommen in die Vorladeliste von ScenarioProperties.xml."), untested()), &tr("Einfügen"), false, |ui| {
                    if pick.list.is_empty() {
                        ui.label(RichText::new(tr("Noch keine gespeicherten Consists.")).color(MUTED));
                    }
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for (i, (_, s)) in pick.list.iter().enumerate() {
                            let here = s.route.eq_ignore_ascii_case(&route);
                            ui.horizontal(|ui| {
                                let text = format!("{} · {}", s.name, tf("{} Fahrzeuge", &[&s.vehicles]));
                                let r = ui.add_enabled(here, egui::Button::selectable(pick.sel == Some(i), text)).on_disabled_hover_text(tr("Auf einer anderen Strecke gespeichert."));
                                if r.clicked() {
                                    pick.sel = Some(i);
                                }
                                if pick.confirm == Some(i) {
                                    if theme::danger_button(ui, &tr("Löschen")).clicked() {
                                        delete = Some(i);
                                    }
                                    if ui.button(tr("Abbrechen")).clicked() {
                                        pick.confirm = None;
                                    }
                                } else if ui.button(RichText::new(tr("Löschen …")).color(BAD)).on_hover_text(tr("Löscht die gespeicherte Datei.")).clicked() {
                                    pick.confirm = Some(i);
                                }
                            });
                        }
                    });
                    if let Some(e) = &pick.err {
                        ui.colored_label(BAD, e);
                    }
                });
                if let Some(i) = delete {
                    let file = pick.list[i].0.clone();
                    match scc::delete_saved_consist(&saved_consists_dir(), &file) {
                        Ok(()) => *pick = SavedPick::new(),
                        Err(e) => pick.err = Some(tf("Löschen fehlgeschlagen: {}", &[&e])),
                    }
                }
                r
            }
            Train::Delete | Train::DeleteEmpty | Train::SetPlayer | Train::ServiceClass | Train::Flip | Train::Duplicate | Train::Unload | Train::Load | Train::LoadOne(_) | Train::Drive(..) => Some(true),
        }
    }

    /// Turns a change of one vehicle into a mark; false for every other train action.
    fn mark_vehicle(&mut self, st: &mut ScenUi, a: &Train, consist: usize, pos: usize) -> bool {
        let (consist, pos) = match a {
            Train::Drive(c, p) => (*c, *p),
            Train::Flip | Train::Duplicate | Train::Number(_) | Train::LoadOne(_) => (consist, pos),
            _ => return false,
        };
        let Some(bp) = st.ed.consists.iter().flatten().find(|c| c.index == consist).and_then(|c| c.vehicles.iter().find(|v| v.pos == pos)).map(|v| v.blueprint.clone()) else { return true };
        if let Train::Number(t) = a {
            if t.trim().chars().count() < 3 || t.contains(['<', '>', '&']) {
                st.ed.msg = Some((tr("Die Nummer braucht mindestens 3 Zeichen, ohne < > &."), false));
                return true;
            }
        }
        st.ed.ws.pend.mark_edit(consist, pos, &bp, |e| match a {
            Train::Flip => e.flip = !e.flip,
            Train::Duplicate => e.copies += 1,
            Train::Number(t) => e.number = Some(t.trim().to_string()),
            Train::LoadOne(on) => e.loaded = Some(*on),
            Train::Drive(..) => {
                e.drive = true;
                e.drive_new = None;
            }
            _ => {}
        });
        true
    }

    /// Marks a train action on the selected consist and the one selected vehicle (only "Consist speichern" acts at
    /// once).
    pub(crate) fn run_train(&mut self, st: &mut ScenUi, folder: &str, a: Train) {
        let c = st.ed.consist_sel.unwrap_or(0);
        // the single-vehicle actions need exactly one selected vehicle
        let v = if st.ed.vehicles_sel.len() == 1 { st.ed.vehicles_sel.first().copied().unwrap_or(0) } else { 0 };
        if let Train::SaveConsist(name, overwrite) = &a {
            let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
            st.ed.msg = to_msg(self.save_consist(&self.route_dir(), &serz, folder, c, name.trim(), *overwrite));
            return;
        }
        if st.ed.ws.pend.is_saving() {
            return;
        }
        self.mark_checked(st, folder, |app, st| {
            if !app.mark_vehicle(st, &a, c, v) {
                if let Err(e) = app.mark_train(st, c, a) {
                    st.ed.msg = Some((e, false));
                }
            }
        });
    }

    /// Makes a mark with `f` and tries the write on the text in memory: a mark the file cannot take is taken back and
    /// reported at once, so that it never blocks saving the others.
    pub(crate) fn mark_checked(&mut self, st: &mut ScenUi, folder: &str, f: impl FnOnce(&mut Self, &mut ScenUi)) {
        let xml = st.ed.extras.xml.clone();
        let generation = st.ed.ws.pend.generation();
        let steps = st.ed.ws.pend.swaps().step_count();
        let fitted = !xml.is_empty() && st.ed.ws.pend.swaps().check(&xml, st.ed.file.time_base).is_ok();
        f(self, st);
        if !fitted || st.ed.ws.pend.generation() == generation {
            return;
        }
        if let Err(r) = st.ed.ws.pend.swaps().check(&xml, st.ed.file.time_base) {
            let why = crate::scenario_vehicle_swap::refusal_text(folder, &r, st.ed.ws.pend.swaps().scenario());
            // one action may be several steps
            while st.ed.ws.pend.swaps().step_count() > steps && st.ed.ws.pend.undo() {}
            st.ed.msg = Some((tf("Nicht vorgemerkt: {}", &[&why]), false));
        }
    }

    /// The mark of one train action; the error says why nothing was marked.
    fn mark_train(&mut self, st: &mut ScenUi, c: usize, a: Train) -> Result<(), String> {
        let file = st.ed.consists.clone().unwrap_or_default();
        let shown = st.ed.ws.pend.swaps().scenario().preview(&file);
        let this = shown.iter().find(|x| x.index == c);
        // an action on one train: remember which vehicles it had
        let one = |st: &mut ScenUi, op: TrainOp| {
            st.ed.ws.pend.change(None, |m| {
                expect(m, &file, c);
                m.push(op);
            });
        };
        let all = |st: &mut ScenUi, op: TrainOp| {
            st.ed.ws.pend.change(None, |m| m.push(op));
        };
        let gone = || tf("Consist {} nicht vorhanden.", &[&c]);
        let driverless = || tr("Dieser Consist hat keinen Fahrer (loser Consist).");
        match a {
            Train::Rename(name) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(tr("Bitte einen neuen Namen eintragen."));
                }
                this.ok_or_else(gone)?.service.as_ref().ok_or_else(driverless)?;
                one(st, TrainOp::Rename { consist: c, name });
            }
            Train::Delete => {
                this.ok_or_else(gone)?;
                st.ed.ws.pend.change(None, |m| {
                    expect(m, &file, c);
                    m.delete_consist(c);
                });
                st.ed.vehicles_sel.clear();
            }
            Train::StartTime(t) => {
                let t = t.trim();
                this.ok_or_else(gone)?.service.as_ref().ok_or_else(driverless)?;
                let number = |s: &str| s.parse::<i64>().ok();
                let secs = (t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) && number(t).is_some_and(|n| n <= 2400))
                    .then(|| Some(number(&t[..2])? * 3600 + number(&t[2..])? * 60))
                    .flatten()
                    .ok_or_else(|| tr("Ungültige Zeit (4 Ziffern, höchstens 2400) oder Consist nicht vorhanden."))?;
                one(st, TrainOp::StartTime { consist: c, secs });
            }
            Train::Trigger(m) => {
                let metres = m.trim().replace(',', ".").parse::<f32>().ok().filter(|m| m.is_finite() && *m >= 0.0).ok_or_else(|| tr("Bitte die Entfernung in Metern eintragen."))?;
                this.ok_or_else(gone)?.service.as_ref().ok_or_else(driverless)?;
                one(st, TrainOp::Trigger { consist: c, metres });
            }
            Train::ServiceClass => {
                this.ok_or_else(gone)?.service.as_ref().ok_or_else(driverless)?;
                one(st, TrainOp::Class { consist: c, class: 0 });
            }
            Train::SetClass(t) => {
                let class = t.trim().parse::<i32>().ok().filter(|n| (0..=scc::MAX_SERVICE_CLASS).contains(n)).ok_or_else(|| tf("Bitte eine ganze Zahl von 0 bis {} eintragen.", &[&scc::MAX_SERVICE_CLASS]))?;
                this.ok_or_else(gone)?.service.as_ref().ok_or_else(driverless)?;
                one(st, TrainOp::Class { consist: c, class });
            }
            Train::SetPlayer => {
                let x = this.ok_or_else(gone)?;
                if !x.has_driver {
                    return Err(driverless());
                }
                if !x.vehicles.iter().any(|v| v.kind == VehicleKind::Engine) {
                    return Err(tr("Dieser Consist hat keine Lok."));
                }
                if x.is_player {
                    return Err(tr("Das ist schon der Spielerzug."));
                }
                one(st, TrainOp::Player { consist: c });
            }
            Train::Transfer(src, n, list, _) => {
                let choose = || tr("Bitte Quell-Szenario und Consist wählen.");
                let (src, n) = (src.ok_or_else(choose)?, n.trim().parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(choose)?);
                let fragment = list.as_ref().and_then(|(_, xml)| scc::consist_block(xml, n)).ok_or_else(|| tr("Consist-Nummer nicht vorhanden."))?;
                this.ok_or_else(gone)?;
                // the times of the taken train count from the start of the source scenario
                let start = ts_core::scenario_fields::scenario_start(&self.route_dir(), &src);
                let from = self.scenarios.iter().find(|s| s.folder == src).map(|s| s.name.clone()).unwrap_or(src);
                st.ed.ws.pend.change(None, |m| {
                    expect(m, &file, c);
                    m.gone.remove(&c);
                    m.push(TrainOp::Replace { consist: c, from, fragment: fragment.into(), start });
                });
                st.ed.vehicles_sel.clear();
            }
            Train::ShiftAll(minutes, trains, start) => {
                let min = minutes.trim().replace(',', ".").parse::<f64>().ok().filter(|m| m.is_finite()).ok_or_else(|| tr("Bitte die Minuten als Zahl eintragen."))?;
                let secs = (min * 60.0).round() as i64;
                if secs == 0 || !(trains || start) {
                    return Err(tr("Nichts zu verschieben."));
                }
                if trains && shown.iter().filter_map(|x| x.service.as_ref()).any(|s| s.start_secs + (secs as f32) < 0.0) {
                    return Err(tr("Verschieben nicht möglich: eine Zugstartzeit würde negativ."));
                }
                let marked = st.ed.ws.pend.swaps().scenario().props.start;
                let new_start = match (start, marked.or(st.ed.file.start)) {
                    (false, _) => None,
                    (true, Some(t)) if (0.0..86400.0).contains(&(t + secs as f32)) => Some(t + secs as f32),
                    (true, Some(_)) => return Err(tr("Verschieben nicht möglich: die Szenario-Startzeit muss zwischen 00:00 und 24:00 bleiben.")),
                    (true, None) => return Err(tr("Verschieben nicht möglich: ScenarioProperties.xml hat keine lose Startzeit.")),
                };
                let old_start = st.ed.file.start;
                st.ed.ws.pend.change(None, |m| {
                    if trains {
                        m.push(TrainOp::Shift { secs, with_start: start, card: false });
                    }
                    if let Some(t) = new_start {
                        m.props.start = (Some(t) != old_start).then_some(t);
                    }
                });
            }
            Train::EditTrains(min, mph, player_only) => {
                let num = |t: &str| t.trim().replace(',', ".").parse::<f32>().ok().filter(|x| x.is_finite());
                // The input is in mph and divided by 2.24 to get the stored value.
                let (minutes, speed) = (num(&min), num(&mph).map(|mph| mph / 2.24));
                if minutes.is_none() && speed.is_none() {
                    return Err(tr("Bitte Minuten (z. B. 10 oder -15) und/oder eine Startgeschwindigkeit eintragen."));
                }
                if !shown.iter().any(|x| x.has_driver && (!player_only || x.is_player)) {
                    return Err(tr("Kein passender Zug gefunden."));
                }
                all(st, TrainOp::EditTrains { player_only, secs: minutes.map(|m| m * 60.0), speed });
            }
            Train::DeleteEmpty => {
                let p = st.ed.ws.pend.swaps();
                let empty: Vec<usize> = file.iter().filter(|x| !p.scenario().gone.contains_key(&x.index) && p.scenario().replacement(x.index).is_none() && x.vehicles.iter().all(|v| p.is_deleted(x.index, v.pos))).map(|x| x.index).collect();
                if empty.is_empty() {
                    return Err(tr("Keine leeren Consists."));
                }
                st.ed.ws.pend.change(None, |m| {
                    for c in &empty {
                        expect(m, &file, *c);
                        m.gone.insert(*c, true);
                    }
                });
            }
            Train::Unload => all(st, TrainOp::LoadAll { on: false }),
            Train::Load => all(st, TrainOp::LoadAll { on: true }),
            Train::InsertSaved(pick) => {
                let route = self.route_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let (_, s) = pick.sel.and_then(|i| pick.list.get(i)).ok_or_else(|| tr("Bitte einen gespeicherten Consist wählen."))?;
                if !s.route.eq_ignore_ascii_case(&route) {
                    return Err(tf("Der Consist «{}» wurde auf einer anderen Strecke gespeichert und lässt sich nur dort einfügen.", &[&s.name]));
                }
                all(st, TrainOp::Insert { name: s.name.clone(), fragment: s.fragment.as_str().into() });
            }
            Train::Flip | Train::Duplicate | Train::Number(_) | Train::LoadOne(_) | Train::Drive(..) | Train::SaveConsist(..) => {}
        }
        Ok(())
    }

    /// Saves loose consist `c` of scenario `folder` (also from an `.ap`) as `name` into the folder of the saved
    /// consists. The scenario is only read.
    fn save_consist(&self, route_dir: &std::path::Path, serz: &std::path::Path, folder: &str, c: usize, name: &str, overwrite: bool) -> Result<String, String> {
        if scc::saved_consist_file_name(name).is_none() {
            return Err(tr("Bitte einen Namen eintragen."));
        }
        let dir = saved_consists_dir();
        if scc::saved_consist_file_name(name).is_some_and(|f| dir.join(f).exists()) && !overwrite {
            return Err(tr("Unter diesem Namen gibt es schon einen gespeicherten Consist."));
        }
        let work = std::env::temp_dir().join("ts-tools-saveconsist");
        let read = || -> ts_core::error::Result<String> {
            let bytes = scc::read_scenario_bin(route_dir, folder)?;
            std::fs::create_dir_all(&work)?;
            let src = work.join("Scenario.bin");
            std::fs::write(&src, bytes)?;
            ts_core::editor::open_document(&src, serz, &work)
        };
        let xml = read().map_err(|e| tf("Szenario lesen fehlgeschlagen: {}", &[&e]))?;
        let route = route_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = scc::saved_consist_text(&xml, c, name, &route).map_err(|why| match why {
            scc::SaveRefusal::NoConsist => tf("Szenario {}: Consist {} nicht vorhanden.", &[&folder, &c]),
            scc::SaveRefusal::HasDriver => tr("Nur lose Consists (ohne Fahrer) mit Fahrzeugen lassen sich speichern: Fahrplan und Befehle eines Fahrers gehören zu seinem Szenario."),
            scc::SaveRefusal::Empty => tr("Nur lose Consists (ohne Fahrer) mit Fahrzeugen lassen sich speichern: Fahrplan und Befehle eines Fahrers gehören zu seinem Szenario."),
        })?;
        match scc::write_saved_consist(&dir, name, &text, overwrite) {
            Ok(p) => Ok(tf("Consist {} als «{}» gespeichert: {}", &[&c, &name, &p.display()])),
            Err(e) => Err(tf("Speichern fehlgeschlagen: {}", &[&e])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ts_core::route::BlueprintRef;
    use ts_core::scenario_consists::{ScenarioVehicle, ServiceInfo, VehicleKind};

    fn train(index: usize, service: Option<&str>, ids: &[&str]) -> ScenarioConsist {
        let vehicles = ids
            .iter()
            .enumerate()
            .map(|(i, id)| ScenarioVehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: (*id).into() }, number: String::new(), pos: i + 1, flipped: false, kind: VehicleKind::Wagon })
            .collect();
        ScenarioConsist { index, vehicles, has_driver: true, is_player: false, driven: None, service: service.map(|n| ServiceInfo { name: n.into(), ..Default::default() }) }
    }

    #[test]
    fn trains_are_named_after_service_or_first_vehicle() {
        let named = train(7, Some("IC 2145"), &["a.xml", "b.xml"]);
        assert_eq!(consist_title(&named), ("IC 2145".to_string(), None));
        assert_eq!(consist_label(&named), "7 · IC 2145");
        let unnamed = train(3, Some(""), &["RailVehicles\\NS\\NS_1500_Geel-Grijs.XML", "x.xml", "y.xml"]);
        assert_eq!(consist_title(&unnamed), ("NS_1500_Geel-Grijs".to_string(), Some(2)));
        assert_eq!(consist_label(&unnamed), "3 · NS_1500_Geel-Grijs +2");
        let single = train(4, None, &["RailVehicles/Loc_1600.xml"]);
        assert_eq!(consist_label(&single), "4 · Loc_1600");
        assert_eq!(consist_title(&train(5, None, &[])).1, None);
    }
}

/// Notes the vehicles consist `c` has in the file, so that the write can check them.
fn expect(m: &mut ScenarioMarks, file: &[ScenarioConsist], c: usize) {
    if let Some(x) = file.iter().find(|x| x.index == c) {
        m.expect.insert(c, signature(x));
    }
}

/// Why a planned deletion was not written.
pub(crate) fn delete_refusal(why: scc::VehicleDeleteRefusal, folder: &str, consist: usize, pos: usize) -> String {
    match why {
        scc::VehicleDeleteRefusal::NotFound => tf("Szenario {}: Consist {} / Fahrzeug {} nicht vorhanden.", &[&folder, &consist, &pos]),
        scc::VehicleDeleteRefusal::Mismatch => tr("An dieser Stelle steht inzwischen ein anderes Fahrzeug; nichts geändert. Bitte neu laden."),
        scc::VehicleDeleteRefusal::DrivenEngine => tr("Das ist die gefahrene Lok. Zuerst eine andere Lok als gefahrene Lok setzen, dann lässt sie sich löschen."),
        scc::VehicleDeleteRefusal::OnlyEngine => tr("Das ist die einzige Lok dieses KI-Zugs: stattdessen den ganzen Consist löschen."),
        scc::VehicleDeleteRefusal::LastOfDriven => tr("Das letzte Fahrzeug eines Zugs mit Fahrer: stattdessen den ganzen Consist löschen."),
        scc::VehicleDeleteRefusal::UnclearIndex => tr("Bei diesem Zug ist unklar, welche Lok gefahren wird (DriverEngineIndex fehlt oder ist ungültig). Nichts geändert."),
    }
}
