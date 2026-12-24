//! Make Dead vs. the result (files a/b.xml in $TS_TEST_DATA/dead; skipped if TS_TEST_DATA is unset or files are absent).
fn norm(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(" d:") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let attr_end = tail.find('"').and_then(|q| tail[q + 1..].find('"').map(|e| q + 1 + e + 1)).unwrap_or(tail.len());
        let name = &tail[..tail.find('=').unwrap_or(0)];
        if name == "d:alt_encoding" || name == "d:precision" { rest = &tail[attr_end..]; } else { out.push(' '); rest = tail; }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join("")
}
#[test]
fn make_dead_matches_the_reference() {
    let (Some(a), Some(b)) = (ts_core::testenv::data_text("dead/a.xml"), ts_core::testenv::data_text("dead/b.xml")) else { return };
    let out = ts_core::dead::make_dead_xml(&a).expect("name");
    assert_eq!(norm(&out), norm(&b));
}
