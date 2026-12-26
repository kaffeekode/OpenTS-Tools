//! The times of a scenario that count from its start (`DueTime`, `EarliestDepartureTime`, `TimingTestTime`) when train
//! starts or the scenario start change. The tests that write need `serz64.exe` (`TS_RAILWORKS`) and only write below the
//! temp folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ts_core::scenario_marks::{apply_scenario_xml_with, save_marks_in, Refusal, SaveInput, ScenarioMarks, TrainOp};
use ts_core::scenario_props::{edit_trains_in, transfer_consist_in, Trains};
use ts_core::scenario_stops::StopTimes;
use ts_core::scenario_time::{shift_scenario_time_in, timetable_values, ShiftOptions, TimeRefusal};

const S: f32 = 28800.0; // 08:00

fn enc(v: f64) -> String {
    v.to_le_bytes().iter().map(|b| format!("{b:02X}")).collect()
}

fn float(tag: &str, v: f64) -> String {
    format!("<{tag} d:type=\"sFloat32\" d:alt_encoding=\"{}\" d:precision=\"string\">{v}</{tag}>", enc(v))
}

/// A train with one engine; its destination has `times` = due, earliest departure, timing test.
fn train(n: u32, player: u8, start: u32, times: [u32; 3]) -> String {
    let t = format!(
        "<cDriverInstructionTarget d:id=\"{n}3\"><DisplayName d:type=\"cDeltaString\">End</DisplayName><Timetabled d:type=\"bool\">1</Timetabled><Duration d:type=\"sUInt32\">30</Duration>{}{}{}</cDriverInstructionTarget>",
        float("DueTime", times[0] as f64),
        float("EarliestDepartureTime", times[1] as f64),
        float("TimingTestTime", times[2] as f64)
    );
    format!(
        "<cConsist d:id=\"{n}0\"><RailVehicles><cOwnedEntity d:id=\"{n}1\"><cEngine d:id=\"{n}4\"><UniqueNumber d:type=\"cDeltaString\">{n}00</UniqueNumber></cEngine><BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">P</Provider><Product d:type=\"cDeltaString\">Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">e.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID></cOwnedEntity></RailVehicles><Driver><cDriver d:id=\"{n}2\"><FinalDestination>{t}</FinalDestination><ServiceName><Localisation-cUserLocalisedString><German d:type=\"cDeltaString\">T{n}</German></Localisation-cUserLocalisedString></ServiceName><PlayerDriver d:type=\"bool\">{player}</PlayerDriver>{}<StartSpeed d:type=\"sFloat32\">0</StartSpeed></cDriver></Driver></cConsist>",
        float("StartTime", start as f64)
    )
}

fn doc(trains: &[String]) -> String {
    let records: String = trains.iter().map(|t| format!("<Record>{t}</Record>")).collect();
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cRecordSet xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\" d:id=\"1\">{records}</cRecordSet>")
}

/// Player, computer train with all three times, computer train without any.
fn scenario() -> String {
    doc(&[train(1, 1, 28800, [1800, 0, 1700]), train(2, 0, 30000, [3600, 3600, 1300]), train(3, 0, 31000, [0, 0, 0])])
}

const BASE: [[f32; 3]; 3] = [[1800.0, 0.0, 1700.0], [3600.0, 3600.0, 1300.0], [0.0, 0.0, 0.0]];

/// The three values per train in the order due, earliest departure, timing test.
fn values(xml: &str) -> Vec<Vec<f32>> {
    timetable_values(xml)
}

/// The values of the file with `ai` added to the non-zero ones of the second train and `player` to the first.
fn moved(player: f32, ai: f32) -> Vec<Vec<f32>> {
    BASE.iter().zip([player, ai, ai]).map(|(t, d)| t.iter().map(|&v| if v == 0.0 { 0.0 } else { v + d }).collect()).collect()
}

