//! The tiles of a train or consist, one per vehicle or folded run, with picture and badges; used by the scenario
//! workspace and the consist editor.

use super::*;
use crate::i18n::tr;
use crate::scenario_workspace::{elided, GAP};
use crate::theme::*;
use eframe::egui::{pos2, vec2, Rect, Sense};
use std::ops::Range;

/// Tiles of the strip: at least this wide (as many as fit share the row), always this high.
pub(crate) const TILE_MIN: f32 = 96.0;

const TILE_H: f32 = 64.0;

/// With pictures in the tiles (a setting) they are wider and higher.
const TILE_PIC_MIN: f32 = 124.0;

/// The picture on top of a tile (or its placeholder), the same size in every tile.
const TILE_PIC_H: f32 = 56.0;

/// The strip scrolls once it has more rows than this.
const STRIP_ROWS: usize = 3;

const STRIP_PIC_ROWS: usize = 2;

/// How high a tile is.
pub(crate) fn tile_height(pictures: bool) -> f32 {
    if pictures { TILE_H + TILE_PIC_H + 4.0 } else { TILE_H }
}

/// How many tiles fit into a row of `width`, and how wide each is.
pub(crate) fn tiles_per_row(width: f32, pictures: bool) -> (usize, f32) {
    let min = if pictures { TILE_PIC_MIN } else { TILE_MIN };
    let n = (((width + GAP) / (min + GAP)).floor() as usize).max(1);
    let w = ((width - GAP * (n - 1) as f32) / n as f32).max(1.0);
    (n, w)
}

/// Equal neighbours are folded into one tile only when the train does not fit into one row.
pub(crate) fn should_group(vehicles: usize, per_row: usize) -> bool {
    vehicles > per_row
}

/// The tiles of a strip as ranges of `keys`: without `grouped` one per entry; with it, runs of equal neighbours form one
/// tile, unless `unfolded(the run)` says it is shown one by one.
pub(crate) fn group_runs<K: PartialEq>(keys: &[K], grouped: bool, unfolded: impl Fn(Range<usize>) -> bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < keys.len() {
        let mut end = i + 1;
        if grouped {
            while end < keys.len() && keys[end] == keys[i] {
                end += 1;
            }
        }
        if end - i > 1 && unfolded(i..end) {
            out.extend((i..end).map(|k| k..k + 1));
        } else {
            out.push(i..end);
        }
        i = end;
    }
    out
}

/// The last line of a tile.
pub(crate) enum TileSub {
    Provider(String),
    Missing,
}

/// One tile of the strip.
pub(crate) struct Tile {
    /// Positions (train view) the tile stands for.
    pub(crate) span: Vec<usize>,
    /// "5 · Wagen", or "5–10" for a run.
    pub(crate) top: String,
    /// "×6" for a run or a missing blueprint used several times.
    pub(crate) count: Option<usize>,
    pub(crate) name: String,
    pub(crate) sub: TileSub,
    /// The marked replacement (readable name): shown under the struck-through old name.
    pub(crate) pending: Option<String>,
    /// The other marks of the vehicle ("gedreht", "+1 Kopie", …).
    pub(crate) note: Option<String>,
    pub(crate) missing: bool,
    pub(crate) selected: bool,
    /// Not selected, but a click on a replacement changes it too ("Gilt für").
    pub(crate) also: bool,
    /// A vehicle of the tile is turned round (with the marks); `true` inside = a mark changes that.
    pub(crate) turned: Option<bool>,
    /// The player drives a vehicle of the tile; `true` inside = only marked so far.
    pub(crate) player: Option<bool>,
    /// The vehicle shown: the marked replacement, else the one in the file.
    pub(crate) bp: BlueprintRef,
    /// Its picture, set by `strip`: `None` while it is read, `Some(None)` when it has none.
    pub(crate) pic: Option<Option<std::sync::Arc<crate::vehicle_pictures::Picture>>>,
    pub(crate) tooltip: Vec<String>,
}

