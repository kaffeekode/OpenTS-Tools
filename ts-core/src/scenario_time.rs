//! Shifting the time of ONE scenario: the start times of its trains in `Scenario.bin` and/or the scenario start
//! time in `ScenarioProperties.xml`, consistently and in one operation.
//!
//! Which values are points in time (checked on several hundred installed scenarios, Standard, Career and Timetable
//! class; converted XML):
//!
//! * `<StartTime>` of each `cDriver`: seconds after midnight, the one directly followed by `<StartSpeed>`. There is
//!   exactly one per `cDriver` in every file looked at. **Shifted.**
//! * `<StartTime>` of `ScenarioProperties.xml`: seconds after midnight. **Shifted** (separate file).
//!
//! Timetable values inside the driver instructions are stored RELATIVE to the start of their train, so they move with
//! it and are deliberately **not** rewritten (rewriting them would shift them twice):
//!
//! * `DueTime`, `TimingTestTime`, `EarliestDepartureTime` (float seconds): a service arrives at
//!   `start + DueTime` (e.g. 07:00 + 1653.87 s = 07:28); negative values occur; `EarliestDepartureTime`
//!   equals `DueTime` where set.
//! * `ArriveTime`, `DepartTime`, `Deadline` (`sTimeOfDay` hour/minute/second triples): almost always 0:00:00, otherwise
//!   small offsets where `DepartTime - ArriveTime` is exactly `Duration` minutes (0:10:00, 6:00:00, 9:00:00 …); never a
//!   clock time near the scenario start.
//!
//! Also not touched: durations (`Duration`, `DurationSecs`, `SecondsDelay`, `WheelSlipDuration`, `PlatformTimeRemaining`),
//! run-time state that is 0 in scenario files (`ArrivalTime`, `DepartureTime`, `TickedTime`, `AWSTimer`, `Time`,
//! `FrameTime`, the `StartTime` of a `cTriggerInstruction`) and the "not set" marker `TargetCompletedTime` (3.4e38).
//!
//! Range rules: train start times are not wrapped, they may exceed 24 h (a train after midnight stays after the
//! scenario start; the report counts them). A negative result is refused with an error and nothing is written.
//! The scenario start must stay within 00:00:00 ..< 24:00:00 (a crossing would need a different date); otherwise the
//! shift is refused as well. Every function works on exactly one scenario folder and writes only its own files.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// What to shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShiftOptions {
    /// `<StartTime>` of every train (`cDriver`) in `Scenario.bin`; their timetables follow automatically.
    pub train_starts: bool,
    /// `<StartTime>` in `ScenarioProperties.xml`.
    pub scenario_start: bool,
}

impl Default for ShiftOptions {
    fn default() -> Self {
        Self { train_starts: true, scenario_start: true }
    }
}

/// What a shift changes (or would change, for a preview).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShiftReport {
    /// Train start times rewritten.
    pub train_starts: usize,
    /// Timetable entries (`DueTime` of the instruction targets) of those trains. They are relative to the train start
    /// and move with it; they are counted, not rewritten.
    pub timetable_entries: usize,
    /// Train start times at or after 24:00:00 after the shift.
    pub past_midnight: usize,
    /// Scenario start time (old, new) in seconds after midnight, if it was shifted.
    pub scenario_start: Option<(f32, f32)>,
}

fn err(m: impl Into<String>) -> Error {
    Error::Io(std::io::Error::other(m.into()))
}

