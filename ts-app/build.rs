//! The program version is the build date (`YYYY.MM.DD`), so nobody has to maintain version numbers.
//! A release build may override it with the environment variable `OPENTS_VERSION` (the release pipeline does, to
//! add a counter when there are several builds on one day).

fn main() {
    let version = std::env::var("OPENTS_VERSION").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(today);
    println!("cargo:rustc-env=OPENTS_VERSION={version}");
    println!("cargo:rerun-if-env-changed=OPENTS_VERSION");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "OpenTS-Tools")
            .set("FileDescription", "OpenTS-Tools")
            .set("LegalCopyright", "kaffeekode, AGPL-3.0-only")
            .set("FileVersion", &version)
            .set("ProductVersion", &version);
        res.compile().expect("Windows resources (icon, version information)");
    }
}

/// Today's date in UTC as `YYYY.MM.DD` (days since 1970-01-01 to a civil date).
fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}.{month:02}.{day:02}")
}
