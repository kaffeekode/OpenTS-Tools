//! The "Fahrplan" tab of a scenario: the stops of the player's train with arrival and departure. A change is marked
//! like every other change of the scenario and written by "Speichern".

use std::sync::Arc;

use super::*;
use crate::i18n::tr;
use crate::scenario_list_view::ScenUi;
use crate::theme::*;
use ts_core::scenario_marks::{signature, TrainOp};
use ts_core::scenario_stops::{stops, Stop, StopTimes};

const DAY: i64 = 86_400;

/// What the tab keeps between frames; lives in [`ScenUi`].
#[derive(Default)]
pub(crate) struct TimetableUi {
    /// The converted XML and train the stops were read from.
    source: Option<(Arc<String>, usize)>,
    stops: Vec<Stop>,
    /// The field being typed in: (stop, departure column, text).
    typing: Option<(usize, bool, String)>,
}

fn clock(secs: i64) -> String {
    let s = secs.rem_euclid(DAY);
    format!("{:02}:{:02}", s / 3600, s / 60 % 60)
}

/// "8:05", "08:05" or "08:05:30" as seconds after midnight.
fn parse_clock(text: &str) -> Option<i64> {
    let parts: Vec<i64> = text.trim().split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    match parts[..] {
        [h, m] if (0..24).contains(&h) && (0..60).contains(&m) => Some(h * 3600 + m * 60),
        [h, m, s] if (0..24).contains(&h) && (0..60).contains(&m) && (0..60).contains(&s) => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

/// The offset from `base` for the time of day `secs`. A time of day fits one offset per day: the one closest to the
/// old value is meant. `None` for a time before the scenario's start.
fn offset_from(base: i64, secs: i64, old: u32) -> Option<u32> {
    let mut offset = (secs - base).rem_euclid(DAY);
    if old > 0 {
        offset += (old as i64 - offset + DAY / 2).div_euclid(DAY) * DAY;
    }
    u32::try_from(offset).ok()
}

/// The values after typing `secs` (time of day) as arrival or departure; `base` is the start of the scenario. At the
/// last stop and at a "stop at" the arrival is the stored time itself; elsewhere it is the departure minus the time
/// the train stands.
fn retimed(old: StopTimes, base: i64, secs: i64, departure: bool, arrival_is_due: bool) -> Option<StopTimes> {
    let offset = offset_from(base, secs, old.due)?;
    if departure || arrival_is_due {
        // a stored 0 would mean "no time"
        if offset == 0 {
            return None;
        }
        return Some(StopTimes { due: offset, ..old });
    }
    // an arrival after the departure is a typing error
    let stands = old.due.checked_sub(offset)?;
    Some(StopTimes { duration: stands, ..old })
}

impl App {
    pub(crate) fn timetable_tab(&mut self, ui: &mut egui::Ui, st: &mut ScenUi, folder: &str, loose: bool) {
        let mut save = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                save = crate::scenario_pending::save_controls(ui, &mut st.ed.ws.pend);
            });
        });
        if save {
            self.start_save(st, folder, None);
        }
        let Some(consists) = st.ed.consists.clone() else {
            ui.spinner();
            return;
        };
        let marks = st.ed.ws.pend.swaps().scenario().clone();
        let shown = marks.preview(&consists);
        let player = shown.iter().find(|c| c.is_player);
        let Some(player) = player else {
            // some timetable scenarios mark none of their trains, though one of them has stops
            ui.colored_label(MUTED, tr("In diesem Szenario ist kein Zug als Spielerzug markiert."));
            return;
        };
        if player.service.is_none() {
            ui.colored_label(MUTED, tr("Der Spielerzug hat keine Halte."));
            return;
        }
        let train = player.index;
        // stop times count from the start of the scenario, not from the start time stored for the train
        let Some(start) = marks.props.start.or(st.ed.file.time_base).map(|s| s as i64) else {
            ui.colored_label(MUTED, tr("Die Startzeit des Szenarios ist nicht lesbar, deshalb gibt es keine Uhrzeiten."));
            return;
        };
        let xml = st.ed.extras.xml.clone();
        let t = &mut st.ed.timetable;
        if !t.source.as_ref().is_some_and(|(x, c)| Arc::ptr_eq(x, &xml) && *c == train) {
            t.stops = stops(&xml, train);
            t.typing = None;
            t.source = Some((xml, train));
        }
        if t.stops.is_empty() {
            ui.colored_label(MUTED, tr("Der Spielerzug hat keine Halte."));
            return;
        }
        // a train that is replaced or deleted has no times to edit; neither has a scenario that only lies in an archive
        let editable = loose && !marks.locked(train) && !st.ed.ws.pend.is_saving();
        let mut change: Option<(usize, StopTimes, StopTimes)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if !editable {
                ui.disable();
            }
            egui::Grid::new("timetable").num_columns(4).striped(true).min_row_height(30.0).spacing([24.0, 6.0]).show(ui, |ui| {
                for head in ["Halt", "Ankunft", "Abfahrt"] {
                    ui.colored_label(MUTED, tr(head));
                }
                ui.end_row();
                let last = t.stops.len() - 1;
                for (row, stop) in t.stops.iter().enumerate() {
                    let marked = marks.ops.iter().find_map(|o| match o {
                        TrainOp::Stop { consist, stop: s, times } if *consist == train && *s == stop.index => Some(*times),
                        _ => None,
                    });
                    let times = marked.unwrap_or(stop.times);
                    // a single label is centred in the row; only the destination needs a second line
                    if row == last {
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(&stop.name).extend());
                            ui.colored_label(MUTED, tr("Ziel"));
                        });
                    } else {
                        ui.add(egui::Label::new(&stop.name).extend());
                    }
                    let arrival_is_due = row == last || !stop.passengers;
                    let due = start + times.due as i64;
                    let arrival = if arrival_is_due { due } else { due - times.duration as i64 };
                    for (departure, value, exists) in [(false, arrival, true), (true, due, !arrival_is_due)] {
                        if !exists {
                            ui.label("");
                        } else if !times.timed {
                            ui.colored_label(MUTED, tr("ohne Zeit"));
                        } else {
                            let active = matches!(&t.typing, Some((i, d, _)) if *i == stop.index && *d == departure);
                            // a stored 0 means no time: the field stays empty instead of showing the scenario's start
                            let shown = if times.due == 0 { String::new() } else { clock(value) };
                            let mut text = match &t.typing {
                                Some((_, _, s)) if active => s.clone(),
                                _ => shown.clone(),
                            };
                            let changed_mark = marked.is_some_and(|_| {
                                let old_due = start + stop.times.due as i64;
                                let old = if departure || arrival_is_due { old_due } else { old_due - stop.times.duration as i64 };
                                old != value
                            });
                            let field = egui::TextEdit::singleline(&mut text).desired_width(64.0).text_color_opt(changed_mark.then_some(ACCENT));
                            // a fixed size: inside a grid the field would otherwise shrink and cut off the time
                            let r = ui.add_sized([72.0, 24.0], field);
                            if r.changed() {
                                t.typing = Some((stop.index, departure, text.clone()));
                            }
                            if r.lost_focus() && active {
                                t.typing = None;
                                // an untouched or unreadable text changes nothing
                                if let Some(new) = parse_clock(&text).filter(|_| text != shown).and_then(|s| retimed(times, start, s, departure, arrival_is_due)) {
                                    change = Some((stop.index, new, stop.times));
                                }
                            }
                        }
                    }
                    let (sign, hint) = if times.timed { ("×", "Zeit herausnehmen") } else { ("+", "Zeit eintragen") };
                    if ui.button(sign).on_hover_text(tr(hint)).clicked() {
                        change = Some((stop.index, StopTimes { timed: !times.timed, ..times }, stop.times));
                    }
                    ui.end_row();
                }
            });
        });
        if let Some((stop, new, original)) = change {
            st.ed.ws.pend.change(None, |m| {
                if new == original {
                    m.drop_stop(train, stop);
                } else {
                    m.push(TrainOp::Stop { consist: train, stop, times: new });
                    if let Some(c) = consists.iter().find(|c| c.index == train) {
                        m.expect.insert(train, signature(c));
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_times_become_offsets() {
        let old = StopTimes { due: 600, duration: 60, timed: true };
        let start = parse_clock("08:00").unwrap();
        assert_eq!(clock(start + 600), "08:10");
        assert_eq!(retimed(old, start, parse_clock("8:12").unwrap(), true, false), Some(StopTimes { due: 720, ..old }));
        assert_eq!(retimed(old, start, parse_clock("08:08").unwrap(), false, false), Some(StopTimes { duration: 120, ..old }));
        assert_eq!(retimed(old, start, parse_clock("08:11").unwrap(), false, false), None);
        assert_eq!(retimed(old, start, parse_clock("08:11").unwrap(), false, true), Some(StopTimes { due: 660, ..old }));
        // a train that stands at its first stop from the scenario's start on
        assert_eq!(retimed(old, start, start, false, false), Some(StopTimes { duration: 600, ..old }));
        // at or before the scenario's start there is no stored value for a departure
        assert_eq!(retimed(old, start, start, true, false), None);
        assert_eq!(retimed(old, start, parse_clock("07:59").unwrap(), true, false), None);
        assert_eq!(parse_clock("25:00"), None);
        assert_eq!(parse_clock("abc"), None);
    }

    #[test]
    fn times_over_midnight_and_over_a_day() {
        let base = parse_clock("23:30").unwrap();
        let old = StopTimes { due: 3649, duration: 60, timed: true };
        assert_eq!(clock(base + 3649), "00:30");
        assert_eq!(retimed(old, base, parse_clock("00:45").unwrap(), true, false), Some(StopTimes { due: 4500, ..old }));
        // a value beyond 24 hours stays on its day
        let long = StopTimes { due: 90_000, ..old };
        assert_eq!(retimed(long, base, base + 90_060, true, false), Some(StopTimes { due: 90_060, ..old }));
        // without an old time the next such time of day is meant
        let none = StopTimes { due: 0, ..old };
        assert_eq!(retimed(none, base, parse_clock("23:00").unwrap(), true, false), Some(StopTimes { due: 84_600, ..old }));
    }
}
