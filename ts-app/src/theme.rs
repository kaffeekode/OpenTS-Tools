//! Look and feel: colours, spacing and a few small widgets (cards, chips, stat tiles, navigation).

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, RichText, Sense, Stroke, StrokeKind, Vec2};

pub const BG: Color32 = Color32::from_rgb(14, 16, 22);
pub const SIDEBAR: Color32 = Color32::from_rgb(18, 20, 28);
pub const PANEL: Color32 = Color32::from_rgb(20, 23, 31);
pub const CARD: Color32 = Color32::from_rgb(27, 31, 41);
pub const CARD_HOVER: Color32 = Color32::from_rgb(33, 38, 50);
pub const BORDER: Color32 = Color32::from_rgb(42, 48, 62);
pub const TEXT: Color32 = Color32::from_rgb(228, 232, 240);
pub const MUTED: Color32 = Color32::from_rgb(146, 155, 174);
pub const ACCENT: Color32 = Color32::from_rgb(96, 142, 255);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(34, 46, 80);
pub const OK: Color32 = Color32::from_rgb(76, 198, 130);
pub const WARN: Color32 = Color32::from_rgb(240, 186, 82);
pub const BAD: Color32 = Color32::from_rgb(243, 100, 100);
/// Selected table row (TEXT on it 11.9:1, MUTED 5.2:1).
pub const SEL: Color32 = Color32::from_rgb(30, 40, 66);
/// 1 px dividers between rows, columns and panes.
pub const HAIRLINE: Color32 = Color32::from_rgb(36, 41, 54);

pub fn apply(ctx: &egui::Context) {
    // The app has one dark design; without this, Windows in light mode selects egui's light default style.
    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.extreme_bg_color = BG;
    v.faint_bg_color = Color32::from_rgb(24, 28, 37);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = Color32::from_rgb(52, 92, 190);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    let r = CornerRadius::same(8);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.corner_radius = r;
    for (w, fill) in [
        (&mut v.widgets.inactive, Color32::from_rgb(36, 41, 54)),
        (&mut v.widgets.hovered, Color32::from_rgb(45, 52, 70)),
        (&mut v.widgets.active, Color32::from_rgb(56, 70, 108)),
    ] {
        w.corner_radius = r;
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, BORDER);
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.scroll.bar_width = 8.0;
        use egui::TextStyle::*;
        s.text_styles.insert(Heading, FontId::proportional(24.0));
        s.text_styles.insert(Body, FontId::proportional(14.5));
        s.text_styles.insert(Button, FontId::proportional(14.0));
        s.text_styles.insert(Small, FontId::proportional(12.0));
        s.text_styles.insert(Monospace, FontId::monospace(13.0));
    });
}

/// A rounded panel with a thin border.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Card with a title line.
pub fn titled_card<R>(ui: &mut egui::Ui, title: &str, hint: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card(ui, |ui| {
        ui.label(RichText::new(title).size(16.0).strong());
        if !hint.is_empty() {
            ui.label(RichText::new(hint).color(MUTED).size(12.5));
        }
        ui.add_space(6.0);
        add(ui)
    })
}

/// How strongly a chip or tab badge is filled with its own text colour (more costs contrast).
const CHIP_TINT: f32 = 0.09;

/// A small rounded label such as a status badge.
pub fn chip(ui: &mut egui::Ui, text: impl Into<String>, color: Color32) -> egui::Response {
    let text: String = text.into();
    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(12.5), color);
    let size = galley.size() + Vec2::new(18.0, 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(10), color.gamma_multiply(CHIP_TINT));
    ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, color.gamma_multiply(0.45)), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// A number with a caption, filling the width of the (column) `ui`.
pub fn stat_tile(ui: &mut egui::Ui, value: impl Into<String>, label: &str, color: Color32) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(value.into()).size(28.0).strong().color(color));
            ui.label(RichText::new(label).color(MUTED).size(12.5));
        });
}

