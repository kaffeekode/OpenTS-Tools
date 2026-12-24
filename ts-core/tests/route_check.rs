use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use ts_core::{check_route, AssetIndex};

/// Fresh scratch folder under the system temp dir, unique per test name.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ts-core-test-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().write_all(bytes).unwrap();
}

fn blueprint(provider: &str, product: &str, id: &str) -> String {
    format!(
        "<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>\
         <Provider>{provider}</Provider><Product>{product}</Product>\
         </iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>{id}</BlueprintID>\
         </iBlueprintLibrary-cAbsoluteBlueprintID>"
    )
}

fn route_xml() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><cRouteProperties>{}{}{}{}</cRouteProperties>",
        blueprint("Other", "Pack", "Weather\\Clear.xml"),
        blueprint("RSC", "Demo", "TimeOfDay\\Autumn.xml"),
        blueprint("Foo", "Bar", "NotThere.xml"),
        // An unused slot (empty BlueprintID) is not a reference.
        blueprint("", "", ""),
    )
}

#[test]
fn finds_loose_and_archived_assets_and_flags_missing() {
    let root = scratch("loose-and-zip");
    let assets = root.join("Assets");

    // Compiled form of Weather\Clear.xml lives in another pack (loose file).
    write(&assets.join("Other").join("Pack").join("Weather").join("Clear.bin"), b"x");
    // Autumn.xml exists inside an .ap archive in the route's own Provider/Product folder.
    {
        let ap_path = assets.join("RSC").join("Demo").join("Pack.ap");
        fs::create_dir_all(ap_path.parent().unwrap()).unwrap();
        let file = File::create(&ap_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("TimeOfDay/Autumn.bin", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"y").unwrap();
        zip.finish().unwrap();
    }

    let route_dir = root.join("Content").join("Routes").join("demo");
    write(&route_dir.join("RouteProperties.xml"), route_xml().as_bytes());

    let index = AssetIndex::scan(&assets).unwrap();
    assert_eq!(index.archive_count(), 1);

    let report = check_route(&route_dir.join("RouteProperties.xml"), &index).unwrap();
    assert_eq!(report.references.len(), 3, "refs: {:?}", report.references);
    assert_eq!(report.missing, vec!["Foo\\Bar\\NotThere.xml".to_string()]);
}