fn marks(f: impl FnOnce(&mut ScenarioMarks)) -> ScenarioMarks {
    let mut m = ScenarioMarks::default();
    f(&mut m);
    m
}

fn apply(x: &str, m: &ScenarioMarks, start: Option<f32>) -> Result<String, Refusal> {
    apply_scenario_xml_with(x, m, &[], &[], &[], start)
}

fn shift(secs: i64) -> TrainOp {
    TrainOp::Shift { secs, with_start: false, card: false }
}

#[test]
fn a_new_scenario_start_keeps_the_clock_times_of_computer_trains() {
    let x = scenario();
    let got = apply(&x, &marks(|m| m.props.start = Some(S + 600.0)), Some(S)).unwrap();
    assert_eq!(values(&got), moved(0.0, -600.0));
    assert!(got.contains(&format!("alt_encoding=\"{}\" d:precision=\"string\">3000</DueTime>", enc(3000.0))));
    assert_eq!(got.matches("</StartTime>").count(), 3);
    assert_eq!(values(&apply(&x, &marks(|m| m.props.start = Some(S - 600.0)), Some(S)).unwrap()), moved(0.0, 600.0));
    // the same value marked again changes nothing
    assert_eq!(apply(&x, &marks(|m| m.props.start = Some(S)), Some(S)).unwrap(), x);
}

#[test]
fn trains_moved_along_keep_their_offsets() {
    let x = scenario();
    let m = marks(|m| {
        m.props.start = Some(S + 600.0);
        m.set_card_shift(600);
    });
    let got = apply(&x, &m, Some(S)).unwrap();
    assert_eq!(values(&got), moved(0.0, 0.0));
    assert!(got.contains(">30600</StartTime>"));
}

#[test]
fn moved_trains_take_their_times_with_them() {
    let x = scenario();
    // all trains: the player's stored start means nothing
    assert_eq!(values(&apply(&x, &marks(|m| m.push(shift(120))), Some(S)).unwrap()), moved(0.0, 120.0));
    // one train, alone and together with a new scenario start
    let one = TrainOp::StartTime { consist: 2, secs: 30300 };
    assert_eq!(values(&apply(&x, &marks(|m| m.push(one.clone())), Some(S)).unwrap()), moved(0.0, 300.0));
    let m = marks(|m| {
        m.push(one.clone());
        m.props.start = Some(S + 100.0);
    });
    assert_eq!(values(&apply(&x, &m, Some(S)).unwrap()), moved(0.0, 200.0));
    // only the player's start: nothing moves
    let m = marks(|m| m.push(TrainOp::StartTime { consist: 1, secs: 40000 }));
    assert_eq!(values(&apply(&x, &m, Some(S)).unwrap()), moved(0.0, 0.0));
    // the minutes of "start time and speed"
    let m = marks(|m| m.push(TrainOp::EditTrains { player_only: false, secs: Some(60.0), speed: None }));
    assert_eq!(values(&apply(&x, &m, Some(S)).unwrap()), moved(0.0, 60.0));
}

#[test]
fn a_train_that_was_or_becomes_the_players_keeps_its_values() {
    let x = scenario();
    let m = marks(|m| {
        m.push(TrainOp::Player { consist: 2 });
        m.props.start = Some(S + 600.0);
    });
    let got = apply(&x, &m, Some(S)).unwrap();
    assert_eq!(values(&got), moved(0.0, 0.0));
}

#[test]
fn a_time_at_or_before_the_start_refuses_everything() {
    let x = scenario();
    let before = Err(Refusal::Time(TimeRefusal::BeforeStart { consist: 2 }));
    for secs in [1300.0, 5000.0] {
        assert_eq!(apply(&x, &marks(|m| m.props.start = Some(S + secs)), Some(S)), before);
    }
    assert!(apply(&x, &marks(|m| m.props.start = Some(S + 1299.0)), Some(S)).is_ok());
    assert_eq!(apply(&x, &marks(|m| m.push(shift(-1300))), Some(S)), before);
}

