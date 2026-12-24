//! The "Karte" tab of a scenario (development builds only, `--features dev`): the track of the route as lines, the
//! vehicles of the scenario as dots, the player's train in the accent colour, and the missing objects as red
//! diamonds. Read only; nothing is saved.
//!
//! The track is read in a background thread once per route and kept in memory by the app (see `App::track_maps`).
//! The trains are read in a background thread once per opened scenario. Drawing only uses what is already there.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::*;
use crate::scenario_editor_view::Section;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{poll_slot, spawn_slot, ScenUi, Slot};
use crate::theme::*;
use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use ts_core::content::MissingPlace;
use ts_core::trackmap::{load_track_map, parse_vehicle_positions, stations, MarkerKind, Train, TrackMap};

/// Arcs are cut into pieces of this length (metres); straights and easements are drawn from their ends.
const ARC_STEP: f64 = 5.0;
/// Zoom limits (screen pixels per metre).
const MIN_SCALE: f64 = 0.002;
const MAX_SCALE: f64 = 20.0;
/// Hover distance to a vehicle dot or a missing object (pixels).
const HOVER_R: f32 = 7.0;
/// From this zoom (pixels per metre) on the names of platforms and sidings are shown.
const TRACK_NAMES_SCALE: f64 = 0.6;
/// Edge length of one route tile in metres.
const TILE: f64 = 1024.0;

/// One ribbon as points, with its bounding box for culling.
pub(crate) struct Line {
    bbox: [f64; 4],
    pts: Vec<(f64, f64)>,
}

/// A route's track as read from its tiles, with the lines to draw. Kept by the app per route.
pub(crate) struct Track {
    pub map: TrackMap,
    lines: Vec<Line>,
    stations: Vec<(String, (f64, f64))>,
}

/// A blueprint the route uses but the install lacks, at its place in the world (metres).
pub(crate) struct Missing {
    path: String,
    x: f64,
    z: f64,
    /// Only the tile is known (roads and lofts have no position in it): drawn at the tile centre.
    approx: bool,
}

/// The view: the world point in the middle of the canvas and the zoom.
#[derive(Clone, Copy)]
pub(crate) struct View {
    cx: f64,
    cz: f64,
    scale: f64,
}

/// State of the map; lives in [`ScenUi`] and is reset when another route is selected.
#[derive(Default)]
pub(crate) struct MapUi {
    /// Route folder the state belongs to.
    route: Option<PathBuf>,
    /// The track of this route: from the app's cache, or the job that reads it.
    track: Option<Arc<Track>>,
    job: Option<Slot<Track>>,
    err: Option<String>,
    /// Trains of the scenario that is open, with the converted XML they were read from (kept, so that its address
    /// cannot be reused by another scenario's XML).
    trains_src: Option<Arc<String>>,
    trains_job: Option<Slot<Vec<Train>>>,
    trains: Vec<Train>,
    /// Missing objects of the route, from the route check; `missing_key` identifies the list they came from.
    missing_key: usize,
    missing: Vec<Missing>,
    view: Option<View>,
    /// The view was moved or zoomed by hand; until then it follows the window size.
    moved: bool,
    /// The train whose details are shown (index into `trains`).
    picked: Option<usize>,
    hide_stations: bool,
    hide_track_names: bool,
    hide_numbers: bool,
}

/// A work folder for one track load; loads never share one, so a late one cannot delete another's files.
fn next_work_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!("ts-tools-karte-{}", N.fetch_add(1, Ordering::Relaxed)))
}

/// The drawn lines of a track: arcs cut into short pieces, straights and easements as their ends.
fn lines_of(map: &TrackMap) -> Vec<Line> {
    map.ribbons
        .iter()
        .filter_map(|r| {
            let bbox = r.bounds()?;
            Some(Line { bbox, pts: r.polyline(ARC_STEP) })
        })
        .collect()
}

/// The view that shows the whole track.
fn fit(map: &TrackMap, rect: Rect) -> Option<View> {
    let [x0, z0, x1, z1] = map.bounds()?;
    let (w, h) = ((x1 - x0).max(1.0), (z1 - z0).max(1.0));
    let scale = ((rect.width() as f64 - 260.0) / w).min((rect.height() as f64 - 100.0) / h).clamp(MIN_SCALE, MAX_SCALE);
    Some(View { cx: (x0 + x1) / 2.0, cz: (z0 + z1) / 2.0, scale })
}