/// Lays stat tiles out in rows of `per_row` equal columns.
pub fn stat_grid(ui: &mut egui::Ui, per_row: usize, tiles: Vec<(String, &str, Color32)>) {
    for row in tiles.chunks(per_row) {
        ui.columns(per_row, |cols| {
            for (i, (value, label, color)) in row.iter().enumerate() {
                stat_tile(&mut cols[i], value.clone(), label, *color);
            }
        });
    }
}

/// A button in the accent colour for the main action of a card.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(PRIMARY))
}

/// A button for a destructive action.
pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(Color32::from_rgb(170, 58, 58)))
}

/// A vertical navigation entry (icon above a label). Returns true when clicked.
pub fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> bool {
    let size = Vec2::new(ui.available_width(), 64.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let rect = rect.shrink2(Vec2::new(8.0, 2.0));
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(10), ACCENT_SOFT);
    } else if hovered {
        ui.painter().rect_filled(rect, CornerRadius::same(10), CARD_HOVER);
    }
    let color = if selected { Color32::WHITE } else if hovered { TEXT } else { MUTED };
    ui.painter().text(rect.center_top() + Vec2::new(0.0, 12.0), egui::Align2::CENTER_TOP, icon, FontId::proportional(22.0), color);
    ui.painter().text(rect.center_bottom() - Vec2::new(0.0, 8.0), egui::Align2::CENTER_BOTTOM, label, FontId::proportional(11.5), color);
    resp.clicked()
}

/// A pill-shaped tab. Returns true when clicked.
pub fn tab_pill(ui: &mut egui::Ui, label: &str, badge: Option<(String, Color32)>, selected: bool) -> bool {
    let font = FontId::proportional(14.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, TEXT);
    let badge_galley = badge
        .as_ref()
        .map(|(t, c)| ui.painter().layout_no_wrap(t.clone(), FontId::proportional(11.5), *c));
    let badge_w = badge_galley.as_ref().map(|g| g.size().x + 14.0 + 6.0).unwrap_or(0.0);
    let size = Vec2::new(galley.size().x + 14.0 + badge_w, 32.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(16), ACCENT_SOFT);
        ui.painter().rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, ACCENT.gamma_multiply(0.6)), StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(16), CARD_HOVER);
    }
    let color = if selected { Color32::WHITE } else { MUTED };
    let text_pos = egui::pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(text_pos, galley.clone(), color);
    if let (Some(g), Some((_, c))) = (badge_galley, badge) {
        let b = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 7.0 + galley.size().x + 6.0, rect.center().y - 9.0),
            Vec2::new(g.size().x + 12.0, 18.0),
        );
        // on a dark base, so that the number stays readable on a hovered or selected pill
        ui.painter().rect_filled(b, CornerRadius::same(9), BG);
        ui.painter().rect_filled(b, CornerRadius::same(9), c.gamma_multiply(CHIP_TINT));
        ui.painter().galley(b.center() - g.size() / 2.0, g, c);
    }
    resp.clicked()
}

/// One table row of full width where the WHOLE row is the click target: use `clicked`, `double_clicked` and
/// `secondary_clicked` of the returned response. `cells` lays the cells out left to right (see [`row_cell`]); labels
/// in it are not selectable, so a click on the text reaches the row, while buttons and check boxes in it keep their
/// own clicks. Hover fills the row with HOVER, a selected row is SEL with a 2 px ACCENT edge on the left; no stripes.
pub fn table_row(ui: &mut egui::Ui, id: egui::Id, height: f32, selected: bool, cells: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, SEL);
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height())), CornerRadius::ZERO, ACCENT);
        } else if resp.contains_pointer() {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, CARD_HOVER);
        }
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.style_mut().interaction.selectable_labels = false;
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    cells(&mut child);
    resp
}

/// A cell of fixed `width` in a [`table_row`] (or a header line laid out left to right); its content is clipped.
pub fn row_cell<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let h = ui.available_height().min(ui.spacing().interact_size.y);
    let (_, rect) = ui.allocate_space(Vec2::new(width.max(0.0), h));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    c.set_clip_rect(rect.intersect(ui.clip_rect()));
    add(&mut c)
}

