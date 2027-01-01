//! The weather card shared by route and scenario: current weather, searchable list, rescan. It only reports what
//! was chosen; writing or marking is up to the caller.

use crate::i18n::tr;
use crate::theme::{MUTED, WARN};
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};
use ts_core::weather::WeatherRef;

pub(crate) enum WeatherAction {
    Choose(WeatherRef),
    Rescan,
}

/// What the route card keeps between frames; it belongs to one route.
#[derive(Default)]
pub(crate) struct RouteWeather {
    dir: PathBuf,
    /// Chosen in the list but not set yet; `None` = the current weather is shown.
    pub choice: Option<WeatherRef>,
    pub filter: String,
}

impl RouteWeather {
    /// Forgets choice and search when another route is shown.
    pub fn bind(&mut self, dir: &Path) {
        if self.dir != dir {
            *self = Self { dir: dir.to_path_buf(), ..Default::default() };
        }
    }

    /// `unlisted`: the provider of the current weather is not ticked yet, so choosing it again is a change too.
    pub fn choose(&mut self, w: WeatherRef, current: Option<&WeatherRef>, unlisted: bool) {
        self.choice = (unlisted || !current.is_some_and(|c| c.same(&w))).then_some(w);
    }
}

pub(crate) struct WeatherCard<'a> {
    /// Id salt of the list.
    pub salt: &'a str,
    /// `None` while the files are searched for the first time.
    pub list: Option<&'a [WeatherRef]>,
    /// The weather in the file.
    pub current: Option<&'a WeatherRef>,
    /// Said when the file names no weather.
    pub none_text: String,
    /// What the list shows as selected.
    pub shown: Option<&'a WeatherRef>,
    /// Whether another weather can be chosen.
    pub enabled: bool,
    pub loading: bool,
}

fn label(w: &WeatherRef) -> String {
    format!("{} · {}", w.provider, w.name())
}