fn number_text(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Positions of the driver start times: (start of `<StartTime`, end of the opening tag, start of `</StartTime>`).
fn driver_start_times(xml: &str) -> Vec<(usize, usize, usize)> {
    const CLOSE: &str = "</StartTime>";
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = xml[at..].find("<StartTime") {
        let open = at + i;
        at = open + 10;
        if !matches!(xml.as_bytes().get(open + 10), Some(b' ' | b'>')) {
            continue;
        }
        let Some(gt) = xml[open..].find('>').map(|g| open + g + 1) else { break };
        let Some(close) = xml[gt..].find(CLOSE).map(|c| gt + c) else { break };
        if xml[close + CLOSE.len()..].trim_start().starts_with("<StartSpeed") {
            out.push((open, gt, close));
        }
        at = close;
    }
    out
}

/// Shifts the train start times in the converted XML of a `Scenario.bin` by `delta_secs`, each value exactly once.
/// With `options.train_starts` off the text is returned unchanged (`options.scenario_start` concerns the other file,
/// see [`shift_properties_xml`]). Errors (nothing changed) when the file layout is not the known one or a start
/// time would become negative.
pub fn shift_scenario_xml(xml: &str, delta_secs: i64, options: ShiftOptions) -> Result<(String, ShiftReport)> {
    let mut report = ShiftReport::default();
    if !options.train_starts || delta_secs == 0 {
        return Ok((xml.to_string(), report));
    }
    let spots = driver_start_times(xml);
    let drivers = xml.matches("<cDriver ").count();
    if spots.len() != drivers {
        return Err(err(format!("unbekannter Aufbau: {drivers} Züge, aber {} Startzeiten gefunden; nichts geändert", spots.len())));
    }
    let mut out = String::with_capacity(xml.len() + 64);
    let mut pos = 0;
    for &(open, gt, close) in &spots {
        let old: f64 = xml[gt..close].trim().parse().map_err(|_| err(format!("Startzeit «{}» ist keine Zahl", xml[gt..close].trim())))?;
        let new = old + delta_secs as f64;
        if new < 0.0 {
            return Err(err(format!("eine Zugstartzeit würde negativ ({}); nichts geändert", number_text(new as f32))));
        }
        let new = new as f32;
        if new >= 86400.0 {
            report.past_midnight += 1;
        }
        out.push_str(&xml[pos..open]);
        // keep the attributes; only the alt_encoding follows the new value
        let tag = &xml[open..gt - 1];
        out.push_str(&crate::scenario_consists::encode_alt(tag, new));
        out.push('>');
        out.push_str(&number_text(new));
        pos = close;
        report.train_starts += 1;
    }
    out.push_str(&xml[pos..]);
    report.timetable_entries = count_timetable_entries(xml);
    Ok((out, report))
}

/// `DueTime` values inside the drivers (the timetable entries that move with the train starts).
fn count_timetable_entries(xml: &str) -> usize {
    let mut n = 0;
    let mut at = 0;
    while let Some(i) = xml[at..].find("<cDriver ") {
        let s = at + i;
        let Some(e) = xml[s..].find("</cDriver>").map(|e| s + e) else { break };
        n += xml[s..e].matches("<DueTime").count();
        at = e;
    }
    n
}

/// Shifts `<StartTime>` of a `ScenarioProperties.xml` by `delta_secs`. Returns the new text and (old, new).
/// Errors when the element is missing or the result leaves 00:00:00 ..< 24:00:00.
pub fn shift_properties_xml(xml: &str, delta_secs: i64) -> Result<(String, (f32, f32))> {
    let old = crate::scenario_props::start_time(xml).ok_or_else(|| err("StartTime fehlt in ScenarioProperties.xml"))?;
    let new = old as f64 + delta_secs as f64;
    if new < 0.0 {
        return Err(err("die Szenario-Startzeit würde vor 00:00 liegen; nichts geändert"));
    }
    if new >= 86400.0 {
        return Err(err("die Szenario-Startzeit würde nach 24:00 liegen (das Datum müsste sich ändern); nichts geändert"));
    }
    let new = new as f32;
    let text = crate::scenario_props::with_start_time(xml, new).ok_or_else(|| err("StartTime fehlt in ScenarioProperties.xml"))?;
    Ok((text, (old, new)))
}

/// The computed shift of one scenario: report and the new file contents (`None` = file not touched).
struct Plan {
    report: ShiftReport,
    bin: Option<(PathBuf, String)>,
    props: Option<(PathBuf, String)>,
}

fn plan(route_dir: &Path, folder: &str, delta_secs: i64, options: ShiftOptions, serz: &Path, work: &Path) -> Result<Plan> {
    if folder.is_empty() || folder.contains(['\\', '/', ':']) || folder == ".." {
        return Err(err("ungültiger Ordnername"));
    }
    if delta_secs == 0 {
        return Err(err("Verschiebung ist 0: nichts zu tun"));
    }
    if !options.train_starts && !options.scenario_start {
        return Err(err("nichts ausgewählt"));
    }
    let dir = route_dir.join("Scenarios").join(folder);
    let bin_path = dir.join("Scenario.bin");
    let props_path = dir.join("ScenarioProperties.xml");
    // both files are checked before anything is converted or written: no half shift
    if options.train_starts && !bin_path.is_file() {
        return Err(err("Scenario.bin liegt nicht lose im Szenario-Ordner (nur in einer .ap-Datei): nicht unterstützt, erst entpacken"));
    }
    if options.scenario_start && !props_path.is_file() {
        return Err(err("ScenarioProperties.xml liegt nicht lose im Szenario-Ordner (nur in einer .ap-Datei): nicht unterstützt, erst entpacken"));
    }
    let mut report = ShiftReport::default();
    let mut props = None;
    if options.scenario_start {
        let xml = String::from_utf8_lossy(&fs::read(&props_path)?).into_owned();
        let (text, old_new) = shift_properties_xml(&xml, delta_secs)?;
        report.scenario_start = Some(old_new);
        props = Some((props_path, text));
    }
    let mut bin = None;
    if options.train_starts {
        let xml = crate::editor::open_document(&bin_path, serz, work)?;
        let (text, r) = shift_scenario_xml(&xml, delta_secs, options)?;
        report = ShiftReport { scenario_start: report.scenario_start, ..r };
        if report.train_starts > 0 {
            bin = Some((bin_path, text));
        }
    }
    Ok(Plan { report, bin, props })
}

/// Dry run of [`shift_scenario_time_in`]: the same checks and counts, nothing is written.
pub fn preview_scenario_time_shift(route_dir: &Path, folder: &str, delta_secs: i64, options: ShiftOptions, serz: &Path, work: &Path) -> Result<ShiftReport> {
    plan(route_dir, folder, delta_secs, options, serz, work).map(|p| p.report)
}

/// One file write of a [`commit`]: the file, its current bytes (for the rollback) and the write itself.
struct Step<'a> {
    path: PathBuf,
    original: Vec<u8>,
    write: Box<dyn FnOnce() -> Result<()> + 'a>,
}