/// Shows `path` in the file manager: a folder is opened, a file (e.g. an `.ap`) is selected in its folder. The path
/// is passed as one argument (no shell); the file manager's exit code says nothing about success and is ignored.
pub fn open_in_explorer(path: &std::path::Path) {
    let p = path.to_string_lossy().replace('/', "\\");
    let mut cmd = std::process::Command::new("explorer.exe");
    if path.is_file() {
        cmd.arg(format!("/select,{p}"));
    } else {
        cmd.arg(p);
    }
    let _ = cmd.spawn();
}

/// A small frameless folder button (drawn icon, 20 px visible, 24 px click area) that shows `path` in the file manager
/// ([`open_in_explorer`]). Hover shows the full path; disabled (with `hint` and the path) when `path` is `None` or does
/// not exist.
pub fn folder_button(ui: &mut egui::Ui, path: Option<&std::path::Path>, hint: &str) -> egui::Response {
    folder_button_with(ui, hint, || path.map(|p| p.to_path_buf()))
}

/// [`folder_button`] with the path computed only while the button is visible (for long lists).
pub fn folder_button_with(ui: &mut egui::Ui, hint: &str, path: impl FnOnce() -> Option<std::path::PathBuf>) -> egui::Response {
    let size = Vec2::splat(24.0);
    // rough position check (the exact place depends on the layout); far outside the view nothing is computed
    let probe = egui::Rect::from_center_size(ui.next_widget_position(), size * 2.0);
    if !ui.is_rect_visible(probe) {
        return ui.allocate_exact_size(size, Sense::hover()).1;
    }
    let path = path();
    let exists = path.as_ref().is_some_and(|p| p.exists());
    let (rect, resp) = ui.allocate_exact_size(size, if exists { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let color = if !exists {
            MUTED.gamma_multiply(0.45)
        } else if resp.hovered() {
            ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(4), CARD_HOVER);
            TEXT
        } else {
            MUTED
        };
        paint_icon(ui.painter(), rect, 14.0, Icon::Folder, color);
    }
    let shown = path.as_ref().map(|p| p.to_string_lossy().replace('/', "\\")).unwrap_or_default();
    let resp = if exists {
        resp.on_hover_text(format!("{hint}\n{shown}"))
    } else {
        let missing = crate::i18n::tr("Ordner nicht vorhanden");
        resp.on_hover_text(if shown.is_empty() { format!("{hint}\n{missing}") } else { format!("{hint}\n{missing}: {shown}") })
    };
    if resp.clicked() && !resp.double_clicked() {
        if let Some(p) = &path {
            open_in_explorer(p);
        }
    }
    resp
}

// ---------------------------------------------------------------------------------------------------------------
// Workspace look (UI-Feinschliff): drawn icons, the outlined tag, fitted paths.

/// Text on a cell that should stand out (the file name of a path).
pub const STRONG: Color32 = Color32::from_rgb(246, 248, 252);
/// Fill of the one primary button of a view (white text on it 5.0:1).
pub const PRIMARY: Color32 = Color32::from_rgb(58, 104, 220);

/// The drawn icons (one colour, 1.5 px strokes with round ends).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Folder,
    Warning,
    Dot,
    Ring,
    Check,
    Cross,
    ArrowRight,
    ArrowLeft,
    ChevronRight,
    ChevronLeft,
    Dots,
    Eye,
    EyeOff,
}