impl WeatherCard<'_> {
    /// `beside` adds buttons right of the list.
    pub fn show(self, ui: &mut egui::Ui, filter: &mut String, beside: impl FnOnce(&mut egui::Ui)) -> Option<WeatherAction> {
        let mut action = None;
        let list = self.list.filter(|l| !l.is_empty());
        if self.current.is_none() {
            ui.label(RichText::new(&self.none_text).color(MUTED));
        }
        if let (Some(list), Some(c)) = (list, self.current) {
            if !list.iter().any(|w| w.same(c)) {
                ui.colored_label(WARN, tr("Das aktuelle Wetter wurde in den Assets nicht gefunden."));
            }
        }
        match self.list {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("Wetterdateien werden gesucht (auch in .ap) …")).color(MUTED));
                });
                return action;
            }
            Some([]) => {
                ui.label(tr("Keine Wetterdateien in Assets gefunden."));
            }
            Some(_) => {}
        }
        ui.horizontal(|ui| {
            if let Some(list) = list {
                ui.add_enabled_ui(self.enabled, |ui| {
                    // stays open on a click inside, for the search field
                    // opening the list scrolls to the selected weather (not drawn in the frame before = just opened)
                    let seen = ui.scope_id().with((self.salt, "list"));
                    let combo = egui::ComboBox::from_id_salt(self.salt)
                        .width(360.0)
                        .height(420.0)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .selected_text(self.shown.map(label).unwrap_or_default());
                    combo.show_ui(ui, |ui| {
                        // a fixed height: a popup that shrank for a short search result would not grow again
                        ui.set_min_height(390.0);
                        let search = ui.add(egui::TextEdit::singleline(filter).hint_text(tr("Suchen oder Pfad einfügen …")).desired_width(f32::INFINITY));
                        if ui.memory(|m| m.focused().is_none()) {
                            search.request_focus();
                        }
                        let now = ui.ctx().cumulative_frame_nr();
                        let (last, since) = ui.data(|d| d.get_temp::<(u64, u64)>(seen)).unwrap_or_default();
                        let since = if now > last + 1 { now } else { since };
                        ui.data_mut(|d| d.insert_temp(seen, (now, since)));
                        let mut picked = None;
                        // only the entries scroll, so the search field stays visible
                        egui::ScrollArea::vertical().max_height(350.0).min_scrolled_height(350.0).auto_shrink([false, false]).show(ui, |ui| {
                            let mut any = false;
                            for w in list.iter().filter(|w| w.matches(filter)) {
                                any = true;
                                let selected = self.shown.is_some_and(|s| s.same(w));
                                let row = ui.selectable_label(selected, label(w)).on_hover_text(w.path());
                                // the first frames only measure the list
                                if selected && now - since < 3 {
                                    row.scroll_to_me(Some(egui::Align::Center));
                                }
                                if row.clicked() {
                                    picked = Some(w.clone());
                                }
                            }
                            if !any {
                                ui.label(RichText::new(tr("Nichts gefunden")).color(MUTED));
                            }
                        });
                        if let Some(w) = picked {
                            action = Some(WeatherAction::Choose(w));
                            filter.clear();
                            ui.close();
                        }
                    })
                });
            }
            beside(ui);
            if ui.add_enabled(!self.loading, egui::Button::new(tr("Neu einlesen"))).on_hover_text(tr("Liest die Wetterdateien aus Assets noch einmal, zum Beispiel nach dem Installieren.")).clicked() {
                action = Some(WeatherAction::Rescan);
            }
            if self.loading {
                ui.spinner();
            }
        });
        // the path of what the list shows as selected, so it follows a new choice at once
        if let Some(w) = self.shown.filter(|_| list.is_some()) {
            ui.label(RichText::new(w.path()).color(MUTED).small());
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{epaint::Shape, Event, Modifiers, PointerButton, Pos2, Rect};

    fn weather(product: &str, name: &str) -> WeatherRef {
        WeatherRef { provider: "Acme".into(), product: product.into(), id: format!("Weather\\{name}.xml") }
    }

    /// One frame of the card; returns the drawn texts with their places and the action.
    fn frame(ctx: &egui::Context, list: &[WeatherRef], current: &WeatherRef, filter: &mut String, events: Vec<Event>) -> (Vec<(String, Rect)>, Option<WeatherAction>) {
        fn texts(shape: &Shape, out: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 800.0))), events, ..Default::default() };
        let mut action = None;
        let mut out = ctx.run_ui(input, |ui| {
            let card = WeatherCard { salt: "test", list: Some(list), current: Some(current), none_text: String::new(), shown: Some(current), enabled: true, loading: false };
            action = card.show(ui, filter, |_| {});
        });
        let mut found = Vec::new();
        out.shapes.iter().for_each(|s| texts(&s.shape, &mut found));
        out.textures_delta.clear();
        (found, action)
    }

    fn click(ctx: &egui::Context, list: &[WeatherRef], current: &WeatherRef, filter: &mut String, text: &str) -> Option<WeatherAction> {
        let (shown, _) = frame(ctx, list, current, filter, vec![]);
        let at = shown.iter().find(|t| t.0 == text).unwrap_or_else(|| panic!("{text} not drawn: {shown:?}")).1.center();
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(ctx, list, current, filter, vec![Event::PointerMoved(at), button(true)]);
        frame(ctx, list, current, filter, vec![button(false)]).1
    }

    #[test]
    fn a_pasted_path_narrows_the_list_and_choosing_reports_it() {
        let ctx = egui::Context::default();
        let list = [weather("Line", "Cloudy"), weather("Line", "Rain"), weather("Line2", "Snow")];
        let current = weather("Line", "Cloudy");
        let mut filter = "Acme\\Line\\".to_string();
        assert!(click(&ctx, &list, &current, &mut filter, "Acme · Cloudy").is_none());
        for _ in 0..3 {
            frame(&ctx, &list, &current, &mut filter, vec![]);
        }
        let drawn = frame(&ctx, &list, &current, &mut filter, vec![]).0;
        let has = |t: &str| drawn.iter().any(|d| d.0 == t);
        assert!(has("Acme · Rain") && !has("Acme · Snow"), "{drawn:?}");
        // choosing only reports the choice
        match click(&ctx, &list, &current, &mut filter, "Acme · Rain") {
            Some(WeatherAction::Choose(w)) => assert_eq!(w, list[1]),
            _ => panic!("nothing chosen"),
        }
        assert!(filter.is_empty());
    }

    #[test]
    fn the_opened_list_shows_the_current_weather() {
        let ctx = egui::Context::default();
        let list: Vec<WeatherRef> = (0..80).map(|i| weather("Line", &format!("W{i:02}"))).collect();
        let current = list[60].clone();
        let mut filter = String::new();
        click(&ctx, &list, &current, &mut filter, "Acme · W60");
        for _ in 0..30 {
            frame(&ctx, &list, &current, &mut filter, vec![]);
        }
        let drawn = frame(&ctx, &list, &current, &mut filter, vec![]).0;
        // the list is tall enough to choose from, not squeezed to a row or two
        let rows = drawn.iter().filter(|d| d.0.starts_with("Acme · W")).count();
        assert!(rows >= 10, "{rows} rows: {drawn:?}");
        // and it grows back after a search that left only one row
        for text in ["W07", ""] {
            filter = text.to_string();
            for _ in 0..30 {
                frame(&ctx, &list, &current, &mut filter, vec![]);
            }
        }
        let after = frame(&ctx, &list, &current, &mut filter, vec![]).0;
        let rows = after.iter().filter(|d| d.0.starts_with("Acme · W")).count();
        assert!(rows >= 10, "{rows} rows after searching: {after:?}");
        // the closed box plus the row in the list
        assert_eq!(drawn.iter().filter(|d| d.0 == "Acme · W60").count(), 2, "{drawn:?}");
        assert!(!drawn.iter().any(|d| d.0 == "Acme · W00"), "{drawn:?}");
    }

    #[test]
    fn a_weather_that_is_not_installed_is_shown_as_it_is() {
        let ctx = egui::Context::default();
        let list = [weather("Line", "Cloudy")];
        let current = weather("Gone", "Fog");
        let drawn = frame(&ctx, &list, &current, &mut String::new(), vec![]).0;
        let has = |t: &str| drawn.iter().any(|d| d.0 == t);
        assert!(has("Acme · Fog") && !has("Acme · Cloudy"), "{drawn:?}");
        assert!(has("Das aktuelle Wetter wurde in den Assets nicht gefunden."), "{drawn:?}");
    }

    #[test]
    fn the_route_choice_belongs_to_one_route() {
        let (a, b) = (weather("Line", "Cloudy"), weather("Line", "Rain"));
        let mut r = RouteWeather::default();
        r.bind(Path::new("one"));
        r.choose(b.clone(), Some(&a), false);
        r.filter = "x".into();
        r.bind(Path::new("one"));
        assert_eq!(r.choice, Some(b));
        r.bind(Path::new("two"));
        assert!(r.choice.is_none() && r.filter.is_empty());
        r.choose(a.clone(), Some(&a), false);
        assert!(r.choice.is_none());
        r.choose(a.clone(), Some(&a), true);
        assert_eq!(r.choice, Some(a));
    }
}
