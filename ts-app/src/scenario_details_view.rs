//! Read-only windows of the scenario workspace: the details of one vehicle (right click on a vehicle tile, "Details …")
//! and the work order of the scenario (right click on a train, "Arbeitsauftrag …"). Both only show what the converted
//! `Scenario.bin` holds; empty fields are left out.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::ScenUi;
use crate::theme::*;
use ts_core::scenario_consists::{ScenarioConsist, ScenarioVehicle, VehicleKind};
use ts_core::scenario_details::{clock_hm, OrderKind, VehicleDetails};

/// The open details window: which vehicle.
pub(crate) struct Details {
    consist: usize,
    pos: usize,
}

/// Right click on a vehicle: "Details …".
pub(crate) fn vehicle_menu_details(ui: &mut egui::Ui, st: &mut ScenUi, c: &ScenarioConsist, v: &ScenarioVehicle) {
    if ui.button(tr("Details …")).on_hover_text(tr("Zeigt Ladezustand, Startzeit, Ziel, Provider/Product, Nummer und mehr dieses Fahrzeugs (nur Ansicht, nichts wird geändert).")).clicked() {
        st.ed.details = Some(Details { consist: c.index, pos: v.pos });
        ui.close();
    }
}

/// Right click on a train: "Arbeitsauftrag …" (the work order of the scenario).
pub(crate) fn train_menu_orders(ui: &mut egui::Ui, st: &mut ScenUi) {
    let has = !st.ed.extras.orders.is_empty();
    let r = ui
        .add_enabled(has, egui::Button::new(tr("Arbeitsauftrag …")))
        .on_hover_text(tr("Zeigt, welche Wagen die Züge aufnehmen und absetzen sollen (nur Ansicht)."))
        .on_disabled_hover_text(tr("Dieses Szenario hat keinen Arbeitsauftrag."));
    if r.clicked() {
        st.ed.orders_open = true;
        ui.close();
    }
}

fn kind_text(k: VehicleKind) -> Option<String> {
    match k {
        VehicleKind::Unknown => None,
        k => Some(crate::scenario_vehicle_swap::kind_label(k)),
    }
}

/// `1234.5` as `1234.5`, `12.0` as `12`.
fn number_text(x: f32) -> String {
    let t = format!("{x:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The (label, value) rows of the vehicle part; rows without a value are left out.
pub(crate) fn vehicle_rows(v: &ScenarioVehicle, d: Option<&VehicleDetails>) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, t: String| {
        if !t.trim().is_empty() {
            rows.push((tr(k), t));
        }
    };
    add("Blueprint", v.blueprint.id.clone());
    add("Provider", v.blueprint.provider.clone());
    add("Product", v.blueprint.product.clone());
    add("Art", kind_text(v.kind).unwrap_or_default());
    add("Nummer", v.number.clone());
    add("Gedreht", tr(if v.flipped { "Ja" } else { "Nein" }));
    if let Some(d) = d {
        add("Ladezustand", d.loaded.map(|l| tr(if l { "Beladen" } else { "Nicht beladen" })).unwrap_or_default());
        if d.levels.iter().any(|x| *x != 0.0) {
            add("Füllstand", d.levels.iter().map(|x| number_text(*x)).collect::<Vec<_>>().join(" · "));
        }
        add("Masse", d.mass.map(number_text).unwrap_or_default());
        add("Name im Szenario", d.name.clone());
        add("Reskin", d.reskin.as_ref().map(|b| b.path()).unwrap_or_default());
    }
    rows
}

/// The time of day of a due time, which counts from the scenario's start. Empty without a time or without a start.
fn due_clock(scenario_start: Option<f32>, due_secs: f32) -> String {
    scenario_start.filter(|_| due_secs > 0.0).map(|start| clock_hm(start + due_secs)).unwrap_or_default()
}

/// The (label, value) rows of the train part.
pub(crate) fn train_rows(c: &ScenarioConsist, scenario_start: Option<f32>) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, t: String| {
        if !t.trim().is_empty() {
            rows.push((tr(k), t));
        }
    };
    add("Fahrer", if c.is_player { tr("Spieler") } else if c.has_driver { tr("KI") } else { tr("ohne Fahrer (loser Consist)") });
    if let Some(s) = &c.service {
        add("Dienstname", s.name.clone());
        add("Startzeit", clock_hm(s.start_secs));
        add("Ziel", s.destination.clone());
        if !s.destination.is_empty() {
            add("Ankunft am Ziel", due_clock(scenario_start, s.dest_due_secs));
        }
        add("Service Class", s.class_label());
    }
    rows
}