/// Screen position of a world point (Z points up on the screen).
fn to_screen(v: View, rect: Rect, x: f64, z: f64) -> Pos2 {
    let c = rect.center();
    Pos2::new(c.x + ((x - v.cx) * v.scale) as f32, c.y - ((z - v.cz) * v.scale) as f32)
}

/// World point under a screen position.
fn to_world(v: View, rect: Rect, p: Pos2) -> (f64, f64) {
    let c = rect.center();
    (v.cx + (p.x - c.x) as f64 / v.scale, v.cz - (p.y - c.y) as f64 / v.scale)
}

/// The tile `(x, z)` named by a compiled tile file (`-000047+000008.bin`: x first, then z, as the game writes it).
fn tile_of_file(name: &str) -> Option<(i32, i32)> {
    let stem = name.strip_suffix(".bin").unwrap_or(name);
    let split = stem.char_indices().skip(1).find(|&(_, c)| c == '+' || c == '-').map(|(i, _)| i)?;
    Some((stem[..split].parse().ok()?, stem[split..].parse().ok()?))
}

/// The missing objects of a route check, with their world places.
fn missing_of(places: &[MissingPlace]) -> Vec<Missing> {
    places
        .iter()
        .filter_map(|p| match p.position {
            Some(q) => Some(Missing {
                path: p.path.clone(),
                x: q.tile_x as f64 * TILE + q.x as f64,
                z: q.tile_z as f64 * TILE + q.z as f64,
                approx: false,
            }),
            None => {
                let (tx, tz) = tile_of_file(&p.file)?;
                Some(Missing { path: p.path.clone(), x: tx as f64 * TILE + TILE / 2.0, z: tz as f64 * TILE + TILE / 2.0, approx: true })
            }
        })
        .collect()
}