/// Draws `tiles` in rows of `per_row` (each `tile_w` wide), joined by short lines; returns per tile its response.
pub(crate) fn tile_grid(ui: &mut egui::Ui, id: egui::Id, tiles: &[Tile], per_row: usize, tile_w: f32, pictures: bool) -> Vec<egui::Response> {
    let tile_h = tile_height(pictures);
    let rows = tiles.len().div_ceil(per_row.max(1));
    let height = rows as f32 * (tile_h + GAP) + 4.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut out = Vec::with_capacity(tiles.len());
    for (i, t) in tiles.iter().enumerate() {
        let (row, col) = (i / per_row, i % per_row);
        let rect = Rect::from_min_size(pos2(area.left() + col as f32 * (tile_w + GAP), area.top() + 4.0 + row as f32 * (tile_h + GAP)), vec2(tile_w, tile_h));
        let resp = ui.interact(rect, id.with(i), Sense::click_and_drag());
        if ui.is_rect_visible(rect.expand(4.0)) {
            paint_tile(ui, rect, t, resp.hovered(), pictures);
            if col + 1 < per_row && i + 1 < tiles.len() {
                let y = rect.center().y;
                ui.painter().rect_filled(Rect::from_min_max(pos2(rect.right() + 1.0, y - 1.0), pos2(rect.right() + GAP - 1.0, y + 1.0)), 0.0, BORDER);
            }
        }
        let tip = t.tooltip.clone();
        out.push(resp.on_hover_ui(move |ui| {
            for (k, line) in tip.iter().enumerate() {
                if k == 0 {
                    ui.label(RichText::new(line).monospace().size(12.5));
                } else {
                    ui.label(RichText::new(line).color(MUTED).size(12.5));
                }
            }
        }));
    }
    out
}

/// Turned round: two opposite arrows on a small badge, blue while it is only marked.
pub(crate) fn paint_turned(p: &egui::Painter, badge: Rect, marked: bool) {
    p.rect_filled(badge, 4.0, BG);
    let stroke = egui::Stroke::new(1.5, if marked { ACCENT } else { STRONG });
    let c = badge.center();
    for (y, dir) in [(c.y - 3.0, 1.0_f32), (c.y + 3.0, -1.0)] {
        let (tail, tip) = (pos2(c.x - 6.0 * dir, y), pos2(c.x + 6.0 * dir, y));
        p.line_segment([tail, tip], stroke);
        p.line_segment([tip, pos2(tip.x - 3.5 * dir, y - 2.5)], stroke);
        p.line_segment([tip, pos2(tip.x - 3.5 * dir, y + 2.5)], stroke);
    }
}

/// The player's vehicle: a little figure on a badge like the turned one.
pub(crate) fn paint_player(p: &egui::Painter, badge: Rect, marked: bool) {
    p.rect_filled(badge, 4.0, BG);
    let color = if marked { ACCENT } else { STRONG };
    let c = badge.center();
    p.circle_filled(pos2(c.x, c.y - 3.5), 3.0, color);
    let body = Rect::from_min_max(pos2(c.x - 5.0, c.y + 0.5), pos2(c.x + 5.0, c.y + 6.0));
    p.rect_filled(body, egui::CornerRadius { nw: 5, ne: 5, sw: 1, se: 1 }, color);
}