/// Runs the writes in order. When one fails, every file written before it (and the failing one) gets its original
/// bytes back, so the scenario never ends up half shifted. `.MD5` files are deleted only after all writes succeeded.
fn commit(steps: Vec<Step<'_>>) -> Result<()> {
    let mut done: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for s in steps {
        let (path, original) = (s.path.clone(), s.original.clone());
        if let Err(e) = (s.write)() {
            done.push((path, original));
            let mut failed = Vec::new();
            for (p, bytes) in done.iter().rev() {
                if crate::editor::write_atomic(p, bytes).is_err() {
                    failed.push(p.display().to_string());
                }
            }
            return Err(if failed.is_empty() {
                err(format!("Schreiben fehlgeschlagen, alles zurückgesetzt: {e}"))
            } else {
                err(format!("Schreiben fehlgeschlagen ({e}); Zurücksetzen fehlgeschlagen für {} (aus .bak wiederherstellen)", failed.join(", ")))
            });
        }
        done.push((path, original));
    }
    for (p, _) in &done {
        let mut md5 = p.as_os_str().to_owned();
        md5.push(".MD5");
        let _ = fs::remove_file(PathBuf::from(md5));
    }
    Ok(())
}

fn backup_once(path: &Path) -> Result<()> {
    let mut bak = path.as_os_str().to_owned();
    bak.push(".bak");
    let bak = PathBuf::from(bak);
    if !bak.exists() {
        fs::copy(path, bak)?;
    }
    Ok(())
}