impl App {
    /// The tab "Karte": starts the track and the train readings when needed, then draws what is there.
    pub(crate) fn map_tab(&mut self, ui: &mut egui::Ui, st: &mut ScenUi) {
        let route_dir = self.route_dir();
        let rw = PathBuf::from(self.railworks.trim());
        let m = &mut st.map;

        // another route: everything of the map starts over (the track itself comes from the app's cache)
        if m.route.as_deref() != Some(route_dir.as_path()) {
            *m = MapUi { route: Some(route_dir.clone()), ..Default::default() };
        }

        // the track: from the app's cache, else read once in the background
        if m.track.is_none() {
            match self.track_maps.get(&route_dir) {
                Some(t) => m.track = Some(t.clone()),
                None if m.job.is_none() && m.err.is_none() => {
                    let (dir, serz) = (route_dir.clone(), rw.join("serz64.exe"));
                    m.job = Some(spawn_slot(move || {
                        let work = next_work_dir();
                        let r = load_track_map(&dir, &serz, &work).map(|map| {
                            let lines = lines_of(&map);
                            let stations = stations(&map.markers);
                            Track { map, lines, stations }
                        });
                        let _ = std::fs::remove_dir_all(&work);
                        r.map_err(|e| e.to_string())
                    }));
                }
                None => {}
            }
        }
        if let Some(r) = poll_slot(ui, &mut m.job) {
            match r {
                Ok(t) => {
                    let t = Arc::new(t);
                    self.track_maps.insert(route_dir.clone(), t.clone());
                    m.track = Some(t);
                }
                Err(e) => m.err = Some(e),
            }
        }

        // the trains: read once per converted scenario; none while the scenario is loading
        match &st.ed.consists {
            None => {
                m.trains.clear();
                m.trains_src = None;
                m.trains_job = None;
            }
            Some(_) => {
                let xml = st.ed.extras.xml.clone();
                if !m.trains_src.as_ref().is_some_and(|s| Arc::ptr_eq(s, &xml)) {
                    m.trains.clear();
                    m.picked = None;
                    let job_xml = xml.clone();
                    m.trains_job = Some(spawn_slot(move || Ok(parse_vehicle_positions(&job_xml))));
                    m.trains_src = Some(xml);
                }
            }
        }
        if let Some(Ok(trains)) = poll_slot(ui, &mut m.trains_job) {
            m.trains = trains;
        }

        // the missing objects: the route check of the selected route has them (it runs when a route is selected);
        // until it is there, the track is shown without them
        match &self.report {
            Some((_, content)) => {
                let key = content.missing_places.as_ptr() as usize + content.missing_places.len();
                if key != m.missing_key {
                    m.missing_key = key;
                    m.missing = missing_of(&content.missing_places);
                }
            }
            None => {
                m.missing_key = 0;
                m.missing.clear();
            }
        }

        let Some(track) = m.track.clone() else {
            ui.add_space(12.0);
            if let Some(e) = &m.err {
                ui.colored_label(BAD, tf("Streckenkarte konnte nicht geladen werden: {}", &[e]));
            } else {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(16.0));
                    ui.colored_label(MUTED, tr("Streckenkarte wird geladen …"));
                });
            }
            return;
        };
        if track.map.ribbons.is_empty() {
            ui.colored_label(MUTED, tr("Keine Gleise gefunden."));
            if track.map.failed_tiles > 0 {
                ui.colored_label(WARN, tf("{} Gleiskacheln konnten nicht gelesen werden", &[&track.map.failed_tiles]));
            }
            return;
        }

        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, BG);

        if !m.moved || m.view.is_none() {
            m.view = fit(&track.map, rect);
        }
        let Some(mut v) = m.view else { return };

        // pan and zoom
        if response.dragged() {
            m.moved = true;
            let d = response.drag_delta();
            v.cx -= d.x as f64 / v.scale;
            v.cz += d.y as f64 / v.scale;
        }
        if let Some(p) = response.hover_pos() {
            let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
            let zoom = pinch as f64 * (scroll as f64 * 0.0015).exp();
            if (zoom - 1.0).abs() > 1e-9 {
                m.moved = true;
                let (wx, wz) = to_world(v, rect, p);
                v.scale = (v.scale * zoom).clamp(MIN_SCALE, MAX_SCALE);
                let c = rect.center();
                v.cx = wx - (p.x - c.x) as f64 / v.scale;
                v.cz = wz + (p.y - c.y) as f64 / v.scale;
            }
        }

        // what is on screen, in metres
        let (lo, hi) = (to_world(v, rect, rect.min), to_world(v, rect, rect.max));
        let (x0, x1) = (lo.0.min(hi.0), lo.0.max(hi.0));
        let (z0, z1) = (lo.1.min(hi.1), lo.1.max(hi.1));

        // track: thin lines, culled by their bounding box
        let track_col = egui::Color32::from_rgb(92, 102, 122);
        for line in &track.lines {
            let b = line.bbox;
            if b[2] < x0 || b[0] > x1 || b[3] < z0 || b[1] > z1 {
                continue;
            }
            let pts: Vec<Pos2> = line.pts.iter().map(|&(x, z)| to_screen(v, rect, x, z)).collect();
            painter.add(Shape::line(pts, Stroke::new(1.2, track_col)));
        }

        // vehicles: dots, the player's train in the accent colour
        let mut hovered: Option<(f32, usize)> = None;
        let mut dots: Vec<(Pos2, bool, usize)> = Vec::new();
        for (ti, t) in m.trains.iter().enumerate() {
            for p in &t.positions {
                if let Some((x, z)) = track.map.point_of(p) {
                    dots.push((to_screen(v, rect, x, z), t.player, ti));
                }
            }
        }
        if let Some(p) = response.hover_pos() {
            for (s, _, ti) in &dots {
                let d = s.distance(p);
                if d <= HOVER_R && hovered.is_none_or(|(best, _)| d < best) {
                    hovered = Some((d, *ti));
                }
            }
        }
        for (s, player, _) in &dots {
            if *player {
                painter.circle_filled(*s, 4.0, ACCENT);
                painter.circle_stroke(*s, 4.0, Stroke::new(1.0, TEXT));
            } else {
                painter.circle_filled(*s, 2.6, TEXT);
            }
        }

        // names: the player's train first, then stations, then the other trains, then track names; a label that would
        // cover one already placed is left out
        let mut placed: Vec<Rect> = Vec::new();
        let mut label = |at: Pos2, text: &str, size: f32, col: egui::Color32| {
            if !rect.contains(at) {
                return;
            }
            let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), col);
            let area = Rect::from_min_size(at + Vec2::new(8.0, -galley.size().y / 2.0), galley.size()).expand2(Vec2::new(4.0, 1.0));
            if placed.iter().any(|r| r.intersects(area)) {
                return;
            }
            placed.push(area);
            painter.rect_filled(area, 3.0, BG.gamma_multiply(0.85));
            painter.galley(area.min + Vec2::new(4.0, 1.0), galley, col);
        };
        // one anchor per named train: its first placed vehicle
        let numbers: Vec<(Pos2, bool, &str)> = m
            .trains
            .iter()
            .filter(|t| !t.name.is_empty())
            .filter_map(|t| {
                let (x, z) = t.positions.iter().find_map(|p| track.map.point_of(p))?;
                Some((to_screen(v, rect, x, z), t.player, t.name.as_str()))
            })
            .collect();
        for &(at, _, name) in numbers.iter().filter(|n| n.1) {
            label(at, name, 13.0, ACCENT);
        }
        if !m.hide_stations {
            for (name, (x, z)) in &track.stations {
                label(to_screen(v, rect, *x, *z), name, 14.0, TEXT);
            }
        }
        if !m.hide_numbers {
            for &(at, _, name) in numbers.iter().filter(|n| !n.1) {
                label(at, name, 12.0, TEXT);
            }
        }
        if !m.hide_track_names && v.scale >= TRACK_NAMES_SCALE {
            for mark in &track.map.markers {
                let s = to_screen(v, rect, mark.at.0, mark.at.1);
                let col = if mark.kind == MarkerKind::Platform { TEXT } else { MUTED };
                if rect.contains(s) {
                    painter.circle_stroke(s, 2.5, Stroke::new(1.0, col));
                    label(s, &mark.name, 11.0, col);
                }
            }
        }

        // missing objects: always shown, a red diamond (shape and colour), not switched off
        let mut hovered_missing: Option<(f32, usize)> = None;
        for (i, mo) in m.missing.iter().enumerate() {
            let s = to_screen(v, rect, mo.x, mo.z);
            if !rect.expand(12.0).contains(s) {
                continue;
            }
            if let Some(p) = response.hover_pos() {
                let d = s.distance(p);
                if d <= HOVER_R && hovered_missing.is_none_or(|(best, _)| d < best) {
                    hovered_missing = Some((d, i));
                }
            }
            let r = 5.0;
            let diamond = vec![Pos2::new(s.x, s.y - r), Pos2::new(s.x + r, s.y), Pos2::new(s.x, s.y + r), Pos2::new(s.x - r, s.y)];
            painter.add(Shape::convex_polygon(diamond, BAD, Stroke::new(1.0, TEXT)));
        }

        // a click picks a train for the details, a click elsewhere closes them
        if response.clicked() {
            m.picked = hovered.map(|h| h.1);
        }

        // hover: a missing object's path, else the train's number and its vehicle count
        if let Some((_, i)) = hovered_missing {
            let mo = &m.missing[i];
            let mut text = format!("{}\n{}", tr("Fehlendes Objekt"), mo.path);
            if mo.approx {
                text.push('\n');
                text.push_str(&tr("Lage ungefähr: Kachelmitte"));
            }
            response.clone().on_hover_text(text);
        } else if let Some((_, ti)) = hovered {
            let t = &m.trains[ti];
            let name = if t.name.is_empty() { tr("Abgestellt") } else { t.name.clone() };
            let mut text = tf("{} · {} Fahrzeuge", &[&name, &t.vehicles]);
            if t.player {
                text = format!("{}\n{}", tr("Spielerzug"), text);
            }
            response.clone().on_hover_text(text);
        }

        // hint, failed tiles and "all of it"
        painter.text(rect.left_bottom() + Vec2::new(12.0, -10.0), Align2::LEFT_BOTTOM, tr("Ziehen: verschieben · Mausrad: zoomen"), FontId::proportional(12.0), MUTED);
        if track.map.failed_tiles > 0 {
            let note = tf("{} Gleiskacheln konnten nicht gelesen werden", &[&track.map.failed_tiles]);
            painter.text(rect.left_bottom() + Vec2::new(12.0, -28.0), Align2::LEFT_BOTTOM, note, FontId::proportional(12.0), WARN);
        }
        // scale bar: the largest round length that stays under 140 pixels
        let metres = [10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0].into_iter().rfind(|l| l * v.scale <= 140.0).unwrap_or(10.0);
        let right = rect.right_bottom() + Vec2::new(-14.0, -14.0);
        let left = right - Vec2::new((metres * v.scale) as f32, 0.0);
        painter.line_segment([left, right], Stroke::new(2.0, TEXT));
        for end in [left, right] {
            painter.line_segment([end - Vec2::new(0.0, 4.0), end + Vec2::new(0.0, 4.0)], Stroke::new(2.0, TEXT));
        }
        let length = if metres >= 1000.0 { format!("{} km", metres / 1000.0) } else { format!("{metres} m") };
        painter.text(right - Vec2::new(0.0, 8.0), Align2::RIGHT_BOTTOM, length, FontId::proportional(12.0), TEXT);

        // controls at the top right: layers, zoom, all of it (missing objects are not a layer: always shown)
        let bar = Rect::from_min_size(rect.right_top() + Vec2::new(-330.0, 10.0), Vec2::new(320.0, 28.0));
        let mut all = false;
        let mut zoom = 1.0;
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            all = ui.button(tr("Alles zeigen")).clicked();
            if ui.button("+").clicked() {
                zoom = 1.5;
            }
            if ui.button("−").clicked() {
                zoom = 1.0 / 1.5;
            }
            ui.menu_button(tr("Ebenen"), |ui| {
                for (hidden, name) in [(&mut m.hide_stations, "Bahnhöfe"), (&mut m.hide_numbers, "Zugnummern"), (&mut m.hide_track_names, "Gleisnamen")] {
                    let mut on = !*hidden;
                    if ui.checkbox(&mut on, tr(name)).changed() {
                        *hidden = !on;
                    }
                }
            });
        });
        if zoom != 1.0 {
            v.scale = (v.scale * zoom).clamp(MIN_SCALE, MAX_SCALE);
            m.moved = true;
        }
        m.view = Some(v);
        if all {
            m.moved = false;
        }

        // details of the picked train
        let mut close = false;
        let mut jump = None;
        if let Some(t) = m.picked.and_then(|i| m.trains.get(i)) {
            let panel = Rect::from_min_size(rect.right_top() + Vec2::new(-290.0, 48.0), Vec2::new(280.0, 170.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(panel), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(260.0);
                    ui.horizontal(|ui| {
                        ui.strong(if t.name.is_empty() { tr("Abgestellt") } else { t.name.clone() });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close = ui.button("✕").clicked());
                    });
                    if t.player {
                        ui.colored_label(ACCENT, tr("Spielerzug"));
                    }
                    ui.label(tf("{} Fahrzeuge", &[&t.vehicles]));
                    if let Some(secs) = t.start_secs {
                        let s = secs as u32;
                        ui.label(tf("Start {}", &[&format!("{:02}:{:02}", s / 3600 % 24, s / 60 % 60)]));
                    }
                    if !t.destination.is_empty() {
                        ui.label(tf("Ziel: {}", &[&t.destination]));
                    }
                    if ui.button(tr("Fahrzeuge zeigen")).clicked() {
                        jump = Some(t.index);
                    }
                });
            });
        }
        if close {
            m.picked = None;
        }
        if let Some(index) = jump {
            st.ed.section = Section::Vehicles;
            let consists = st.ed.consists.clone();
            App::select_train(st, consists.as_deref().map_or(&[][..], |c| &c[..]), Some(index), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_names_give_x_then_z() {
        assert_eq!(tile_of_file("-000047+000008.bin"), Some((-47, 8)));
        assert_eq!(tile_of_file("-000035-000044.bin"), Some((-35, -44)));
        assert_eq!(tile_of_file("+000000+000012.bin"), Some((0, 12)));
        assert_eq!(tile_of_file("loft.bin"), None);
    }
}