pub(crate) fn paint_tile(ui: &egui::Ui, rect: Rect, t: &Tile, hovered: bool, pictures: bool) {
    let p = ui.painter();
    let edge = if t.missing && t.pending.is_none() { BAD } else { BORDER };
    // a run: a second card peeking out at the top right
    if t.count.is_some_and(|n| n > 1) {
        let back = rect.translate(vec2(3.0, -3.0));
        p.rect_filled(back, 6.0, BG);
        p.rect_stroke(back, 6.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    }
    let fill = if t.selected {
        SEL
    } else if hovered {
        CARD_HOVER
    } else {
        CARD
    };
    p.rect_filled(rect, 6.0, fill);
    p.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    if t.also && !t.selected {
        p.rect_stroke(rect.shrink(0.5), 6.0, egui::Stroke::new(1.0, ACCENT.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    }
    if t.selected {
        p.rect_filled(Rect::from_min_max(pos2(rect.left() + 1.0, rect.bottom() - 3.0), pos2(rect.right() - 1.0, rect.bottom() - 1.0)), 1.0, ACCENT);
    }
    let x = rect.left() + 8.0;
    let inner = rect.width() - 16.0;
    // the picture, or a placeholder of the same size
    let area = Rect::from_min_size(pos2(x, rect.top() + 8.0), vec2(inner, TILE_PIC_H));
    if pictures {
    match &t.pic {
        Some(Some(pic)) => {
            let size = crate::vehicle_pictures::fit(pic.tex.resolution_vec2(), area.size());
            p.image(pic.tex.id(), Rect::from_center_size(area.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        none => {
            p.rect_filled(area, 4.0, BG);
            if none.is_some() {
                p.text(area.center(), egui::Align2::CENTER_CENTER, tr("Kein Bild"), egui::FontId::proportional(11.0), MUTED);
            }
        }
    }
    }
    // the turned badge sits in the corner of the picture
    if let Some(marked) = t.turned {
        paint_turned(p, Rect::from_min_size(pos2(area.right() - 22.0, area.top() + 2.0), vec2(20.0, 16.0)), marked);
    }
    if let Some(marked) = t.player.filter(|_| pictures) {
        let shift = if t.turned.is_some() { 44.0 } else { 22.0 };
        paint_player(p, Rect::from_min_size(pos2(area.right() - shift, area.top() + 2.0), vec2(20.0, 16.0)), marked);
    }
    // the text starts under the picture
    let rect = if pictures { Rect::from_min_max(pos2(rect.left(), area.bottom() - 2.0), rect.max) } else { rect };
    // top line: position and class or run, "×n" or the dot of a mark on the right
    let mut right_w = 0.0;
    if let Some(n) = t.count.filter(|n| *n > 1) {
        let g = p.layout_no_wrap(format!("×{n}"), egui::FontId::proportional(11.0), STRONG);
        right_w = g.size().x + 4.0;
        p.galley(pos2(rect.right() - 8.0 - g.size().x, rect.top() + 7.0), g, STRONG);
    } else if t.pending.is_some() || t.note.is_some() {
        p.circle_filled(pos2(rect.right() - 12.0, rect.top() + 14.0), 4.0, ACCENT);
        right_w = 12.0;
    }
    if t.pending.is_some() && t.count.is_some_and(|n| n > 1) {
        p.circle_filled(pos2(rect.right() - 12.0 - right_w, rect.top() + 14.0), 4.0, ACCENT);
        right_w += 12.0;
    }
    // without pictures the badges are part of the top line
    if let Some(marked) = t.turned.filter(|_| !pictures) {
        paint_turned(p, Rect::from_min_size(pos2(rect.right() - 26.0 - right_w, rect.top() + 6.0), vec2(20.0, 16.0)), marked);
        right_w += 22.0;
    }
    if let Some(marked) = t.player.filter(|_| !pictures) {
        paint_player(p, Rect::from_min_size(pos2(rect.right() - 26.0 - right_w, rect.top() + 6.0), vec2(20.0, 16.0)), marked);
        right_w += 22.0;
    }
    p.galley(pos2(x, rect.top() + 7.0), elided(ui, &t.top, egui::FontId::proportional(11.0), MUTED, inner - right_w), MUTED);
    match &t.pending {
        Some(new) => {
            let old = elided(ui, &t.name, egui::FontId::proportional(11.0), MUTED, inner);
            let r = Rect::from_min_size(pos2(x, rect.top() + 24.0), old.size());
            p.galley(r.min, old, MUTED);
            p.line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], egui::Stroke::new(1.0, MUTED));
            p.galley(pos2(x, rect.top() + 40.0), elided(ui, new, egui::FontId::proportional(12.5), STRONG, inner), STRONG);
        }
        None => {
            p.galley(pos2(x, rect.top() + 23.0), elided(ui, &t.name, egui::FontId::proportional(12.5), STRONG, inner), STRONG);
            let (text, color) = match (&t.note, &t.sub) {
                (Some(n), _) => (n.clone(), ACCENT),
                (None, TileSub::Missing) => (tr("fehlt"), BAD),
                (None, TileSub::Provider(s)) => (s.clone(), MUTED),
            };
            p.galley(pos2(x, rect.top() + 41.0), elided(ui, &text, egui::FontId::proportional(11.0), color, inner), color);
        }
    }
}

/// Drag and drop along a strip: paints where the dragged tile would go and, on release, returns (tile, place it is
/// put in front of; the number of tiles = at the end).
pub(crate) fn dropped(ui: &egui::Ui, resps: &[egui::Response]) -> Option<(usize, usize)> {
    let from = resps.iter().position(|r| r.dragged() || r.drag_stopped())?;
    let at = ui.ctx().pointer_latest_pos()?;
    let over = resps.iter().position(|r| r.rect.expand(4.0).contains(at))?;
    let rect = resps[over].rect;
    let after = at.x > rect.center().x;
    let to = over + usize::from(after);
    if to == from || to == from + 1 {
        return None;
    }
    if resps[from].drag_stopped() {
        return Some((from, to));
    }
    let x = if after { rect.right() + 2.0 } else { rect.left() - 2.0 };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    ui.painter().line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(3.0, crate::theme::ACCENT));
    None
}

impl App {
    /// Draws `tiles` (scrolling after [`STRIP_ROWS`] rows) and returns their responses.
    pub(crate) fn strip(&mut self, ui: &mut egui::Ui, id: &str, tiles: &mut [Tile], per_row: usize, tile_w: f32) -> Vec<egui::Response> {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let pictures = self.tile_pictures;
        for t in tiles.iter_mut().filter(|_| pictures) {
            t.pic = self.thumbs.lookup(ui.ctx(), self.index.as_ref(), &assets, &t.bp);
        }
        let max_h = if pictures { STRIP_PIC_ROWS } else { STRIP_ROWS } as f32 * (tile_height(pictures) + GAP) + 4.0;
        let mut out = Vec::new();
        egui::ScrollArea::vertical().id_salt(id).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
            out = tile_grid(ui, ui.scope_id().with(id), tiles, per_row, tile_w, pictures);
        });
        out
    }
}