/// Draws `icon` into the square of side `size` centred in `rect`.
pub fn paint_icon(p: &egui::Painter, rect: egui::Rect, size: f32, icon: Icon, color: Color32) {
    let r = egui::Rect::from_center_size(rect.center(), Vec2::splat(size));
    let at = |x: f32, y: f32| egui::pos2(r.left() + x * size, r.top() + y * size);
    let stroke = Stroke::new(1.5, color);
    let line = |pts: &[(f32, f32)]| {
        let pts: Vec<egui::Pos2> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        // round ends
        for q in [pts[0], pts[pts.len() - 1]] {
            p.circle_filled(q, 0.75, color);
        }
        p.line(pts, stroke);
    };
    match icon {
        Icon::Folder => {
            let pts: Vec<egui::Pos2> = [(0.08, 0.22), (0.4, 0.22), (0.5, 0.33), (0.92, 0.33), (0.92, 0.82), (0.08, 0.82)].iter().map(|&(x, y)| at(x, y)).collect();
            p.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Warning => {
            let pts: Vec<egui::Pos2> = [(0.5, 0.08), (0.95, 0.88), (0.05, 0.88)].iter().map(|&(x, y)| at(x, y)).collect();
            p.add(egui::Shape::closed_line(pts, stroke));
            line(&[(0.5, 0.38), (0.5, 0.6)]);
            p.circle_filled(at(0.5, 0.74), (0.07 * size).max(1.0), color);
        }
        Icon::Dot => {
            p.circle_filled(r.center(), 0.3 * size, color);
        }
        Icon::Ring => {
            p.circle_stroke(r.center(), 0.27 * size, Stroke::new(1.2, color));
        }
        Icon::Check => line(&[(0.15, 0.52), (0.4, 0.76), (0.85, 0.28)]),
        Icon::Cross => {
            line(&[(0.24, 0.24), (0.76, 0.76)]);
            line(&[(0.76, 0.24), (0.24, 0.76)]);
        }
        Icon::ArrowRight => {
            line(&[(0.12, 0.5), (0.88, 0.5)]);
            line(&[(0.6, 0.24), (0.88, 0.5), (0.6, 0.76)]);
        }
        Icon::ArrowLeft => {
            line(&[(0.88, 0.5), (0.12, 0.5)]);
            line(&[(0.4, 0.24), (0.12, 0.5), (0.4, 0.76)]);
        }
        Icon::ChevronRight => line(&[(0.38, 0.25), (0.63, 0.5), (0.38, 0.75)]),
        Icon::ChevronLeft => line(&[(0.62, 0.25), (0.37, 0.5), (0.62, 0.75)]),
        Icon::Eye | Icon::EyeOff => {
            line(&[(0.05, 0.5), (0.27, 0.27), (0.5, 0.2), (0.73, 0.27), (0.95, 0.5), (0.73, 0.73), (0.5, 0.8), (0.27, 0.73), (0.05, 0.5)]);
            p.circle_stroke(at(0.5, 0.5), 0.13 * size, stroke);
            if matches!(icon, Icon::EyeOff) {
                line(&[(0.15, 0.88), (0.85, 0.12)]);
            }
        }
        Icon::Dots => {
            for x in [0.2, 0.5, 0.8] {
                p.circle_filled(at(x, 0.5), (0.08 * size).max(1.2), color);
            }
        }
    }
}

/// A tab as text (14, 28 high, padding 12): the chosen one on ACCENT_SOFT in TEXT, the others MUTED; HOVER behind
/// a hovered one. `count` adds a counter badge (BAD when the count is a problem).
pub fn tab_text(ui: &mut egui::Ui, label: &str, count: Option<(usize, Color32)>, selected: bool) -> egui::Response {
    let color = if selected { TEXT } else { MUTED };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(14.0), color);
    let badge = count.map(|(n, c)| (ui.painter().layout_no_wrap(n.to_string(), FontId::monospace(12.5), c), c));
    let badge_w = badge.as_ref().map(|(g, _)| (g.size().x + 12.0).max(18.0) + 6.0).unwrap_or(0.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + badge_w + 24.0, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(rect, CornerRadius::same(6), ACCENT_SOFT);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(6), CARD_HOVER);
        }
        let text_pos = egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
        let text_right = text_pos.x + galley.size().x;
        ui.painter().galley(text_pos, galley, color);
        if let Some((g, c)) = badge {
            let r = egui::Rect::from_min_size(egui::pos2(text_right + 6.0, rect.center().y - 9.0), Vec2::new((g.size().x + 12.0).max(18.0), 18.0));
            ui.painter().rect_filled(r, CornerRadius::same(9), CARD);
            ui.painter().galley(r.center() - g.size() / 2.0, g, c);
        }
    }
    resp
}

