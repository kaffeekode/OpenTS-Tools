//! The stops of a train's work order with their times, read from and written into a converted `Scenario.bin`.
//!
//! A stop is a `cDriverInstructionTarget` of a `cPickUpPassengers` or `cStopAtDestinations` instruction. Times are
//! seconds after the start of the scenario (also for a train that appears later): `DueTime` is the departure (at the last stop: the arrival), the
//! arrival is not stored and follows from `Duration`. `Timetabled` says whether the stop has a time at all.

use crate::scenario_consists::{consist_span, element, encode_alt};

/// The editable values of a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopTimes {
    /// Seconds after the start of the scenario.
    pub due: u32,
    /// Seconds the train stands there.
    pub duration: u32,
    pub timed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    /// Position among all targets of the consist, the key for [`set_stop`].
    pub index: usize,
    pub name: String,
    /// A passenger stop (with arrival and departure); otherwise "stop at".
    pub passengers: bool,
    pub times: StopTimes,
}

const INSTRUCTIONS: [(&str, bool); 2] = [("cPickUpPassengers", true), ("cStopAtDestinations", false)];
const TARGET: &str = "cDriverInstructionTarget";

/// Byte ranges (in `block`) of the targets of all stop instructions, in document order.
fn targets(block: &str) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::new();
    for (tag, passengers) in INSTRUCTIONS {
        let mut at = 0;
        while let Some((body, next)) = element(block, tag, at) {
            at = next;
            let base = body.as_ptr() as usize - block.as_ptr() as usize;
            let mut inner = 0;
            while let Some((target, end)) = element(body, TARGET, inner) {
                inner = end;
                let start = base + (target.as_ptr() as usize - body.as_ptr() as usize);
                out.push((start, start + target.len(), passengers));
            }
        }
    }
    out.sort_unstable();
    out
}

fn text<'a>(body: &'a str, tag: &str) -> Option<&'a str> {
    element(body, tag, 0).map(|x| x.0.trim())
}

fn seconds(body: &str, tag: &str) -> u32 {
    text(body, tag).and_then(|t| t.parse::<f64>().ok()).map_or(0, |v| v.max(0.0).round() as u32)
}

/// The visible stops of consist `consist` (1-based); waypoints and hidden targets are left out.
pub fn stops(xml: &str, consist: usize) -> Vec<Stop> {
    let Some((a, b)) = consist_span(xml, consist) else { return Vec::new() };
    let block = &xml[a..b];
    targets(block)
        .into_iter()
        .enumerate()
        .filter_map(|(index, (from, to, passengers))| {
            let body = &block[from..to];
            if text(body, "Waypoint") == Some("1") || text(body, "Hidden") == Some("1") {
                return None;
            }
            let name = text(body, "DisplayName").unwrap_or_default().replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            let times = StopTimes { due: seconds(body, "DueTime"), duration: seconds(body, "Duration"), timed: text(body, "Timetabled") == Some("1") };
            Some(Stop { index, name, passengers, times })
        })
        .collect()
}

/// Replaces the text of the first `<tag …>` in `body`; a float also gets its `alt_encoding` renewed.
fn put(body: &str, tag: &str, value: u32, float: bool) -> Option<String> {
    let open = body.find(&format!("<{tag} "))?;
    let gt = open + body[open..].find('>')? + 1;
    let close = gt + body[gt..].find('<')?;
    let head = if float { encode_alt(&body[open..gt], value as f32) } else { body[open..gt].to_string() };
    Some(format!("{}{head}{value}{}", &body[..open], &body[close..]))
}

/// Writes `new` into stop `index` of consist `consist`; only values that differ are touched.
pub fn set_stop(xml: &str, consist: usize, index: usize, new: StopTimes) -> Option<String> {
    let (a, b) = consist_span(xml, consist)?;
    let (from, to, _) = *targets(&xml[a..b]).get(index)?;
    let (from, to) = (a + from, a + to);
    let mut body = xml[from..to].to_string();
    if seconds(&body, "DueTime") != new.due {
        let earliest = seconds(&body, "EarliestDepartureTime") > 0;
        body = put(&body, "DueTime", new.due, true)?;
        if earliest {
            body = put(&body, "EarliestDepartureTime", new.due, true)?;
        }
    }
    if seconds(&body, "Duration") != new.duration {
        body = put(&body, "Duration", new.duration, false)?;
        body = put(&body, "DurationSet", 1, false)?;
    }
    if (text(&body, "Timetabled") == Some("1")) != new.timed {
        body = put(&body, "Timetabled", u32::from(new.timed), false)?;
    }
    Some(format!("{}{body}{}", &xml[..from], &xml[to..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, due: u32, waypoint: u8) -> String {
        format!(
            "<cDriverInstructionTarget d:id=\"1\"><DisplayName d:type=\"cDeltaString\">{name}</DisplayName><Timetabled d:type=\"bool\">1</Timetabled>\
             <Duration d:type=\"sUInt32\">30</Duration><EarliestDepartureTime d:type=\"sFloat32\" d:alt_encoding=\"0\">{due}</EarliestDepartureTime>\
             <DurationSet d:type=\"bool\">0</DurationSet><Waypoint d:type=\"bool\">{waypoint}</Waypoint><Hidden d:type=\"bool\">0</Hidden>\
             <DueTime d:type=\"sFloat32\" d:alt_encoding=\"0\">{due}</DueTime></cDriverInstructionTarget>"
        )
    }

    #[test]
    fn stops_are_read_and_one_is_changed() {
        let xml = format!(
            "<cConsist d:id=\"1\"><cStopAtDestinations d:id=\"2\">{}</cStopAtDestinations><cPickUpPassengers d:id=\"3\">{}</cPickUpPassengers>\
             <cStopAtDestinations d:id=\"4\">{}</cStopAtDestinations></cConsist>",
            target("way", 0, 1),
            target("A &amp; B", 600, 0),
            target("End", 900, 0)
        );
        let list = stops(&xml, 1);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].index, list[0].name.as_str(), list[0].passengers), (1, "A & B", true));
        assert_eq!(list[0].times, StopTimes { due: 600, duration: 30, timed: true });
        assert_eq!(set_stop(&xml, 1, 1, list[0].times).as_deref(), Some(xml.as_str()), "same values change nothing");
        let new = StopTimes { due: 660, duration: 45, timed: false };
        let out = set_stop(&xml, 1, 1, new).unwrap();
        assert_eq!(stops(&out, 1)[0].times, new);
        assert_eq!(stops(&out, 1)[1], list[1]);
        assert!(out.contains(">660</EarliestDepartureTime>") && !out.contains("alt_encoding=\"0\">660<"));
        assert_eq!(set_stop(&xml, 1, 9, new), None);
    }
}
