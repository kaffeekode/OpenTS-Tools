//! The weather card shared by route and scenario: current weather, searchable list, rescan. It only reports what
//! was chosen; writing or marking is up to the caller.

use crate::i18n::{tf, tr};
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

    pub fn choose(&mut self, w: WeatherRef, current: Option<&WeatherRef>) {
        self.choice = (!current.is_some_and(|c| c.same(&w))).then_some(w);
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
        let mut open_list = false;
        let list = self.list.filter(|l| !l.is_empty());
        ui.horizontal_wrapped(|ui| {
            let Some(c) = self.current else {
                ui.label(RichText::new(&self.none_text).color(MUTED));
                return;
            };
            ui.label(RichText::new(tf("Aktuell: {} / {} / {}", &[&c.provider, &c.product, &c.id])).color(MUTED));
            let usable = self.enabled && list.is_some() && !(c.provider.is_empty() && c.product.is_empty());
            let button = ui
                .add_enabled(usable, egui::Button::new(tr("In die Suche übernehmen")).small())
                .on_hover_text(tr("Schreibt Anbieter und Produkt des aktuellen Wetters ins Suchfeld und öffnet die Liste."));
            if button.clicked() {
                *filter = format!("{}\\{}\\", c.provider, c.product);
                open_list = true;
            }
        });
        if let (Some(list), Some(c)) = (list, self.current) {
            if !list.iter().any(|w| w.same(c)) {
                ui.colored_label(WARN, tr("Das aktuelle Wetter ist nicht unter den installierten Wetterdateien."));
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
                let combo = ui.add_enabled_ui(self.enabled, |ui| {
                    // stays open on a click inside, for the search field
                    let combo = egui::ComboBox::from_id_salt(self.salt)
                        .width(360.0)
                        .height(420.0)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .selected_text(self.shown.map(label).unwrap_or_default());
                    combo.show_ui(ui, |ui| {
                        let search = ui.add(egui::TextEdit::singleline(filter).hint_text(tr("Suchen oder Pfad einfügen …")).desired_width(f32::INFINITY));
                        if ui.memory(|m| m.focused().is_none()) {
                            search.request_focus();
                        }
                        let mut any = false;
                        let mut picked = None;
                        for w in list.iter().filter(|w| w.matches(filter)) {
                            any = true;
                            if ui.selectable_label(self.shown.is_some_and(|s| s.same(w)), label(w)).on_hover_text(w.path()).clicked() {
                                picked = Some(w.clone());
                            }
                        }
                        if !any {
                            ui.label(RichText::new(tr("Nichts gefunden")).color(MUTED));
                        }
                        if let Some(w) = picked {
                            action = Some(WeatherAction::Choose(w));
                            filter.clear();
                            ui.close();
                        }
                    })
                });
                let response = combo.inner.response;
                // only now: opened before the list is drawn, the click on the button would close it again
                if open_list {
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
                    ui.ctx().request_repaint();
                }
                if let Some(w) = self.shown {
                    response.on_hover_text(w.path());
                }
            }
            beside(ui);
            if ui.add_enabled(!self.loading, egui::Button::new(tr("Neu einlesen"))).on_hover_text(tr("Liest die Wetterdateien aus Assets noch einmal, zum Beispiel nach dem Installieren.")).clicked() {
                action = Some(WeatherAction::Rescan);
            }
            if self.loading {
                ui.spinner();
            }
        });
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
    fn the_button_fills_the_search_and_opens_the_list() {
        let ctx = egui::Context::default();
        let list = [weather("Line", "Cloudy"), weather("Line", "Rain"), weather("Line2", "Snow")];
        let current = weather("Line", "Cloudy");
        let mut filter = String::new();
        assert!(click(&ctx, &list, &current, &mut filter, "In die Suche übernehmen").is_none());
        assert_eq!(filter, "Acme\\Line\\");
        for _ in 0..3 {
            frame(&ctx, &list, &current, &mut filter, vec![]);
        }
        let drawn = frame(&ctx, &list, &current, &mut filter, vec![]).0;
        let has = |t: &str| drawn.iter().any(|d| d.0 == t);
        assert!(has("Acme · Rain") && !has("Acme · Snow"), "{drawn:?}");
        // pressed again while the list is open: it stays open
        click(&ctx, &list, &current, &mut filter, "In die Suche übernehmen");
        frame(&ctx, &list, &current, &mut filter, vec![]);
        assert!(frame(&ctx, &list, &current, &mut filter, vec![]).0.iter().any(|d| d.0 == "Acme · Rain"));
        // choosing only reports the choice
        match click(&ctx, &list, &current, &mut filter, "Acme · Rain") {
            Some(WeatherAction::Choose(w)) => assert_eq!(w, list[1]),
            _ => panic!("nothing chosen"),
        }
        assert!(filter.is_empty());
    }

    #[test]
    fn a_weather_that_is_not_installed_is_shown_as_it_is() {
        let ctx = egui::Context::default();
        let list = [weather("Line", "Cloudy")];
        let current = weather("Gone", "Fog");
        let drawn = frame(&ctx, &list, &current, &mut String::new(), vec![]).0;
        let has = |t: &str| drawn.iter().any(|d| d.0 == t);
        assert!(has("Acme · Fog") && !has("Acme · Cloudy"), "{drawn:?}");
        assert!(has("Das aktuelle Wetter ist nicht unter den installierten Wetterdateien."), "{drawn:?}");
    }

    #[test]
    fn the_route_choice_belongs_to_one_route() {
        let (a, b) = (weather("Line", "Cloudy"), weather("Line", "Rain"));
        let mut r = RouteWeather::default();
        r.bind(Path::new("one"));
        r.choose(b.clone(), Some(&a));
        r.filter = "x".into();
        r.bind(Path::new("one"));
        assert_eq!(r.choice, Some(b));
        r.bind(Path::new("two"));
        assert!(r.choice.is_none() && r.filter.is_empty());
        r.choose(a.clone(), Some(&a));
        assert!(r.choice.is_none());
    }
}