fn rows_grid(ui: &mut egui::Ui, id: &str, rows: &[(String, String)]) {
    egui::Grid::new(id).num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
        for (k, v) in rows {
            ui.label(RichText::new(k).color(MUTED));
            ui.add(egui::Label::new(v.as_str()).selectable(true).wrap());
            ui.end_row();
        }
    });
}

impl App {
    /// Draws the open read-only windows of the workspace (vehicle details, work order).
    pub(crate) fn details_windows(&mut self, ui: &mut egui::Ui, st: &mut ScenUi) {
        let ctx = ui.ctx().clone();
        if let Some(d) = st.ed.details.as_ref() {
            let found = st.ed.consists.as_ref().and_then(|l| l.iter().find(|c| c.index == d.consist)).and_then(|c| c.vehicles.iter().find(|v| v.pos == d.pos).map(|v| (c, v)));
            match found {
                None => st.ed.details = None,
                Some((c, v)) => {
                    let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                    let pic = self.pictures.get(&ctx, self.index.as_ref(), &assets, &v.blueprint);
                    let title = tf("Details · {}", &[&crate::scenario_editor_consists::blueprint_stem(&v.blueprint)]);
                    let (vrows, trows) = (vehicle_rows(v, st.ed.extras.vehicles.get(&(c.index, v.pos))), train_rows(c, st.ed.file.time_base));
                    let train_title = crate::scenario_editor_consists::consist_label(c);
                    let mut keep = true;
                    // opens at the right so that the train stays visible; Esc closes it
                    let right = ctx.content_rect().right() - 470.0;
                    egui::Window::new(title).id(egui::Id::unique("scenario_vehicle_details")).open(&mut keep).default_pos([right, 110.0]).default_width(430.0).resizable(true).show(&ctx, |ui| {
                        if let Some(p) = &pic {
                            let size = crate::vehicle_pictures::fit(p.tex.resolution_vec2(), egui::vec2(300.0, 170.0));
                            ui.add(egui::Image::new(&p.tex).fit_to_exact_size(size)).on_hover_text(&p.source);
                            ui.add_space(4.0);
                        }
                        rows_grid(ui, "scenario_vehicle_details_grid", &vrows);
                        if !trows.is_empty() {
                            ui.add_space(6.0);
                            ui.separator();
                            ui.label(RichText::new(tf("Zug {}", &[&train_title])).strong());
                            rows_grid(ui, "scenario_vehicle_details_train", &trows);
                        }
                    });
                    if !keep || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                        st.ed.details = None;
                    }
                }
            }
        }
        if st.ed.orders_open {
            let mut keep = true;
            let consists = st.ed.consists.clone().unwrap_or_default();
            let orders = &st.ed.extras.orders;
            let time_base = st.ed.file.time_base;
            egui::Window::new(tr("Arbeitsauftrag")).id(egui::Id::unique("scenario_work_order")).open(&mut keep).default_size([560.0, 380.0]).resizable(true).show(&ctx, |ui| {
                ui.label(RichText::new(tr("Wagen, die ein Zug an einem Ort aufnehmen oder absetzen soll. Die Zeit ist die Fälligkeit, gerechnet ab dem Start des Szenarios.")).color(MUTED).size(12.0));
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for c in &consists {
                        let mine: Vec<_> = orders.iter().filter(|o| o.consist == c.index).collect();
                        if mine.is_empty() {
                            continue;
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(crate::scenario_editor_consists::consist_label(c)).strong());
                        egui::Grid::new(("scenario_work_order_grid", c.index)).striped(true).num_columns(4).spacing([14.0, 4.0]).show(ui, |ui| {
                            for o in mine {
                                let what = match &o.kind {
                                    OrderKind::PickUp { front: false } => tr("Aufnehmen (hinten)"),
                                    OrderKind::PickUp { front: true } => tr("Aufnehmen (vorn)"),
                                    OrderKind::DropOff => tr("Absetzen"),
                                    OrderKind::Other(t) => t.clone(),
                                };
                                ui.label(what);
                                ui.label(&o.place);
                                ui.label(due_clock(time_base, o.due_secs));
                                ui.add(egui::Label::new(tf("{} Wagen: {}", &[&o.numbers.len(), &o.numbers.join(", ")])).selectable(true).wrap());
                                ui.end_row();
                            }
                        });
                    }
                });
            });
            if !keep || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                st.ed.orders_open = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ts_core::route::BlueprintRef;
    use ts_core::scenario_consists::ServiceInfo;

    fn vehicle() -> ScenarioVehicle {
        ScenarioVehicle { blueprint: BlueprintRef { provider: "P".into(), product: "Q".into(), id: "RailVehicles\\w.xml".into() }, number: "123".into(), pos: 1, flipped: false, kind: VehicleKind::Wagon }
    }

    fn keys(rows: &[(String, String)]) -> Vec<&str> {
        rows.iter().map(|r| r.0.as_str()).collect()
    }

    #[test]
    fn empty_fields_are_hidden() {
        let mut v = vehicle();
        v.number.clear();
        v.kind = VehicleKind::Unknown;
        assert_eq!(keys(&vehicle_rows(&v, None)), vec!["Blueprint", "Provider", "Product", "Gedreht"]);
        let d = VehicleDetails { loaded: Some(true), levels: vec![0.0, 0.0], mass: Some(44.5), name: String::new(), reskin: None };
        assert_eq!(keys(&vehicle_rows(&vehicle(), Some(&d))), vec!["Blueprint", "Provider", "Product", "Art", "Nummer", "Gedreht", "Ladezustand", "Masse"]);
        let d = VehicleDetails { loaded: None, levels: vec![0.0, 12.5], mass: None, name: "X".into(), reskin: Some(BlueprintRef { provider: "A".into(), product: "B".into(), id: "r.xml".into() }) };
        let rows = vehicle_rows(&vehicle(), Some(&d));
        assert!(!keys(&rows).contains(&"Ladezustand"));
        assert_eq!(rows.iter().find(|r| r.0 == "Füllstand").map(|r| r.1.as_str()), Some("0 · 12.5"));
        assert_eq!(rows.last().map(|r| r.1.as_str()), Some("A\\B\\r.xml"));
    }

    #[test]
    fn train_rows_of_player_ai_and_loose() {
        let svc = ServiceInfo { name: "IC 1".into(), class_code: 7, destination: "Mureck".into(), picking_up: false, start_secs: 29400.0, dest_due_secs: 1200.0 };
        let c = ScenarioConsist { index: 1, vehicles: Vec::new(), has_driver: true, is_player: true, driven: None, service: Some(svc) };
        // the train appears ten minutes after the scenario; its due time still counts from the scenario's start
        let rows = train_rows(&c, Some(28800.0));
        assert_eq!(keys(&rows), vec!["Fahrer", "Dienstname", "Startzeit", "Ziel", "Ankunft am Ziel", "Service Class"]);
        assert_eq!((rows[2].1.as_str(), rows[4].1.as_str()), ("08:10", "08:20"));
        // without the scenario's start there is no time of day to show
        assert!(!keys(&train_rows(&c, None)).contains(&"Ankunft am Ziel"));
        let loose = ScenarioConsist { index: 2, vehicles: Vec::new(), has_driver: false, is_player: false, driven: None, service: None };
        assert_eq!(keys(&train_rows(&loose, None)), vec!["Fahrer"]);
        let ai = ScenarioConsist { index: 3, vehicles: Vec::new(), has_driver: true, is_player: false, driven: None, service: Some(ServiceInfo::default()) };
        // an AI train without a destination shows no destination or arrival
        assert!(!keys(&train_rows(&ai, Some(0.0))).contains(&"Ziel") && !keys(&train_rows(&ai, Some(0.0))).contains(&"Ankunft am Ziel"));
    }

    #[test]
    fn numbers() {
        assert_eq!(number_text(12.0), "12");
        assert_eq!(number_text(44.48), "44.48");
        assert_eq!(number_text(0.5), "0.5");
    }
}