#[test]
fn past_midnight_and_a_missing_start() {
    let x = doc(&[train(1, 1, 85000, [600, 0, 0]), train(2, 0, 86000, [1200, 0, 0])]);
    // no wrapping: the train stays after midnight and its times move by the same step
    let m = marks(|m| m.push(TrainOp::EditTrains { player_only: false, secs: Some(1200.0), speed: None }));
    let got = apply(&x, &m, Some(84000.0)).unwrap();
    assert!(got.contains(">87200</StartTime>"));
    assert_eq!(values(&got)[1][0], 2400.0);
    let m = marks(|m| m.push(TrainOp::EditTrains { player_only: false, secs: Some(-86100.0), speed: None }));
    assert_eq!(apply(&x, &m, Some(84000.0)), Err(Refusal::Time(TimeRefusal::NegativeStart { consist: 1 })));
    // moving trains needs no scenario start, changing it does
    let y = scenario();
    assert_eq!(values(&apply(&y, &marks(|m| m.push(shift(60))), None).unwrap()), moved(0.0, 60.0));
    assert_eq!(apply(&y, &marks(|m| m.props.start = Some(S)), None), Err(Refusal::Time(TimeRefusal::NoStart { consist: 2 })));
}

#[test]
fn a_taken_over_train_keeps_the_clock_times_of_its_source() {
    let x = scenario();
    let fragment: Arc<str> = train(9, 0, 33000, [3000, 0, 2000]).into();
    let take = |start| TrainOp::Replace { consist: 2, from: "S".into(), fragment: fragment.clone(), start };
    let second = |m: ScenarioMarks| apply(&x, &m, Some(S)).map(|got| values(&got)[1].clone());
    // the source starts 500 s later than this scenario
    assert_eq!(second(marks(|m| m.push(take(Some(S + 500.0))))), Ok(vec![3500.0, 0.0, 2500.0]));
    let m = marks(|m| {
        m.push(take(Some(S + 500.0)));
        m.push(shift(100));
        m.props.start = Some(S + 600.0);
    });
    assert_eq!(second(m), Ok(vec![3000.0, 0.0, 2000.0]));
    assert_eq!(second(marks(|m| m.push(take(None)))), Err(Refusal::Time(TimeRefusal::NoStart { consist: 2 })));
    assert_eq!(second(marks(|m| m.push(take(Some(S - 2500.0))))), Err(Refusal::Time(TimeRefusal::BeforeStart { consist: 2 })));
}

#[test]
fn typed_stop_times_are_not_moved_again() {
    let x = scenario().replace("<FinalDestination><cDriverInstructionTarget d:id=\"23\">", "<cStopAtDestinations><cDriverInstructionTarget d:id=\"23\">").replacen("</cDriverInstructionTarget></FinalDestination><ServiceName><Localisation-cUserLocalisedString><German d:type=\"cDeltaString\">T2", "</cDriverInstructionTarget></cStopAtDestinations><ServiceName><Localisation-cUserLocalisedString><German d:type=\"cDeltaString\">T2", 1);
    let m = marks(|m| {
        m.push(TrainOp::Stop { consist: 2, stop: 0, times: StopTimes { due: 2500, duration: 30, timed: true } });
        m.props.start = Some(S + 600.0);
    });
    let got = apply(&x, &m, Some(S)).unwrap();
    assert_eq!(values(&got)[1], vec![2500.0, 2500.0, 700.0]);
}

fn serz() -> Option<PathBuf> {
    let p = ts_core::testenv::railworks()?.join("serz64.exe");
    p.is_file().then_some(p)
}

fn props(start: f32) -> String {
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<cScenarioProperties>\n\t<StartTime d:type=\"sFloat32\" d:alt_encoding=\"{}\" d:precision=\"string\">{start}</StartTime>\n</cScenarioProperties>", enc(start as f64))
}

