//! The one list of replacements under the strip of the scenario workspace: "Ersatz für n × name", "Gilt für" (which
//! vehicles a click changes), a search field and the candidates of the same class, best first ("Empfohlen" on the top
//! pick). A click on a candidate marks it at once. The candidates of other classes follow below; two quiet links at the end:
//! "Nur gleicher Fahrzeugtyp" hides those, "Anbieter verwalten" shows the provider choice in place of the list. As long as no provider is
//! loaded, the first-run choice of providers stands there instead.
//!
//! With the setting "Vorlage verwenden" or "Nichts vorauswählen" ([`ProviderMode`]) only the template and the providers
//! added for this scenario (`Library::extra`, gone with the next scenario) are offered; the link then adds providers for
//! this scenario only, and the first-run choice stands there while none is offered.
//!
//! A full blueprint path typed into the search field can be used directly (for vehicles outside the cache).
//!
//! Beside the panel, where the window is wide enough: the picture of the candidate under the pointer or highlighted
//! (else of the marked one); the vehicles of the train carry theirs in their tiles.

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_list_view::{parse_bp, ScenUi};
use crate::scenario_workspace::{elided, full_path, open_blueprint_folder, quiet, readable_name, repainted, scroll_into_view, step_index, Act, ReplTarget, WsScope, GAP};
use crate::theme::*;
use crate::vehicle_store::{checklist, effective_providers, room_below, Checklist, ProviderMode};
use eframe::egui::{pos2, vec2, Align, Layout, Margin, Rect, Sense};
use std::collections::BTreeSet;
use ts_core::assets::normalize;
use ts_core::vehicle_cache as vc;

/// Rows of the list.
const ROW: f32 = 40.0;
/// The panel is at most this wide.
const PANEL_W: f32 = 760.0;
/// The panel is not made narrower than this to give the pictures room.
const PANEL_MIN_W: f32 = 530.0;
/// Width of the picture column: at least, when the panel has to give way for it, at most.
const PIC_MIN_W: f32 = 170.0;
const PIC_W: f32 = 240.0;
const PIC_MAX_W: f32 = 320.0;
/// Space between the panel and the pictures.
const PIC_GAP: f32 = 12.0;
/// A picture is at most this high; the line naming it needs the other.
const PIC_H: f32 = 170.0;
const CAPTION_H: f32 = 20.0;

/// Widths of the panel and of the picture column (`None` = no room) in `avail`. Depends on the width alone, so that
/// nothing moves while the pictures come and go.
fn split_width(avail: f32) -> (f32, Option<f32>) {
    let pic = (avail - PANEL_W - PIC_GAP).clamp(PIC_W, PIC_MAX_W).min(avail - PANEL_MIN_W - PIC_GAP);
    if pic < PIC_MIN_W {
        (avail.min(PANEL_W), None)
    } else {
        ((avail - pic - PIC_GAP).min(PANEL_W), Some(pic))
    }
}

/// One row of the list.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    /// The blueprint path typed into the search field.
    Path,
    /// The vehicle itself without its repaint.
    Plain,
    /// Index into the vehicle cache; `true` = the recommended one.
    Vehicle(usize, bool),
    /// Head of the other classes with their count.
    Others(usize),
    Empty,
}

/// What the rows were made for: target, search, generation of the offered cache, recent count, history generation, other classes shown.
type RowsKey = (String, String, u64, usize, u64, bool, bool, bool);

/// State of the replacement list.
#[derive(Default)]
pub(crate) struct Library {
    pub query: String,
    /// The other classes are hidden (they are listed unless the user narrows the list).
    same_only: bool,
    rows: Vec<Row>,
    /// Candidates of the same class for the search.
    matching: usize,
    rows_key: Option<RowsKey>,
    /// Providers and packages ticked in the first-run choice; `None` until it starts with the route's own.
    first_ticks: Option<Checklist>,
    /// Providers added for this scenario only (setting "Vorlage verwenden" or "Nichts vorauswählen"), and whether
    /// their checklist is shown in place of the list.
    pub extra: Checklist,
    extra_open: bool,
    /// The candidate row highlighted with Up/Down in the search field (index into `rows`); shown while the field has
    /// the focus, Enter marks it.
    hl: Option<usize>,
    /// The search field, to know in `ws_keys` whether it has the focus.
    pub search_id: Option<egui::Id>,
    /// Scroll offset and height of the candidate rows in the last frame.
    cand_scroll: (f32, f32),
    /// The candidate whose picture is shown, set anew each frame.
    preview: Option<BlueprintRef>,
    /// Up/Down was used and the pointer has not moved since: the highlight decides, not the row under the pointer.
    by_keys: bool,
}

