//! Curve section ("Kurven (DCSV)") of the editor page: pick one of eight curves of the open
//! engine-simulation blueprint, edit its X/Y table, see it plotted, save it as `.dcsv`.
//!
//! Layout, behaviour and plot style are our own and not verified in a real RailWorks run. Saving always writes XML `.dcsv`
//! (also if the source was binary SERZ) after a numbered backup (`.bak`, `.bak1` ..).

use super::*;
use crate::theme::*;
use ts_core::curves::{self, CURVES};
use ts_core::dcsv::Row;
use crate::i18n::{tf, tr};

/// State of the curve section.
#[derive(Default)]
pub(crate) struct GraphState {
    sel: Option<usize>,
    path: Option<PathBuf>,
    /// X/Y as edited text.
    rows: Vec<(String, String)>,
    /// Row names are kept so saving does not lose them.
    names: Vec<String>,
    message: String,
}

/// "Nice" tick positions: 5-8 ticks from `lo` to `hi`.
pub(crate) fn nice_ticks(lo: f64, hi: f64) -> Vec<f64> {
    let span = (hi - lo).max(1e-9);
    let raw = span / 6.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| span / s <= 8.0).unwrap_or(10.0 * mag);
    let mut t = (lo / step).ceil() * step;
    let mut out = Vec::new();
    while t <= hi + step * 1e-6 && out.len() < 20 {
        out.push(if t.abs() < step * 1e-9 { 0.0 } else { t });
        t += step;
    }
    out
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn pts(rows: &[(String, String)]) -> Vec<(f64, f64)> {
    rows.iter()
        .filter_map(|(x, y)| Some((x.trim().replace(',', ".").parse().ok()?, y.trim().replace(',', ".").parse().ok()?)))
        .collect()
}

fn plot(ui: &mut egui::Ui, points: &[(f64, f64)], xl: &str, yl: &str) {
    let (resp, painter) = ui.allocate_painter(egui::vec2(ui.available_width().max(300.0), 280.0), egui::Sense::hover());
    let r = resp.rect;
    painter.rect_filled(r, 6.0, BG);
    let area = egui::Rect::from_min_max(r.min + egui::vec2(60.0, 10.0), r.max - egui::vec2(14.0, 34.0));
    if points.is_empty() {
        painter.text(r.center(), egui::Align2::CENTER_CENTER, &tr("Keine Punkte"), egui::FontId::proportional(14.0), MUTED);
        return;
    }
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for &(x, y) in points {
        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
    }
    if x1 - x0 < 1e-9 { x0 -= 1.0; x1 += 1.0; }
    if y1 - y0 < 1e-9 { y0 -= 1.0; y1 += 1.0; }
    let pad = (y1 - y0) * 0.05;
    let (y0, y1) = (y0 - pad, y1 + pad);
    let to = |(x, y): (f64, f64)| {
        egui::pos2(
            area.left() + ((x - x0) / (x1 - x0)) as f32 * area.width(),
            area.bottom() - ((y - y0) / (y1 - y0)) as f32 * area.height(),
        )
    };
    let font = egui::FontId::proportional(11.0);
    let grid = egui::Stroke::new(1.0, BORDER);
    for t in nice_ticks(x0, x1) {
        let p = to((t, y0));
        painter.line_segment([egui::pos2(p.x, area.top()), egui::pos2(p.x, area.bottom())], grid);
        painter.text(egui::pos2(p.x, area.bottom() + 3.0), egui::Align2::CENTER_TOP, fmt(t), font.clone(), MUTED);
    }
    for t in nice_ticks(y0, y1) {
        let p = to((x0, t));
        painter.line_segment([egui::pos2(area.left(), p.y), egui::pos2(area.right(), p.y)], grid);
        painter.text(egui::pos2(area.left() - 4.0, p.y), egui::Align2::RIGHT_CENTER, fmt(t), font.clone(), MUTED);
    }
    painter.rect_stroke(area, 0.0, egui::Stroke::new(1.0, MUTED), egui::StrokeKind::Inside);
    painter.text(egui::pos2(area.center().x, r.bottom() - 2.0), egui::Align2::CENTER_BOTTOM, xl, egui::FontId::proportional(12.0), TEXT);
    painter.text(egui::pos2(r.left() + 4.0, r.top() + 2.0), egui::Align2::LEFT_TOP, yl, egui::FontId::proportional(12.0), TEXT);
    let screen: Vec<egui::Pos2> = points.iter().map(|&p| to(p)).collect();
    painter.add(egui::Shape::line(screen.clone(), egui::Stroke::new(2.0, ACCENT)));
    for p in &screen {
        painter.circle_filled(*p, 3.0, ACCENT);
    }
    if let Some(m) = resp.hover_pos() {
        if let Some((i, p)) = screen.iter().enumerate().min_by(|a, b| a.1.distance(m).total_cmp(&b.1.distance(m))) {
            if p.distance(m) < 24.0 {
                painter.circle_stroke(*p, 6.0, egui::Stroke::new(2.0, WARN));
                let text = format!("{xl} {}  |  {yl} {}", fmt(points[i].0), fmt(points[i].1));
                let anchor = if p.x > area.center().x { egui::Align2::RIGHT_BOTTOM } else { egui::Align2::LEFT_BOTTOM };
                let at = *p + egui::vec2(if p.x > area.center().x { -8.0 } else { 8.0 }, -8.0);
                let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), TEXT);
                let rect = anchor.anchor_size(at, galley.size()).expand(4.0);
                painter.rect_filled(rect, 4.0, CARD);
                painter.galley(rect.min + egui::vec2(4.0, 4.0), galley, TEXT);
            }
        }
    }
}