/// An icon of `size` (12 or 16) as a widget of its own.
pub fn icon(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_icon(ui.painter(), rect, size, icon, color);
    }
    resp
}

/// A frameless icon button: 16 px icon on a 24 px click area, HOVER behind it on hover.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, color: Color32, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        if enabled && resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(4), CARD_HOVER);
        }
        paint_icon(ui.painter(), rect, 16.0, icon, if enabled { color } else { color.gamma_multiply(0.45) });
    }
    resp
}

/// Badge style 2: an outlined tag (text 12.5 in `color`, 1 px edge in `color`×0.45, no fill, 18 high, radius 4).
pub fn outline_tag(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.5), color);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(galley.size().x + 12.0, 18.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, color.gamma_multiply(0.45)), StrokeKind::Inside);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    resp
}

/// How a part of a fitted path is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRole {
    /// Provider, separators and the folders in between.
    Muted,
    /// Product.
    Text,
    /// File name.
    Strong,
}

/// `text` cut to at most `max` characters, the cut marked with `…` at the end.
fn cut_end(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{keep}…")
}

/// The parts of a blueprint path that fit into `max` characters (paths are shown in a monospace font, so the width is
/// the character count times the glyph width). Full: `Provider\Product\folders\file` (file without `.xml`). Shortened
/// in this order until it fits: the folders in between become `…`; the product is cut at its end (at least 6
/// characters and `…`); the provider likewise; only provider-less `…\file`; at last the file name alone, cut at its end.
pub fn fit_path(provider: &str, product: &str, id: &str, max: usize) -> Vec<(String, PathRole)> {
    let id = id.replace('/', "\\");
    let (folders, file) = id.rsplit_once('\\').unwrap_or(("", &id));
    let file = file.strip_suffix(".xml").or_else(|| file.strip_suffix(".XML")).unwrap_or(file).to_string();
    let build = |prov: &str, prod: &str, mid: &str| {
        let mut v = vec![(prov.to_string(), PathRole::Muted), ("\\".to_string(), PathRole::Muted), (prod.to_string(), PathRole::Text), ("\\".to_string(), PathRole::Muted)];
        if !mid.is_empty() {
            v.push((format!("{mid}\\"), PathRole::Muted));
        }
        v.push((file.clone(), PathRole::Strong));
        v
    };
    let len = |v: &[(String, PathRole)]| v.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    let full = build(provider, product, folders);
    if len(&full) <= max {
        return full;
    }
    let mid = if folders.is_empty() { "" } else { "…" };
    let v = build(provider, product, mid);
    if len(&v) <= max {
        return v;
    }
    // characters left for the product (and then the provider) once the rest is set
    let room = |v: &[(String, PathRole)], part: usize| max.saturating_sub(len(v) - v[part].0.chars().count());
    let mut v = v;
    let n = room(&v, 2).max(7).min(product.chars().count());
    v[2].0 = cut_end(product, n);
    if len(&v) <= max {
        return v;
    }
    let n = room(&v, 0).max(7).min(provider.chars().count());
    v[0].0 = cut_end(provider, n);
    if len(&v) <= max {
        return v;
    }
    let short = vec![("…\\".to_string(), PathRole::Muted), (file.clone(), PathRole::Strong)];
    if len(&short) <= max {
        return short;
    }
    vec![(cut_end(&file, max.max(2)), PathRole::Strong)]
}

/// Width of one character of the path font (monospace 12.5).
pub fn path_char_width(ui: &egui::Ui) -> f32 {
    ui.ctx().fonts_mut(|f| f.glyph_width(&FontId::monospace(12.5), 'M')).max(1.0)
}