impl Library {
    pub fn highlighted(&self) -> bool {
        self.hl.is_some()
    }
}

/// The muted second line under "Keine passenden Fahrzeuge im Zwischenspeicher.": what to do next.
fn empty_hint(query: &str, others_open: bool, provider_link: &str) -> String {
    if !query.trim().is_empty() {
        tr("Anderen Suchbegriff versuchen oder die Suche leeren.")
    } else if !others_open {
        tf("Über „{}“ auch andere Fahrzeugtypen zeigen.", &[&tr("Andere Fahrzeugtypen …")])
    } else {
        tf("Über „{}“ weitere Anbieter hinzufügen.", &[&provider_link])
    }
}

/// The quiet link at the end of the list that changes the providers.
fn provider_link(mode: ProviderMode) -> String {
    match mode {
        ProviderMode::All => tr("Anbieter verwalten"),
        ProviderMode::Template => tr("Anbieter zusätzlich für dieses Szenario"),
        ProviderMode::Empty => tr("Anbieter für dieses Szenario"),
    }
}

/// Whether every word of the search is in the path or the name, as the candidate list matches (`vc::suggest`).
fn search_matches(query: &str, bp: &BlueprintRef, name: &str) -> bool {
    let (path, name) = (normalize(&bp.path()), name.to_lowercase());
    query.split_whitespace().map(str::to_lowercase).all(|w| path.contains(&w) || name.contains(&w))
}

/// A full blueprint path in the search field (`Provider\Product\…\name.xml`), else `None`.
pub(crate) fn typed_path(query: &str) -> Option<BlueprintRef> {
    let q = query.trim();
    let xml = q.len() > 4 && q.get(q.len() - 4..).is_some_and(|e| e.eq_ignore_ascii_case(".xml"));
    if xml && (q.contains('\\') || q.contains('/')) {
        parse_bp(q)
    } else {
        None
    }
}

/// The text of a scope with the number of vehicles it changes.
fn scope_label(t: &ReplTarget, s: WsScope) -> String {
    let n = t.targets(s).len();
    match s {
        WsScope::Selection if t.selected <= 1 => tr("nur dieses Fahrzeug"),
        WsScope::Selection => tf("nur die {} gewählten", &[&n]),
        WsScope::Train => tf("alle {} gleichen im Zug", &[&n]),
        WsScope::Scenario => tf("alle {} gleichen im Szenario", &[&n]),
    }
}