/// Shifts the time of scenario `folder` (only this folder of `route_dir`) by `delta_secs`: the train start times in
/// `Scenario.bin` and/or the start time in `ScenarioProperties.xml`, as selected. Both files must be loose files;
/// each written file gets a one-time `.bak` (`Scenario.bin.bak`, `ScenarioProperties.xml.bak`) and its `.MD5` is
/// deleted. All checks run before the first write; if the second write fails the first file is restored.
pub fn shift_scenario_time_in(route_dir: &Path, folder: &str, delta_secs: i64, options: ShiftOptions, serz: &Path, work: &Path) -> Result<ShiftReport> {
    let p = plan(route_dir, folder, delta_secs, options, serz, work)?;
    let mut steps = Vec::new();
    // Scenario.bin first: its conversion back is the step most likely to fail
    if let Some((path, text)) = &p.bin {
        let original = fs::read(path)?;
        steps.push(Step { path: path.clone(), original, write: Box::new(move || crate::editor::save_document(path, text, serz, work)) });
    }
    if let Some((path, text)) = &p.props {
        let original = fs::read(path)?;
        steps.push(Step {
            path: path.clone(),
            original,
            write: Box::new(move || {
                backup_once(path)?;
                crate::editor::write_atomic(path, text.as_bytes())
            }),
        });
    }
    commit(steps)?;
    Ok(p.report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(v: f64) -> String {
        v.to_le_bytes().iter().map(|b| format!("{b:02X}")).collect()
    }

    fn st(v: &str, a: f64) -> String {
        format!("<StartTime d:type=\"sFloat32\" d:alt_encoding=\"{}\" d:precision=\"string\">{v}</StartTime>", enc(a))
    }

    /// Two drivers with timetable values, a trigger instruction timer and sTimeOfDay offsets.
    fn scenario(t1: &str, t2: &str) -> String {
        let instr = format!(
            "<cTriggerInstruction d:id=\"5\"><ArriveTime><sTimeOfDay><_iHour d:type=\"sInt32\">0</_iHour><_iMinute d:type=\"sInt32\">10</_iMinute><_iSeconds d:type=\"sInt32\">0</_iSeconds></sTimeOfDay></ArriveTime>{}</cTriggerInstruction>",
            st("0", 0.0)
        );
        let target = "<cDriverInstructionTarget d:id=\"6\"><Deadline><sTimeOfDay><_iHour d:type=\"sInt32\">0</_iHour><_iMinute d:type=\"sInt32\">0</_iMinute><_iSeconds d:type=\"sInt32\">0</_iSeconds></sTimeOfDay></Deadline><Duration d:type=\"sUInt32\">35</Duration><EarliestDepartureTime d:type=\"sFloat32\">372</EarliestDepartureTime><ArrivalTime d:type=\"sFloat32\">0</ArrivalTime><TickedTime d:type=\"sFloat32\">0</TickedTime><DueTime d:type=\"sFloat32\">372</DueTime><TimingTestTime d:type=\"sFloat32\">31.9679</TimingTestTime></cDriverInstructionTarget>";
        let drv = |t: &str, a: f64| format!("<cConsist d:id=\"1\"><Driver><cDriver d:id=\"2\"><DriverInstructionContainer>{instr}{target}</DriverInstructionContainer><FinalDestination>{target}</FinalDestination><PlayerDriver d:type=\"bool\">0</PlayerDriver>\n{}\n<StartSpeed d:type=\"sFloat32\">0</StartSpeed></cDriver></Driver></cConsist>", st(t, a));
        format!("<cRecordSet><Record>{}{}</Record></cRecordSet>", drv(t1, t1.parse().unwrap()), drv(t2, t2.parse().unwrap()))
    }

    #[test]
    fn shifts_each_train_start_exactly_once_and_nothing_else() {
        let x = scenario("25200", "26400.5");
        let (y, r) = shift_scenario_xml(&x, 600, ShiftOptions::default()).unwrap();
        assert_eq!(r.train_starts, 2);
        assert_eq!(r.timetable_entries, 4);
        assert_eq!(r.past_midnight, 0);
        assert_eq!(y, scenario("25800", "27000.5"));
        // relative timetable values, offsets, durations and run-time values are byte-identical
        for keep in [">372</DueTime>", ">372</EarliestDepartureTime>", ">31.9679</TimingTestTime>", ">10</_iMinute>", ">35</Duration>", ">0</StartTime></cTriggerInstruction>"] {
            assert_eq!(x.matches(keep).count(), y.matches(keep).count(), "{keep}");
        }
        // back again gives the original text
        assert_eq!(shift_scenario_xml(&y, -600, ShiftOptions::default()).unwrap().0, x);
    }

    #[test]
    fn one_train_per_consist_count_does_not_depend_on_layout() {
        // a consist without a driver comes first; every StartTime is still shifted exactly once
        let x = format!("<r><cConsist d:id=\"9\"><Driver><d:nil/></Driver></cConsist>{}</r>", scenario("100", "200"));
        let (y, r) = shift_scenario_xml(&x, 5, ShiftOptions::default()).unwrap();
        assert_eq!(r.train_starts, 2);
        assert!(y.contains(">105</StartTime>") && y.contains(">205</StartTime>"));
    }

    #[test]
    fn negative_is_refused_and_past_midnight_is_kept() {
        let x = scenario("300", "86000");
        let e = shift_scenario_xml(&x, -301, ShiftOptions::default()).unwrap_err();
        assert!(e.to_string().contains("negativ"));
        let (y, r) = shift_scenario_xml(&x, 600, ShiftOptions::default()).unwrap();
        assert_eq!(r.past_midnight, 1);
        assert!(y.contains(&format!("alt_encoding=\"{}\" d:precision=\"string\">86600</StartTime>", enc(86600.0))));
        // trains off: unchanged
        assert_eq!(shift_scenario_xml(&x, 600, ShiftOptions { train_starts: false, scenario_start: true }).unwrap(), (x.clone(), ShiftReport::default()));
    }

    #[test]
    fn unknown_layout_is_refused() {
        let x = "<r><cDriver d:id=\"1\"><StartTime>5</StartTime><Other/></cDriver></r>";
        assert!(shift_scenario_xml(x, 60, ShiftOptions::default()).is_err());
    }

    const PROPS: &str = "<cScenarioProperties>\n\t<StartTime d:type=\"sFloat32\" d:alt_encoding=\"000000008048E940\" d:precision=\"string\">51780</StartTime>\n</cScenarioProperties>";

    #[test]
    fn properties_start_stays_within_the_day() {
        let (y, (o, n)) = shift_properties_xml(PROPS, 600).unwrap();
        assert_eq!((o, n), (51780.0, 52380.0));
        assert_eq!(crate::scenario_props::start_time(&y), Some(52380.0));
        assert!(y.contains(&enc(52380.0)));
        assert!(shift_properties_xml(PROPS, -51781).is_err());
        assert!(shift_properties_xml(PROPS, 86400 - 51780).is_err());
        assert!(shift_properties_xml(PROPS, 86399 - 51780).is_ok());
    }

    fn temp_route(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("ts-tools-scentime-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        base
    }

    #[test]
    fn writes_only_the_one_scenario_with_bak_and_md5_removed() {
        let base = temp_route("one");
        let (a, b) = (base.join("Scenarios").join("a"), base.join("Scenarios").join("b"));
        for d in [&a, &b] {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("ScenarioProperties.xml"), PROPS).unwrap();
            fs::write(d.join("ScenarioProperties.xml.MD5"), [7u8; 16]).unwrap();
            fs::write(d.join("Scenario.bin"), b"not converted in this test").unwrap();
        }
        let snapshot = |d: &Path| {
            let mut v: Vec<(String, Vec<u8>)> = fs::read_dir(d).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())).collect();
            v.sort();
            v
        };
        let sibling = snapshot(&b);
        let opts = ShiftOptions { train_starts: false, scenario_start: true };
        let none = Path::new("no-serz.exe");
        let r = preview_scenario_time_shift(&base, "a", -780, opts, none, &base.join("work")).unwrap();
        assert_eq!(r.scenario_start, Some((51780.0, 51000.0)));
        assert_eq!(fs::read_to_string(a.join("ScenarioProperties.xml")).unwrap(), PROPS, "preview writes nothing");
        let r2 = shift_scenario_time_in(&base, "a", -780, opts, none, &base.join("work")).unwrap();
        assert_eq!(r, r2);
        let now = fs::read_to_string(a.join("ScenarioProperties.xml")).unwrap();
        assert_eq!(crate::scenario_props::start_time(&now), Some(51000.0));
        assert_eq!(fs::read_to_string(a.join("ScenarioProperties.xml.bak")).unwrap(), PROPS);
        assert!(!a.join("ScenarioProperties.xml.MD5").exists());
        assert_eq!(snapshot(&b), sibling, "the sibling scenario stays byte-identical");
        // refusals write nothing
        assert!(shift_scenario_time_in(&base, "a", -60000, opts, none, &base.join("work")).is_err());
        assert!(shift_scenario_time_in(&base, "a", 0, opts, none, &base.join("work")).is_err());
        assert!(shift_scenario_time_in(&base, "..", 60, opts, none, &base.join("work")).is_err());
        assert_eq!(fs::read_to_string(a.join("ScenarioProperties.xml")).unwrap(), now);
        // a scenario only in an .ap (no loose files) is refused before anything happens
        fs::create_dir_all(base.join("Scenarios").join("c")).unwrap();
        let e = shift_scenario_time_in(&base, "c", 60, ShiftOptions::default(), none, &base.join("work")).unwrap_err();
        assert!(e.to_string().contains(".ap"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_failed_second_write_restores_the_first_file() {
        let base = temp_route("rollback");
        fs::create_dir_all(&base).unwrap();
        let (f1, f2) = (base.join("one.bin"), base.join("two.xml"));
        fs::write(&f1, b"old one").unwrap();
        fs::write(&f2, b"old two").unwrap();
        fs::write(base.join("one.bin.MD5"), b"m").unwrap();
        let steps = vec![
            Step { path: f1.clone(), original: fs::read(&f1).unwrap(), write: Box::new(|| Ok(fs::write(&f1, b"new one")?)) },
            Step { path: f2.clone(), original: fs::read(&f2).unwrap(), write: Box::new(|| Err(err("disk full"))) },
        ];
        let e = commit(steps).unwrap_err();
        assert!(e.to_string().contains("zurückgesetzt"));
        assert_eq!(fs::read(&f1).unwrap(), b"old one");
        assert_eq!(fs::read(&f2).unwrap(), b"old two");
        assert!(base.join("one.bin.MD5").exists(), "nothing written, so the .MD5 stays");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn real_sample_moves_train_starts_only() {
        // optional sample (TS_TEST_DATA/s6.xml): two services 0700 and 0720; due times count from the scenario start
        let Some(xml) = crate::testenv::data_text("s6.xml") else { return };
        let (y, r) = shift_scenario_xml(&xml, 3600, ShiftOptions::default()).unwrap();
        assert_eq!(r.train_starts, 2);
        let got: Vec<String> = crate::scenario_consists::parse_scenario_consists(&y)
            .iter()
            .filter_map(|c| c.service.as_ref())
            .map(|s| format!("{}-{}", crate::scenario_consists::hhmm(s.start_secs), crate::scenario_consists::hhmm(28800.0 + s.dest_due_secs)))
            .collect();
        assert_eq!(got, vec!["0800-0828", "0820-0828"]);
    }
}