/// A blueprint path fitted into `width` (see [`fit_path`]): provider MUTED, product TEXT, file name STRONG, the
/// folders in between MUTED. Show the full path on hover.
pub fn bp_text_fit(ui: &egui::Ui, bp: &ts_core::route::BlueprintRef, width: f32, dim: bool) -> egui::text::LayoutJob {
    let max = (width / path_char_width(ui)).floor().max(2.0) as usize;
    let mut job = egui::text::LayoutJob::default();
    for (text, role) in fit_path(&bp.provider, &bp.product, &bp.id, max) {
        let color = match role {
            _ if dim => MUTED,
            PathRole::Muted => MUTED,
            PathRole::Text => TEXT,
            PathRole::Strong => STRONG,
        };
        job.append(&text, 0.0, egui::text::TextFormat { font_id: FontId::monospace(12.5), color, ..Default::default() });
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(v: &[(String, PathRole)]) -> String {
        v.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn paths_are_shortened_in_the_middle_first() {
        let (p, q, id) = ("DTG", "Class66Pack01", "RailVehicles\\Diesel\\Class66\\EWS\\class66_ews.xml");
        assert_eq!(joined(&fit_path(p, q, id, 200)), "DTG\\Class66Pack01\\RailVehicles\\Diesel\\Class66\\EWS\\class66_ews");
        assert_eq!(joined(&fit_path(p, q, id, 40)), "DTG\\Class66Pack01\\…\\class66_ews");
        // the product is cut at its end, at least 6 characters stay
        assert_eq!(joined(&fit_path(p, q, id, 30)), "DTG\\Class66Pack…\\…\\class66_ews");
        assert_eq!(joined(&fit_path(p, q, id, 26)), "DTG\\Class66…\\…\\class66_ews");
        // the provider too, then only the file name
        assert_eq!(joined(&fit_path("RailSimulatorUS", q, id, 29)), "RailSi…\\Class6…\\…\\class66_ews");
        assert_eq!(joined(&fit_path(p, q, id, 15)), "…\\class66_ews");
        assert_eq!(joined(&fit_path(p, q, id, 8)), "class66…");
        // roles: provider and folders muted, product text, file strong
        let roles: Vec<PathRole> = fit_path(p, q, id, 40).into_iter().map(|(_, r)| r).collect();
        assert_eq!(roles, vec![PathRole::Muted, PathRole::Muted, PathRole::Text, PathRole::Muted, PathRole::Muted, PathRole::Strong]);
        // forward slashes and no folders
        assert_eq!(joined(&fit_path("P", "Q", "a/b.xml", 50)), "P\\Q\\a\\b");
        assert_eq!(joined(&fit_path("P", "Q", "b.xml", 50)), "P\\Q\\b");
        assert!(fit_path(p, q, id, 30).iter().map(|(t, _)| t.chars().count()).sum::<usize>() <= 30);
    }

    /// Windows in light mode must not switch the app to egui's default light style.
    #[test]
    fn text_colours_have_enough_contrast() {
        let luminance = |c: Color32| {
            let part = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        };
        for fg in [TEXT, MUTED, ACCENT, OK, WARN, BAD] {
            for bg in [BG, SIDEBAR, PANEL, CARD, CARD_HOVER, SEL] {
                let ratio = (luminance(fg) + 0.05) / (luminance(bg) + 0.05);
                assert!(ratio >= 4.5, "{fg:?} on {bg:?}: {ratio:.2}");
            }
        }
        assert!((luminance(MUTED) + 0.05) / (luminance(ACCENT_SOFT) + 0.05) >= 4.5);
        // chips (on the darkest and lightest surface they sit on) and tab badges (on BG)
        for fg in [MUTED, ACCENT, OK, WARN, BAD] {
            for base in [BG, CARD] {
                let tint = fg.gamma_multiply(CHIP_TINT);
                let bg = base.blend(tint);
                let ratio = (luminance(fg) + 0.05) / (luminance(bg) + 0.05);
                assert!(ratio >= 4.5, "chip {fg:?} on {base:?}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn stays_dark_when_windows_is_light() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let input = egui::RawInput { system_theme: Some(egui::Theme::Light), ..Default::default() };
        let _ = ctx.run_ui(input, |_| {});
        let style = ctx.global_style();
        assert!(style.visuals.dark_mode);
        assert_eq!(style.visuals.extreme_bg_color, BG);
        assert_eq!(style.text_styles[&egui::TextStyle::Body].size, 14.5);
    }
}