/// A temp route with scenario `a` (starting 08:00) and `b` (starting 08:10).
fn route(name: &str, serz: &Path) -> PathBuf {
    let base = std::env::temp_dir().join(format!("ts-retime-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for (folder, start, xml) in [("a", S, scenario()), ("b", S + 600.0, doc(&[train(1, 1, 28800, [60, 0, 0]), train(7, 0, 33000, [3000, 0, 2000])]))] {
        let dir = base.join("Scenarios").join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ScenarioProperties.xml"), props(start)).unwrap();
        let bytes = ts_core::editor::compile_checked(&xml, serz, &base.join("make")).unwrap().0;
        fs::write(dir.join("Scenario.bin"), bytes).unwrap();
    }
    base
}

fn read(base: &Path, serz: &Path) -> Vec<Vec<f32>> {
    values(&ts_core::editor::open_document(&base.join("Scenarios/a/Scenario.bin"), serz, &base.join("read")).unwrap())
}

fn save(base: &Path, serz: &Path, m: &ScenarioMarks) -> Result<(), ts_core::scenario_marks::SaveError> {
    let input = SaveInput { jobs: &[], renew_numbers: false, edits: &[], deletes: &[], marks: m, added: &[] };
    save_marks_in(base, "a", &input, serz, &base.join("save")).map(drop)
}

#[test]
fn saving_only_a_new_start_writes_both_files() {
    let Some(serz) = serz() else { return };
    let base = route("save", &serz);
    let files = || (fs::read(base.join("Scenarios/a/Scenario.bin")).unwrap(), fs::read(base.join("Scenarios/a/ScenarioProperties.xml")).unwrap());
    let old = files();
    // refused: nothing is written
    assert!(save(&base, &serz, &marks(|m| m.props.start = Some(S + 2000.0))).is_err());
    assert_eq!(files(), old);
    save(&base, &serz, &marks(|m| m.props.start = Some(S + 600.0))).unwrap();
    assert_eq!(read(&base, &serz), moved(0.0, -600.0));
    assert!(String::from_utf8(files().1).unwrap().contains(">29400</StartTime>"));
    // a file without a start time: nothing is written
    let path = base.join("Scenarios/a/ScenarioProperties.xml");
    fs::write(&path, "<cScenarioProperties>\n</cScenarioProperties>").unwrap();
    let old = files();
    assert!(save(&base, &serz, &marks(|m| m.props.start = Some(S))).is_err());
    assert_eq!(files(), old);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn the_direct_writers_follow_the_same_rule() {
    let Some(serz) = serz() else { return };
    let base = route("direct", &serz);
    let work = base.join("work");
    let only_start = ShiftOptions { train_starts: false, scenario_start: true };
    shift_scenario_time_in(&base, "a", 600, only_start, &serz, &work).unwrap();
    assert_eq!(read(&base, &serz), moved(0.0, -600.0));
    shift_scenario_time_in(&base, "a", -600, only_start, &serz, &work).unwrap();
    shift_scenario_time_in(&base, "a", 600, ShiftOptions::default(), &serz, &work).unwrap();
    assert_eq!(read(&base, &serz), moved(0.0, 0.0));
    edit_trains_in(&base, "a", Trains::All, Some(60.0), None, &serz, &work).unwrap();
    assert_eq!(read(&base, &serz), moved(0.0, 60.0));
    assert!(edit_trains_in(&base, "a", Trains::All, Some(-2000.0), None, &serz, &work).is_err());
    // a starts 08:10 now, as b does: the taken train keeps its values
    assert!(transfer_consist_in(&base, "a", 2, "b", 2, &serz, &work).unwrap());
    assert_eq!(read(&base, &serz)[1], vec![3000.0, 0.0, 2000.0]);
    let _ = fs::remove_dir_all(&base);
}