impl App {
    /// The replacement list for `t`; `can_mark` = a click may mark (loose file, trains read, no save running).
    pub(crate) fn replacement_panel(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, t: &ReplTarget, can_mark: bool) -> Option<Act> {
        let (width, pic_w) = split_width(ui.available_width());
        let mut act = None;
        st.ed.ws.lib.preview = None;
        let panel = egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0, BORDER)).corner_radius(8.0).show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            act = self.replacement_inner(ui, st, t, can_mark);
        });
        if let (Some(j), Some(Act::Assign(targets, new))) = (t.new_at, &act) {
            act = targets.first().map(|x| Act::InsertChange(x.consist, x.pos, j, new.clone()));
        }
        // while inserting, a chosen vehicle is a new one, not a replacement
        if let (Some(_), Some(Act::Assign(targets, new))) = (t.insert, &act) {
            act = targets.first().map(|x| Act::Insert(x.clone(), new.clone()));
        }
        if let Some(w) = pic_w {
            let at = pos2(panel.response.rect.right() + PIC_GAP, panel.response.rect.top());
            // the frame's stroke lies outside the panel's width
            let w = w.min(ui.max_rect().right() - at.x);
            self.replacement_picture(ui, at, w, st.ed.ws.lib.preview.as_ref());
        }
        act
    }

    /// The picture of the candidate at `at`, `width` wide. Painted only (no layout space), shrunk to the height left.
    fn replacement_picture(&mut self, ui: &mut egui::Ui, at: egui::Pos2, width: f32, candidate: Option<&BlueprintRef>) {
        let height = (ui.clip_rect().bottom() - at.y - PIC_GAP - CAPTION_H).min(PIC_H);
        let Some(bp) = candidate.filter(|_| height >= 48.0) else { return };
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let Some(pic) = self.pictures.get(ui.ctx(), self.index.as_ref(), &assets, bp) else { return };
        let size = crate::vehicle_pictures::fit(pic.tex.resolution_vec2(), vec2(width, height));
        let rect = Rect::from_min_size(at, size);
        ui.painter().image(pic.tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        ui.interact(rect, ui.scope_id().with("ws_picture"), Sense::hover()).on_hover_text(&pic.source);
        let name = format!("{} · {}", tr("Ersatz"), self.vehicle_name(&self.vehicle_cache(), bp));
        ui.painter().galley(pos2(at.x, rect.bottom() + 3.0), elided(ui, &name, egui::FontId::proportional(12.0), MUTED, width), MUTED);
    }

    fn replacement_inner(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, t: &ReplTarget, can_mark: bool) -> Option<Act> {
        let prefs = self.provider_prefs();
        let scoped = prefs.mode != ProviderMode::All;
        let (cache, offered_gen) = self.offered_cache(&st.ed.ws.lib.extra.selection());
        let scope = t.scope(&st.ed.ws.scope, &st.ed.vehicles_sel);
        let (want, source) = self.ws_want(&mut st.ed.ws, &t.key, &t.old, t.kind);
        let mut done = false;
        // head: what is replaced, which vehicles a click changes
        egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 16, bottom: 12 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                let n = t.targets(scope).len();
                // an empty train set: nothing to go behind
                let title = if t.insert == Some(0) {
                    tr("Neues Fahrzeug")
                } else if let Some(p) = t.insert {
                    tf("Neues Fahrzeug hinter Nr. {}", &[&p])
                } else if t.same { tf("Ersatz für {} × {}", &[&n, &t.name]) } else { tf("Ersatz für {} Fahrzeuge", &[&n]) };
                let class = crate::vehicle_store::want_label(want);
                let sub = if t.missing { tf("{} · nicht installiert", &[&class]) } else if t.old.provider.is_empty() { class } else { format!("{class} · {}", t.old.provider) };
                let room = ui.available_width();
                ui.allocate_ui_with_layout(vec2(room, 40.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new(title).size(15.0).strong().color(STRONG)).truncate()).on_hover_text(full_path(&t.old));
                    ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(MUTED)).truncate());
                });
                if t.insert.is_some_and(|p| p > 0) {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.button(tr("Fertig")).clicked() {
                            done = true;
                        }
                    });
                }
            });
            if t.scopes.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().button_padding.x = 7.0;
                    ui.label(RichText::new(tr("Gilt für")).size(12.0).color(MUTED));
                    for (s, _) in &t.scopes {
                        if ui.selectable_label(scope == *s, scope_label(t, *s)).clicked() {
                            st.ed.ws.scope = Some((st.ed.vehicles_sel.clone(), *s));
                        }
                    }
                });
            }
        });
        if let Some((done, total, progress)) = self.vehicle_scan_progress() {
            egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 8 }).show(ui, |ui| {
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                ui.painter().rect_filled(bar, 2.0, CARD);
                let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac.clamp(0.0, 1.0), 4.0)), 2.0, ACCENT);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tf("{} von {} Dateien gelesen", &[&done, &total])).color(MUTED).size(12.5));
                    if quiet(ui, &tr("Abbrechen")).clicked() {
                        progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            });
        }
        let mut act = done.then_some(Act::InsertDone);
        let panel_open = if scoped { st.ed.ws.lib.extra_open } else { self.provider_panel_open() };
        if panel_open {
            egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 12 }).show(ui, |ui| {
                if scoped {
                    self.extras_panel(ui, &mut st.ed.ws.lib, &prefs.template, prefs.mode);
                } else {
                    self.provider_panel(ui, false);
                }
            });
        } else if cache.selection.is_empty() {
            egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 12 }).show(ui, |ui| {
                self.first_run(ui, st, prefs.mode);
            });
        } else {
            if scoped {
                self.unloaded_note(ui, &cache.selection);
            }
            act = self.candidates(ui, st, t, scope, want, source, can_mark, &cache, offered_gen, &provider_link(prefs.mode)).or(act);
        }
        // end: two quiet links
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, HAIRLINE);
        egui::Frame::new().inner_margin(Margin { left: 8, right: 8, top: 4, bottom: 6 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                let lib = &mut st.ed.ws.lib;
                let others = if lib.same_only { tr("Andere Fahrzeugtypen …") } else { tr("Nur gleicher Fahrzeugtyp") };
                if !cache.selection.is_empty() && !panel_open && ui.button(&others).on_hover_text(tr("Zeigt auch Fahrzeuge anderer Fahrzeugtypen; ein voller Blueprint-Pfad im Suchfeld lässt sich direkt verwenden.")).clicked() {
                    lib.same_only = !lib.same_only;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let link = (prefs.mode != ProviderMode::All).then(|| provider_link(prefs.mode));
                    match link {
                        None => {
                            if quiet(ui, &provider_link(prefs.mode)).on_hover_text(tr("Anbieter hinzufügen oder entfernen, Zwischenspeicher neu einlesen.")).clicked() {
                                self.toggle_provider_panel();
                            }
                        }
                        Some(link) => {
                            if quiet(ui, &link).on_hover_text(tr("Anbieter nur für dieses Szenario hinzufügen oder entfernen; beim nächsten Szenario ist diese Auswahl wieder weg.")).clicked() {
                                lib.extra_open = !lib.extra_open;
                            }
                        }
                    }
                });
            });
        });
        act
    }

    /// Search field and candidate rows; a click marks the candidate for the vehicles of `scope`.
    #[allow(clippy::too_many_arguments)]
    fn candidates(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, t: &ReplTarget, scope: WsScope, want: vc::Want, source: vc::ClassSource, can_mark: bool, cache: &vc::VehicleCache, offered_gen: u64, provider_link: &str) -> Option<Act> {
        let usage = self.usage();
        let keys = st.ed.ws.keys;
        // the list never names the vehicle itself; of a repainted one it is a choice of its own
        let own: Vec<_> = t.targets(scope).iter().filter(|x| normalize(&x.old.path()) == t.key).cloned().collect();
        let painted = if t.insert.is_none() && t.new_at.is_none() && !t.missing { repainted(&st.ed.extras, &own).len() } else { 0 };
        let plain = painted > 0 && search_matches(&st.ed.ws.lib.query, &t.old, &t.name);
        let lib = &mut st.ed.ws.lib;
        let key: RowsKey = (t.key.clone(), lib.query.clone(), offered_gen, self.recent_vehicles.len(), self.swap_history_gen, lib.same_only, t.insert.is_some(), plain);
        if lib.rows_key.as_ref() != Some(&key) {
            let (main, others) = vc::suggest(cache, &t.old, want, &lib.query, None, &usage);
            let best = if lib.query.trim().is_empty() { vc::best_replacement(cache, &t.old, want, source, &usage).map(|(i, _)| i) } else { None };
            let mut rows = Vec::new();
            if typed_path(&lib.query).is_some() {
                rows.push(Row::Path);
            } else if main.is_empty() {
                rows.push(Row::Empty);
            }
            if plain {
                rows.retain(|r| !matches!(r, Row::Empty));
                rows.push(Row::Plain);
            }
            // "one more of these" is the common case: the vehicle itself is offered first
            if t.insert.is_some() && lib.query.trim().is_empty() {
                if let Some(i) = cache.vehicles().position(|v| normalize(&v.blueprint.path()) == t.key) {
                    rows.retain(|r| !matches!(r, Row::Empty));
                    rows.push(Row::Vehicle(i, false));
                }
            }
            rows.extend(main.iter().enumerate().map(|(k, (i, _))| Row::Vehicle(*i, k == 0 && best == Some(*i))));
            if !lib.same_only && !others.is_empty() {
                rows.push(Row::Others(others.len()));
                rows.extend(others.iter().map(|(i, _)| Row::Vehicle(*i, false)));
            }
            lib.matching = main.len();
            lib.rows = rows;
            lib.rows_key = Some(key);
            lib.hl = None;
        }
        let mut searching = false;
        egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                let count = tf("{} passend", &[&lib.matching]);
                let cw = ui.painter().layout_no_wrap(count.clone(), egui::FontId::proportional(12.0), MUTED).size().x;
                let field = ui.add(egui::TextEdit::singleline(&mut lib.query).hint_text(tr("Suchen …")).desired_width((ui.available_width() - cw - GAP).max(80.0)).min_size(vec2(0.0, 32.0)));
                if keys.find {
                    field.request_focus();
                }
                searching = keys.find || field.has_focus();
                lib.search_id = Some(field.id);
                field.on_hover_text(tr("Strg+F · ↑/↓ wählt, Enter merkt vor"));
                ui.label(RichText::new(count).size(12.0).color(MUTED));
            });
        });
        let rows = lib.rows.clone();
        // Up/Down in the search field: the highlighted candidate (only rows that can be marked)
        let moved = keys.cand_step != 0;
        if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
            lib.by_keys = false;
        }
        if moved {
            lib.by_keys = true;
            let can: Vec<bool> = rows.iter().map(|r| matches!(r, Row::Path | Row::Plain | Row::Vehicle(..))).collect();
            lib.hl = step_index(&can, lib.hl, keys.cand_step);
        }
        let hl = lib.hl.filter(|_| searching);
        let height = room_below(ui, 60.0);
        let mut scroll = egui::ScrollArea::vertical().id_salt("ws_candidates").max_height(height).auto_shrink([false, true]);
        if let (true, Some(h)) = (moved, hl) {
            let (offset, view_h) = lib.cand_scroll;
            let view_h = if view_h > 0.0 { view_h } else { height };
            scroll = scroll.vertical_scroll_offset(scroll_into_view(offset, view_h, h as f32 * ROW, ROW));
        }
        let empty_note = empty_hint(&lib.query, !lib.same_only, provider_link);
        let typed = typed_path(&lib.query);
        let targets = t.targets(scope).to_vec();
        // the replacement all these vehicles have marked already
        let pending = st.ed.ws.pend.swaps();
        let marks: BTreeSet<String> = targets.iter().map(|x| pending.get(x.consist, x.pos).map(|a| normalize(&a.new.path())).unwrap_or_default()).collect();
        let current = (marks.len() == 1 && t.insert.is_none() && t.new_at.is_none()).then(|| marks.into_iter().next()).flatten().filter(|m| !m.is_empty());
        let index = self.index.clone();
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let mut act = None;
        let row_bp = |r: &Row| match *r {
            Row::Path => typed.clone(),
            Row::Plain => Some(t.old.clone()),
            Row::Vehicle(i, _) => Some(cache.vehicle(i).blueprint.clone()),
            _ => None,
        };
        let lit_bp = hl.and_then(|h| rows.get(h)).and_then(row_bp);
        let marked_bp = current.as_ref().and_then(|_| targets.first()).and_then(|x| pending.get(x.consist, x.pos)).map(|a| a.new.clone());
        let mut hovered_bp = None;
        // Enter in the search field: the highlighted candidate, as a click would
        if keys.enter && can_mark {
            if let Some(bp) = lit_bp.clone() {
                act = Some(Act::Assign(targets.clone(), bp));
            }
        }
        let mut rule_note: Option<(String, bool)> = None;
        let out = egui::Frame::new().inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 4 }).show(ui, |ui| {
            scroll.show_rows(ui, ROW, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let first = range.start;
                for (k, row) in rows[range].iter().enumerate() {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    let line = first + k > 0;
                    let lit = hl == Some(first + k);
                    match *row {
                        Row::Empty => {
                            // what is missing, and under it (muted, smaller) the next step
                            let g = ui.painter().layout_no_wrap(tr("Keine passenden Fahrzeuge im Zwischenspeicher."), egui::FontId::proportional(12.5), MUTED);
                            ui.painter().galley(pos2(rect.left() + 8.0, rect.top() + 4.0), g, MUTED);
                            let g = elided(ui, &empty_note, egui::FontId::proportional(11.0), MUTED, rect.width() - 16.0);
                            ui.painter().galley(pos2(rect.left() + 8.0, rect.top() + 22.0), g, MUTED);
                        }
                        Row::Others(n) => {
                            let g = ui.painter().layout_no_wrap(tf("Andere Fahrzeugtypen ({})", &[&n]), egui::FontId::proportional(12.0), MUTED);
                            ui.painter().galley(pos2(rect.left() + 8.0, rect.bottom() - 8.0 - g.size().y), g, MUTED);
                        }
                        Row::Path => {
                            let Some(bp) = &typed else { continue };
                            let r = ui.interact(rect, ui.scope_id().with("ws_cand_path"), Sense::click());
                            candidate_row(ui, rect, &r, &tf("Pfad verwenden: {}", &[&readable_name(None, bp)]), &bp.provider, false, false, lit, line);
                            if r.hovered() {
                                hovered_bp = Some(bp.clone());
                            }
                            let r = r.on_hover_text(RichText::new(full_path(bp)).monospace());
                            if r.clicked() && can_mark {
                                act = Some(Act::Assign(targets.clone(), bp.clone()));
                            }
                        }
                        Row::Plain => {
                            let r = ui.interact(rect, ui.scope_id().with("ws_cand_plain"), Sense::click());
                            let on = current.as_deref() == Some(t.key.as_str());
                            candidate_row(ui, rect, &r, &tf("{} – ohne Lackierung (lackiert: {})", &[&t.name, &painted]), &t.old.provider, false, on, lit, line);
                            if r.hovered() {
                                hovered_bp = Some(t.old.clone());
                            }
                            let r = r.on_hover_text(tr("Dasselbe Fahrzeug, aber ohne die bisherige Lackierung (Reskin)."));
                            if r.clicked() && can_mark {
                                act = Some(Act::Assign(targets.clone(), t.old.clone()));
                            }
                        }
                        Row::Vehicle(i, rec) => {
                            let v = cache.vehicle(i);
                            let r = ui.interact(rect, ui.scope_id().with(("ws_cand", i)), Sense::click());
                            let on = current.as_deref() == Some(normalize(&v.blueprint.path()).as_str());
                            candidate_row(ui, rect, &r, &readable_name(Some(&v.name), &v.blueprint), &v.blueprint.provider, rec, on, lit, line);
                            if r.hovered() {
                                hovered_bp = Some(v.blueprint.clone());
                            }
                            let class = crate::vehicle_store::class_label(v.class);
                            let r = r.on_hover_ui(|ui| {
                                ui.label(RichText::new(full_path(&v.blueprint)).monospace().size(12.5));
                                ui.label(RichText::new(class).color(MUTED).size(12.5));
                                let n = self.swap_history.count(&t.old, &v.blueprint);
                                if n > 0 {
                                    ui.label(RichText::new(tf("{}× zuvor gewählt", &[&n])).color(MUTED).size(12.5));
                                }
                            });
                            if r.clicked() && can_mark {
                                act = Some(Act::Assign(targets.clone(), v.blueprint.clone()));
                            }
                            r.context_menu(|ui| {
                                if t.scopes.len() > 1 {
                                    ui.menu_button(tr("Zuweisen an"), |ui| {
                                        for (s, _) in &t.scopes {
                                            if ui.add_enabled(can_mark, egui::Button::new(scope_label(t, *s))).clicked() {
                                                act = Some(Act::Assign(t.targets(*s).to_vec(), v.blueprint.clone()));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                if !t.old.provider.is_empty() && ui.button(tr("Als Tauschregel speichern")).on_hover_text(tr("Merkt „bisher → neu“ in der Regeldatei neben dem Programm; die Regeln lassen sich später auf dieses oder mehrere angekreuzte Szenarien anwenden.")).clicked() {
                                    let preset = crate::scenario_swap_rules::load_presets().0.first().map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| tr("Meine Tauschregeln"));
                                    rule_note = Some(crate::scenario_swap_rules::add_rules(&preset, vec![ts_core::swap_rules::Rule { old: t.old.clone(), new: v.blueprint.clone() }]));
                                    ui.close();
                                }
                                if ui.button(tr("Pfad kopieren")).clicked() {
                                    ui.ctx().copy_text(v.blueprint.path());
                                    ui.close();
                                }
                                if ui.button(tr("Ordner öffnen")).clicked() {
                                    open_blueprint_folder(index.as_deref(), &assets, &v.blueprint);
                                    ui.close();
                                }
                            });
                        }
                    }
                }
            })
        });
        st.ed.ws.lib.cand_scroll = (out.inner.state.clamped_offset().y, out.inner.inner_rect.height());
        let under_pointer = hovered_bp.filter(|_| !(st.ed.ws.lib.by_keys && lit_bp.is_some()));
        st.ed.ws.lib.preview = under_pointer.or(lit_bp).or(marked_bp);
        if let Some(n) = rule_note {
            st.ed.msg = Some(n);
        }
        act
    }

    /// First use: no provider chosen yet (or, with a `mode` other than "all", none offered for this scenario). The same
    /// checklist with packages as everywhere else; on a route its providers come first and, except with "Nichts
    /// vorauswählen", are ticked. "Anbieter laden" stays visible under the scrolling list. With a `mode` other than "all"
    /// the picks count for this scenario only and only those not read yet are loaded.
    fn first_run(&self, ui: &mut egui::Ui, st: &mut ScenUi, mode: ProviderMode) {
        ui.spacing_mut().item_spacing.y = 6.0;
        // consists and train sets belong to no route
        let on_route = self.tab != Tab::Consists;
        let intro = if on_route { tr("Wähle die Anbieter, aus denen Ersatz kommen soll. Empfohlen: die Anbieter dieser Strecke.") } else { tr("Wähle die Anbieter, deren Fahrzeuge du nutzen willst") };
        ui.add(egui::Label::new(intro).wrap());
        let Some(entries) = self.provider_entries() else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(RichText::new(tr("Asset-Index wird aufgebaut …")).color(MUTED));
            });
            return;
        };
        // the route's providers come first
        if on_route && self.derived.is_none() && self.checking {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(RichText::new(tr("Prüfung läuft")).color(MUTED));
            });
            return;
        }
        let stock = self.derived.iter().filter(|_| on_route).flat_map(|d| d.stock.iter());
        let own: BTreeSet<String> = stock.filter_map(|p| p.split(['\\', '/']).next()).map(str::to_lowercase).filter(|p| entries.iter().any(|e| e.provider.to_lowercase() == *p)).collect();
        if on_route && own.is_empty() {
            ui.label(RichText::new(tr("Für diese Strecke ist kein Anbieter mit Fahrzeugen installiert.")).color(MUTED));
        }
        let mut list = entries.to_vec();
        list.sort_by_cached_key(|e| (!own.contains(&e.provider.to_lowercase()), e.provider.to_lowercase()));
        let cached = self.cached_counts();
        let lib = &mut st.ed.ws.lib;
        let ticks = lib.first_ticks.get_or_insert_with(|| {
            let mut c = Checklist::default();
            if mode != ProviderMode::Empty {
                c.add(&list.iter().filter(|e| own.contains(&e.provider.to_lowercase())).map(|e| e.provider.clone()).collect::<Vec<_>>());
            }
            c
        });
        let height = room_below(ui, 130.0);
        checklist(ui, "ws_first_run", &list, ticks, &cached, &BTreeSet::new(), &own, height);
        let picked = ticks.selection();
        let providers = picked.iter().map(|p| p.split('\\').next().unwrap_or(p).to_lowercase()).collect::<BTreeSet<_>>().len();
        let running = self.vehicle_scan_progress().is_some();
        ui.add_space(GAP);
        let b = egui::Button::new(RichText::new(tf("Anbieter laden ({})", &[&providers])).color(egui::Color32::WHITE).strong()).fill(PRIMARY).min_size(vec2(0.0, 32.0));
        let hover = if mode == ProviderMode::All { tr("Liest die Fahrzeuge dieser Anbieter im Hintergrund ein und merkt sie sich in vehicle_cache.txt neben dem Programm.") } else { tr("Bietet diese Anbieter für dieses Szenario an; noch nicht eingelesene werden im Hintergrund eingelesen und in vehicle_cache.txt neben dem Programm gemerkt.") };
        if ui.add_enabled(!picked.is_empty() && !running, b).on_hover_text(hover).clicked() {
            if mode == ProviderMode::All {
                self.start_vehicle_scan(picked, false);
            } else {
                lib.extra.add(&picked);
                let missing = self.unloaded_providers(&picked);
                if !missing.is_empty() {
                    self.load_providers_too(&missing);
                }
            }
        }
    }

    /// The checklist of the providers added for this scenario; those of the template show ticked and fixed.
    fn extras_panel(&self, ui: &mut egui::Ui, lib: &mut Library, template: &[String], mode: ProviderMode) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let (title, help) = if mode == ProviderMode::Template {
            (tr("Anbieter zusätzlich für dieses Szenario"), tr("Gilt nur, solange dieses Szenario offen ist; das nächste beginnt wieder mit der Vorlage."))
        } else {
            (tr("Anbieter für dieses Szenario"), tr("Gilt nur, solange dieses Szenario offen ist; das nächste beginnt wieder ohne Anbieter."))
        };
        ui.label(RichText::new(title).strong());
        ui.label(RichText::new(help).color(MUTED).size(12.0));
        let Some(list) = self.provider_entries() else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(RichText::new(tr("Asset-Index wird aufgebaut …")).color(MUTED));
            });
            return;
        };
        let locked: BTreeSet<String> = effective_providers(mode, template, &[]).unwrap_or_default().iter().map(|x| x.to_lowercase()).collect();
        let height = room_below(ui, 100.0);
        checklist(ui, "ws_extra_providers", &list, &mut lib.extra, &self.cached_counts(), &locked, &BTreeSet::new(), height);
        if quiet(ui, &tr("Schließen")).clicked() {
            lib.extra_open = false;
        }
    }

    /// With offered providers that are not read yet: how many, and "Laden".
    fn unloaded_note(&self, ui: &mut egui::Ui, offered: &[String]) {
        let missing = self.unloaded_providers(offered);
        if missing.is_empty() {
            return;
        }
        let running = self.vehicle_scan_progress().is_some();
        egui::Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tf("{} gewählte Anbieter sind noch nicht eingelesen.", &[&missing.len()])).color(WARN).size(12.5)).on_hover_text(missing.join(", "));
                if !running && quiet(ui, &tr("Laden")).on_hover_text(tr("Liest die Fahrzeuge dieser Anbieter im Hintergrund ein und merkt sie sich in vehicle_cache.txt neben dem Programm.")).clicked() {
                    self.load_providers_too(&missing);
                }
            });
        });
    }
}

