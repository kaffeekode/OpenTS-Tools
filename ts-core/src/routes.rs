//! Fast route listing: folder name plus the localised display name from
//! `RouteProperties.xml`. Does not touch the asset index.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::Result;

/// Languages RailWorks stores display names for, in the order used as fallback.
pub const LANGUAGES: [&str; 8] = [
    "German", "English", "French", "Italian", "Spanish", "Dutch", "Polish", "Russian",
];

#[derive(Debug, Clone)]
pub struct RouteInfo {
    /// Folder name (the route's GUID-style id).
    pub folder: String,
    pub route_file: PathBuf,
    /// Display name per language, only non-empty entries.
    pub names: BTreeMap<String, String>,
}

impl RouteInfo {
    /// Name in `language`, falling back to English, then any name, then the folder id.
    pub fn display_name(&self, language: &str) -> &str {
        self.names
            .get(language)
            .or_else(|| self.names.get("English"))
            .or_else(|| self.names.values().next())
            .map(String::as_str)
            .unwrap_or(self.folder.as_str())
    }
}

/// Reads the `DisplayName` block of a route file.
pub fn read_display_names(xml: &str) -> Result<BTreeMap<String, String>> {
    let mut reader = Reader::from_str(xml);

    let mut names = BTreeMap::new();
    let mut in_display = false;
    let mut current: Option<&'static str> = None;
    // Text and entity references (`&apos;`, `&amp;` …) arrive as separate events, so collect them.
    let mut text = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let name = e.local_name();
                let name = name.as_ref();
                if name == "DisplayName" {
                    in_display = true;
                } else if in_display {
                    current = LANGUAGES.iter().copied().find(|l| *l == name);
                    text.clear();
                }
            }
            Event::Text(t) if current.is_some() => text.push_str(&t.into_inner()),
            Event::GeneralRef(r) if current.is_some() => {
                if let Some(s) = crate::route::resolve_ref(&r) {
                    text.push_str(&s);
                }
            }
            Event::End(e) => {
                if e.local_name().as_ref() == "DisplayName" {
                    break;
                }
                if let Some(lang) = current.take() {
                    let name = text.trim();
                    if !name.is_empty() {
                        names.insert(lang.to_string(), name.to_string());
                    }
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(names)
}

/// Reads `RouteProperties.xml`: the loose file if it exists, otherwise the entry of that name inside one of the
/// `.ap` archives next to it (packed routes such as the shipped ones keep it in `MainContent.ap`).
pub fn read_route_xml(route_file: &Path) -> std::io::Result<String> {
    if route_file.is_file() {
        return fs::read_to_string(route_file);
    }
    let not_found = || std::io::Error::new(std::io::ErrorKind::NotFound, "RouteProperties.xml not found (neither loose nor in an .ap)");
    let dir = route_file.parent().ok_or_else(not_found)?;
    let file_name = route_file.file_name().map(|n| n.to_string_lossy().to_lowercase()).ok_or_else(not_found)?;
    let mut aps: Vec<PathBuf> = fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ap")))
        .collect();
    // `MainContent.ap` first: that is where the route file lives.
    aps.sort_by_key(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("MainContent.ap")));
    for ap in aps {
        let Ok(file) = fs::File::open(&ap) else { continue };
        let Ok(mut zip) = zip::ZipArchive::new(file) else { continue };
        let name = (0..zip.len()).find_map(|i| {
            let n = zip.name_for_index(i)?.ok()?.into_owned();
            (n.replace('\\', "/").to_lowercase() == file_name).then_some(n)
        });
        if let Some(name) = name {
            if let Ok(mut entry) = zip.by_name(&name) {
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut bytes)?;
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
        }
    }
    Err(not_found())
}

/// The route in folder `dir`; `None` without readable route properties.
pub(crate) fn route_info(dir: &Path, folder: String) -> Option<RouteInfo> {
    let route_file = dir.join("RouteProperties.xml");
    // Installed routes keep the file either loose or packed in the route's `.ap` archives.
    let xml = read_route_xml(&route_file).ok()?;
    let names = read_display_names(&xml).unwrap_or_default();
    Some(RouteInfo { folder, route_file, names })
}

/// Lists every `Content\Routes\<id>` folder that has a `RouteProperties.xml` (loose or inside an `.ap`).
/// Unreadable files are kept with an empty name list so they still show up.
pub fn list_routes(railworks_root: &Path) -> Vec<RouteInfo> {
    let routes_dir = railworks_root.join("Content").join("Routes");
    let Ok(entries) = fs::read_dir(&routes_dir) else {
        return Vec::new();
    };
    let mut routes: Vec<RouteInfo> = entries
        .flatten()
        .filter_map(|entry| route_info(&entry.path(), entry.file_name().to_string_lossy().into_owned()))
        .collect();
    routes.sort_by(|a, b| a.folder.cmp(&b.folder));
    routes
}
