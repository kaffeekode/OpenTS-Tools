//! Various edits vs. the results (files in $TS_TEST_DATA/v2; each test skips if its files are absent).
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
fn rd(n: &str) -> Option<String> { ts_core::testenv::data_text(&format!("v2/{n}")) }
fn cmp(name: &str, out: &str, after: &str) {
    let (a, b) = (norm(out), norm(after));
    if a == b { println!("{name}: MATCH"); return; }
    let i = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let s = |t: &str| t[i.saturating_sub(80)..(i + 160).min(t.len())].to_string();
    println!("{name}: DIFF at {i} len {} vs {}\n rust: {}\n orig: {}", a.len(), b.len(), s(&a), s(&b));
    panic!("{name} differs");
}
#[test]
fn clone_raw() {
    let (Some(b), Some(a)) = (rd("clone_orig_raw.xml"), rd("clone_new_raw.xml")) else { return };
    cmp("clone", &ts_core::clone::clone_rolling_stock_xml(&b, "DTS_NL\\RailVehicles\\Vollert KR50EX", "DTS_NL\\RailVehicles\\KR50EXC", "KR50EXC").unwrap(), &a);
}
