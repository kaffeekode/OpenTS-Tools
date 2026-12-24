use ts_core::routes::{read_display_names, RouteInfo};

const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<cRouteProperties>
	<DisplayName>
		<Localisation-cUserLocalisedString>
			<English d:type="cDeltaString">Nord Deutschland</English>
			<French d:type="cDeltaString"></French>
			<German d:type="cDeltaString">Norddeutschland Deluxe</German>
			<Key d:type="cDeltaString">19611a91-54bc-46b2-8550-e725e5171b7f</Key>
		</Localisation-cUserLocalisedString>
	</DisplayName>
	<BlueprintID><Provider>Kuju</Provider></BlueprintID>
</cRouteProperties>"#;

#[test]
fn reads_only_non_empty_localised_names() {
    let names = read_display_names(XML).unwrap();
    assert_eq!(names.get("German").map(String::as_str), Some("Norddeutschland Deluxe"));
    assert_eq!(names.get("English").map(String::as_str), Some("Nord Deutschland"));
    assert!(!names.contains_key("French"), "empty entries are skipped");
    assert!(!names.contains_key("Key"));
}

#[test]
fn display_name_falls_back_to_english_then_folder() {
    let names = read_display_names(XML).unwrap();
    let route = RouteInfo {
        folder: "abc".into(),
        route_file: "x".into(),
        names,
    };
    assert_eq!(route.display_name("German"), "Norddeutschland Deluxe");
    assert_eq!(route.display_name("Polish"), "Nord Deutschland");

    let bare = RouteInfo {
        folder: "abc".into(),
        route_file: "x".into(),
        names: Default::default(),
    };
    assert_eq!(bare.display_name("German"), "abc");
}

#[test]
fn keeps_entities_in_names() {
    let xml = r#"<r><DisplayName><Localisation-cUserLocalisedString>
<English d:type="cDeltaString">&apos;t Hart van Nederland V2.0</English>
<German d:type="cDeltaString">Berlin &amp; Umland &lt;neu&gt;</German>
<French d:type="cDeltaString"></French>
</Localisation-cUserLocalisedString></DisplayName></r>"#;
    let names = ts_core::routes::read_display_names(xml).unwrap();
    assert_eq!(names["English"], "'t Hart van Nederland V2.0");
    assert_eq!(names["German"], "Berlin & Umland <neu>");
    assert!(!names.contains_key("French"));
}

/// Opt-in (TS_RAILWORKS): routes whose `RouteProperties.xml` is only packed in an `.ap` must be listed too.
#[test]
fn packed_routes_are_listed() {
    let Some(rw) = ts_core::testenv::railworks() else { return };
    let routes = ts_core::list_routes(&rw);
    let dirs = std::fs::read_dir(rw.join("Content").join("Routes")).map(|d| d.flatten().filter(|e| e.path().is_dir()).count()).unwrap_or(0);
    let packed = routes.iter().filter(|r| !r.route_file.is_file()).count();
    eprintln!("{} of {} route folders listed, {} of them packed", routes.len(), dirs, packed);
    // Folders without any RouteProperties.xml (scenario-only or leftover DLC folders) are not routes and stay unlisted.
    assert!(routes.len() <= dirs);
    let has_main_ap = std::fs::read_dir(rw.join("Content").join("Routes")).map(|d| d.flatten().any(|e| e.path().join("MainContent.ap").is_file())).unwrap_or(false);
    assert!(!has_main_ap || packed > 0, "packed routes were not found");
    for r in &routes {
        assert!(ts_core::routes::read_route_xml(&r.route_file).is_ok(), "{}", r.folder);
    }
}