/// Paints one candidate row: the keyboard highlight (`lit`), the marked one or hover filled, a hairline above (not next
/// to a filled row), the name, "Empfohlen" after it, the provider muted on the right.
#[allow(clippy::too_many_arguments)]
fn candidate_row(ui: &egui::Ui, rect: Rect, r: &egui::Response, name: &str, provider: &str, recommended: bool, on: bool, lit: bool, line: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    if lit {
        p.rect_filled(rect, 6.0, ACCENT_SOFT);
        p.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
    } else if on {
        p.rect_filled(rect, 6.0, SEL);
    } else if r.hovered() {
        p.rect_filled(rect, 6.0, CARD_HOVER);
    } else if line {
        p.rect_filled(Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(rect.right() - 8.0, rect.top() + 1.0)), 0.0, HAIRLINE);
    }
    let cy = rect.center().y;
    let prov = elided(ui, provider, egui::FontId::proportional(12.0), MUTED, rect.width() * 0.35);
    let prov_w = prov.size().x;
    p.galley(pos2(rect.right() - 8.0 - prov_w, cy - prov.size().y / 2.0), prov, MUTED);
    let x = rect.left() + 8.0;
    if on {
        p.circle_filled(pos2(rect.right() - 8.0 - prov_w - 12.0, cy), 4.0, ACCENT);
    }
    let chip = recommended.then(|| p.layout_no_wrap(tr("Empfohlen"), egui::FontId::proportional(11.0), ACCENT));
    let chip_w = chip.as_ref().map(|g| g.size().x + 12.0 + 8.0).unwrap_or(0.0);
    let g = elided(ui, name, egui::FontId::proportional(13.0), TEXT, (rect.width() - 16.0 - prov_w - 24.0 - chip_w).max(40.0));
    let nw = g.size().x;
    p.galley(pos2(x, cy - g.size().y / 2.0), g, TEXT);
    if let Some(g) = chip {
        let r = Rect::from_min_size(pos2(x + nw + 8.0, cy - g.size().y / 2.0 - 1.0), vec2(g.size().x + 12.0, g.size().y + 2.0));
        p.rect_filled(r, 4.0, if lit { SEL } else { ACCENT_SOFT });
        p.galley(pos2(r.left() + 6.0, r.top() + 1.0), g, ACCENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_keeps_the_vehicle_itself_by_its_name() {
        let bp = typed_path("Prov\\Prod\\RailVehicles\\Coach\\muster.xml").unwrap();
        for (query, want) in [("", true), ("example coach", true), ("muster", true), ("other", false)] {
            assert_eq!(search_matches(query, &bp, "Example Coach"), want, "{query}");
        }
    }

    #[test]
    fn a_typed_blueprint_path_is_recognised() {
        let b = typed_path(" Prov\\Prod\\RailVehicles\\Coach\\a b.XML ").unwrap();
        assert_eq!((b.provider.as_str(), b.product.as_str()), ("Prov", "Prod"));
        assert_eq!(b.id, "RailVehicles\\Coach\\a b.XML");
        assert!(typed_path("Prov/Prod/RailVehicles/x.xml").is_some());
        // plain search words are no path
        assert!(typed_path("ns icr").is_none());
        assert!(typed_path("coach.xml").is_none());
        assert!(typed_path("Prov\\Prod").is_none());
    }

    #[test]
    fn the_pictures_take_room_only_where_there_is_some() {
        // the smallest window: the panel keeps the whole width
        assert_eq!(split_width(532.0), (532.0, None));
        // the default window: the panel gives way
        assert_eq!(split_width(844.0), (592.0, Some(240.0)));
        // wide: the panel is full size, the pictures grow up to their limit
        assert_eq!(split_width(1062.0), (760.0, Some(290.0)));
        assert_eq!(split_width(1600.0), (760.0, Some(320.0)));
        for w in [400, 711, 712, 800, 1000] {
            let (panel, pic) = split_width(w as f32);
            assert!(panel + pic.map(|p| p + PIC_GAP).unwrap_or(0.0) <= w as f32);
        }
    }

    #[test]
    fn an_empty_list_names_the_next_step() {
        // a search finds nothing: change the search
        assert!(empty_hint("xyz", false, "Anbieter verwalten").contains("Suche"));
        // only the same type shown: the link that adds the other types
        assert!(empty_hint("", false, "Anbieter verwalten").contains("Andere Fahrzeugtypen …"));
        // all types shown already: the provider link of the setting
        assert!(empty_hint(" ", true, "Anbieter für dieses Szenario").contains("Anbieter für dieses Szenario"));
        assert_eq!(provider_link(ProviderMode::All), "Anbieter verwalten");
    }
}