impl App {
    /// The collapsible section; call when the open text is an engine simulation blueprint.
    pub(crate) fn graphs_section(&mut self, ui: &mut egui::Ui, serz: &std::path::Path, work: &std::path::Path) {
        egui::CollapsingHeader::new(RichText::new(tr("Kurven (DCSV)")).strong()).id_salt("curves_dcsv").default_open(false).show(ui, |ui| {
            ui.label(RichText::new(tr("Nicht gegen einen echten RailWorks-Lauf geprüft. Speichern schreibt XML-.dcsv und legt vorher eine nummerierte Sicherung (.bak, .bak1 …) an.")).color(MUTED).size(12.0));
            ui.horizontal_wrapped(|ui| {
                for (i, c) in CURVES.iter().enumerate() {
                    if ui.selectable_label(self.graphs.sel == Some(i), c.caption).clicked() {
                        let g = &mut self.graphs;
                        g.sel = Some(i);
                        g.rows.clear();
                        g.names.clear();
                        g.path = None;
                        let rw = PathBuf::from(self.railworks.trim());
                        match curves::load_curve(&self.ed.text, c, &rw, serz, &work.join("curve")) {
                            Ok(Some((path, rows))) => {
                                g.message = tf("{} Punkte aus {}", &[&rows.len(), &path.display()]);
                                g.rows = rows.iter().map(|r| (fmt(r.x as f64), fmt(r.y as f64))).collect();
                                g.names = rows.into_iter().map(|r| r.name).collect();
                                g.path = Some(path);
                            }
                            Ok(None) => g.message = curves::missing_message(c),
                            Err(e) => g.message = tf("Fehler: {}", &[&e]),
                        }
                    }
                }
            });
            let Some(i) = self.graphs.sel else { return };
            let c = CURVES[i];
            let g = &mut self.graphs;
            if !g.message.is_empty() {
                ui.label(RichText::new(&g.message).color(MUTED).size(12.0));
            }
            if g.path.is_none() {
                return;
            }
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(200.0);
                    ui.label(RichText::new(format!("{}  |  {}", c.x_label, c.y_label)).size(12.0).color(MUTED));
                    egui::ScrollArea::vertical().id_salt("curve_table").max_height(280.0).show(ui, |ui| {
                        let mut del = None;
                        for (k, (x, y)) in g.rows.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(x).desired_width(70.0));
                                ui.add(egui::TextEdit::singleline(y).desired_width(70.0));
                                if ui.small_button("x").clicked() {
                                    del = Some(k);
                                }
                            });
                        }
                        if let Some(k) = del {
                            g.rows.remove(k);
                            g.names.remove(k);
                        }
                        if ui.small_button(&tr("+ Zeile")).clicked() {
                            g.rows.push(("0".into(), "0".into()));
                            g.names.push(String::new());
                        }
                    });
                });
                ui.vertical(|ui| plot(ui, &pts(&g.rows), c.x_label, c.y_label));
            });
            ui.horizontal(|ui| {
                if ui.button("Save .DCSV").clicked() {
                    let parsed: Option<Vec<Row>> = g
                        .rows
                        .iter()
                        .zip(&g.names)
                        .map(|((x, y), n)| {
                            Some(Row { x: x.trim().replace(',', ".").parse().ok()?, y: y.trim().replace(',', ".").parse().ok()?, name: n.clone() })
                        })
                        .collect();
                    g.message = match (parsed, &g.path) {
                        (Some(rows), Some(p)) => match curves::save_curve(p, &rows) {
                            Ok(()) => tf("Gespeichert: {}", &[&p.display()]),
                            Err(e) => tf("Fehler: {}", &[&e]),
                        },
                        _ => tr("Nicht gespeichert: X/Y müssen Zahlen sein."),
                    };
                }
                if ui.button("Clear").clicked() {
                    *g = GraphState::default();
                }
            });
        });
    }
}
