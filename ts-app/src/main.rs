//! OpenTS-Tools, egui front end.
//!
//! Routes load instantly from their `RouteProperties.xml` and show their name in
//! the chosen language. The asset index is built only once a route is selected,
//! and the asset check runs right after that.

// Release builds are GUI programs: without this Windows opens an empty console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod asset_list_view;
mod bp_pick;
mod close_guard;
mod consist_build_view;
mod consist_edit_view;
mod editor_view;
mod editor_xml;
mod marker_set_view;
mod graphs_view;
mod image_viewer;
mod i18n;
mod issue_report;
#[cfg(feature = "dev")]
mod map_view;
mod physics_view;
mod qd_view;
mod qd_grid_view;
mod route_edit;
mod route_extra;
mod route_park_view;
mod route_missing_view;
mod route_view;
mod multi_replace_view;
mod packaging_view;
mod pick;
mod small_tools_view;
mod scenario_details_view;
mod scenario_editor_consists;
mod scenario_editor_view;
mod scenario_grid_view;
mod scenario_list_view;
mod scenario_pending;
mod scenario_replace;
mod scenario_saves_view;
mod scenario_swap_rules;
mod timetable_view;
mod scenario_vehicle_swap;
mod scenario_workspace;
mod stock_view;
mod theme;
mod update_view;
mod vehicle_pictures;
mod vehicle_tiles;
mod vehicle_store;
mod whats_new;
mod view;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use eframe::egui::{self, Color32, RichText};
use ts_core::content::{check_content, ContentReport};
use ts_core::extra::{check_extras, ExtraReport};
use ts_core::editor::{find_in_files, open_document, save_document_numbered, FileHit};
use ts_core::content::{find_objects, line_report, ObjectHit};
use ts_core::consists::{check_consists_in, find_preload_folders, save_consist, ConsistFile, ConsistKind, Vehicle};
use ts_core::route::BlueprintRef;
use ts_core::dcsv::{parse_csv, read_dcsv_file, rows_to_csv, rows_to_dcsv};
use ts_core::markers::read_markers;
use ts_core::providers::provider_summary;
use ts_core::substitute::{substitute_in_route, Substitution};
use ts_core::scenario_props::class_label;
use ts_core::textures::{dds_to_tgpcdx, tgpcdx_to_dds};
use ts_core::tools::{clone_scenario, delete_scenario, stock_of_all_routes, delete_route, new_route_id, route_index_rows, extract_properties, find_zero_length, make_writable, list_scenarios, unpack_ap, clear_temp, list_ap_files, package_assets, sdb_cache, stock_used, write_csv, CacheAction};
use ts_core::{check_route, list_routes, AssetIndex, RouteInfo, RouteReport, LANGUAGES};

use route_view::{Derived, RouteTab};

/// Typical Steam install folder. Only a suggestion: it is used as the initial value when it exists
/// (or when `TS_RAILWORKS` points to an install); otherwise the field starts empty and the user picks the folder.
const SUGGESTED_RAILWORKS: &str = r"C:\Program Files (x86)\Steam\steamapps\common\RailWorks";

const DEFAULT_LANGUAGE: &str = "German";
/// Keys of the remembered choices in `view_settings.txt`.
const RAILWORKS_KEY: &str = "railworks";
const LANGUAGE_KEY: &str = "language";

/// The folder at start: `TS_RAILWORKS`, else the one chosen before (also when it is missing right now, e.g. on a drive
/// that is not connected: it must not silently turn into another install), else the suggestion.
fn start_railworks(env: Option<PathBuf>, saved: Option<String>, suggested: &str) -> String {
    if let Some(p) = env.filter(|p| p.is_dir()) {
        return p.to_string_lossy().into_owned();
    }
    if let Some(s) = saved.filter(|s| !s.trim().is_empty()) {
        return s;
    }
    if std::path::Path::new(suggested).is_dir() {
        suggested.to_string()
    } else {
        String::new()
    }
}

/// The language chosen before, when it is one the program knows.
fn start_language(saved: Option<String>) -> String {
    saved.filter(|s| LANGUAGES.iter().any(|l| l == s)).unwrap_or_else(|| DEFAULT_LANGUAGE.to_string())
}

/// Whether a typed or picked folder is worth remembering (half-typed paths are not).
fn looks_like_railworks(p: &std::path::Path) -> bool {
    p.join("serz64.exe").is_file() || p.join("Assets").is_dir() || p.join("Content").join("Routes").is_dir()
}

fn main() -> eframe::Result<()> {
    // header sniff results of the asset scan, kept next to the program (only new or changed files are read again)
    ts_core::assets::set_head_cache_file(Some(vehicle_store::head_cache_path()));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 840.0])
            .with_min_inner_size([960.0, 600.0])
            .with_title(concat!("OpenTS-Tools ", env!("OPENTS_VERSION")))
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native(
        "OpenTS-Tools",
        options,
        Box::new(|cc| {
            apply_theme(&cc.egui_ctx);
            let mut app = App::new();
            cc.egui_ctx.set_zoom_factor(app.ui_scale);
            app.whats_new_at_start();
            // a file given on the command line ("Open with", double click) opens in the editor
            if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| p.is_file()) {
                app.tab = Tab::Editor;
                app.ed.path = path.display().to_string();
                app.ed_open(path, false);
            }
            Ok(Box::new(app))
        }),
    )
}

fn apply_theme(ctx: &egui::Context) {
    theme::apply(ctx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Routes,
    Consists,
    Editor,
    Assets,
    Tools,
    Settings,
}

/// State of the consist tab.
#[derive(Default)]
struct ConsistState {
    scanned: bool,
    /// The folder search runs.
    scanning: bool,
    folders: Vec<PathBuf>,
    filter: String,
    selected: Option<PathBuf>,
    files: Vec<ConsistFile>,
    loading: bool,
    edit: Option<ConsistEdit>,
}

/// A consist being edited.
#[derive(Default)]
struct ConsistEdit {
    path: PathBuf,
    name: String,
    vehicles: Vec<Vehicle>,
    /// Name and vehicles as in the file.
    saved: (String, Vec<Vehicle>),
    /// Vehicle lists before each change.
    undo: Vec<Vec<Vehicle>>,
    /// Selected positions (from 1), and where a Shift selection starts.
    sel: std::collections::BTreeSet<usize>,
    anchor: Option<usize>,
    unfolded: std::collections::HashSet<usize>,
    /// State of the replacement list, the same as in the scenario workspace.
    ui: scenario_list_view::ScenUi,
    add: String,
    confirm_delete: bool,
    /// "Back" was pressed with changes.
    leaving: bool,
}

/// `Provider\\Product\\Blueprint\\Path.xml` to a blueprint reference.
fn parse_blueprint_path(text: &str) -> Option<BlueprintRef> {
    let mut parts = text.trim().splitn(3, '\\');
    let (provider, product, id) = (parts.next()?, parts.next()?, parts.next()?);
    (!provider.is_empty() && !product.is_empty() && !id.is_empty()).then(|| BlueprintRef {
        provider: provider.into(),
        product: product.into(),
        id: id.into(),
    })
}

/// State of the text editor tab.
#[derive(Default)]
struct EditorState {
    path: String,
    text: String,
    find: String,
    replace: String,
    match_case: bool,
    whole_word: bool,
    /// The element tree replaces the text field.
    tree_on: bool,
    tree: Option<(u64, Vec<ts_core::xml_view::Node>)>,
    /// Character range to select in the text field in the next frame (set by "Weiter suchen").
    select: Option<(usize, usize)>,
    dirty: bool,
    /// The file the text in the editor was read from or last saved to (the path field may already name another one).
    loaded_path: String,
    /// What waits for the answer of "Ungespeicherte Änderungen".
    ask: Option<editor_view::EdNext>,
    folder_hits: Vec<FileHit>,
    marker_set: Option<marker_set_view::MarkerSetDlg>,
    dds_path: String,
    message: String,
    phys_edit: std::collections::BTreeMap<String, String>,
    num_filter: String,
    num_edit: std::collections::BTreeMap<usize, String>,
}

/// Messages from background threads to the UI thread.
enum Job {
    Routes(Vec<RouteInfo>),
    /// The routes outside the game.
    Hidden(Vec<RouteInfo>),
    Index(Result<Arc<AssetIndex>, String>, f32),
    Check(String, Result<(RouteReport, ContentReport), String>),
    Extra(String, Result<ExtraReport, String>),
    Message(String),
    Preloads(Vec<PathBuf>),
    Objects(String, Result<Vec<ObjectHit>, String>),
    Found(Vec<ts_core::tools::FoundFile>),
    Weather(PathBuf, Vec<ts_core::weather::WeatherRef>),
    Consists(PathBuf, Result<Vec<ConsistFile>, String>),
    Update(update_view::UpdateMsg),
}

/// Actions chosen while drawing; they run after the frame so the drawing code never holds the app mutably twice.
#[derive(Default)]
struct Pending {
    start_extra: bool,
    do_package: bool,
    fix_preload: Option<Vec<(String, String)>>,
    subst_action: Option<(String, bool)>,
    start_object_search: bool,
    report_lines: Option<Vec<String>>,
    delete_now: bool,
    csv_job: Option<(&'static str, &'static str, Vec<String>)>,
}

struct App {
    save_as: String,
    confirm_mixmap: bool,
    time_conv: String,
    templates: Option<Vec<(PathBuf, Vec<String>)>>,
    desc: [String; 5],
    backup_dir: String,
    unused_items: Option<(String, Vec<String>)>,
    weather_list: Option<Vec<ts_core::weather::WeatherRef>>,
    weather_sel: usize,
    weather_loading: bool,
    /// The `Assets` folder `weather_list` belongs to.
    weather_root: PathBuf,
    /// Picture viewer of the editor and the external image programs.
    imgui: image_viewer::ImageUi,
    bp_kind: usize,
    bp_name: String,
    bp_x: String,
    bp_y: String,
    prov_name: String,
    prod_name: String,
    prov_assets: bool,
    prov_source: bool,
    find_query: String,
    find_scope: usize,
    find_hits: Vec<ts_core::tools::FoundFile>,
    find_running: bool,
    rtab: RouteTab,
    pend: Pending,
    derived: Option<Derived>,
    stock_filter: String,
    railworks: String,
    language: String,
    /// The values at start or saved last: only a change by the user is written.
    saved_railworks: String,
    saved_language: String,
    routes: Vec<RouteInfo>,
    park: route_park_view::RoutePark,
    filter: String,
    /// Folder id of the selected route.
    selected: Option<String>,
    index: Option<Arc<AssetIndex>>,
    index_building: bool,
    /// Route waiting for the index to finish.
    pending_check: Option<RouteInfo>,
    checking: bool,
    report: Option<(RouteReport, ContentReport)>,
    /// The track of each route for the "Karte" tab, read once (development builds only).
    #[cfg(feature = "dev")]
    track_maps: std::collections::HashMap<PathBuf, Arc<map_view::Track>>,
    extra: Option<ExtraReport>,
    extra_running: bool,
    /// Target folder for CSV export and packaging.
    out_dir: String,
    /// Set while the delete confirmation is shown.
    confirm_delete: bool,
    /// "Restore RouteProperties from .bak" waits for its answer: the file it is about.
    restore_props: Option<PathBuf>,
    /// The question a held back window close waits for (`close_guard`).
    close_wait: close_guard::CloseWait,
    tab: Tab,
    cons: ConsistState,
    /// Scenarios of the selected route (loose and archived).
    scenarios: Vec<ts_core::tools::ScenarioEntry>,
    obj_query: String,
    track_delta: String,
    subst_to: String,
    confirm_remove: Option<String>,
    obj_hits: Vec<ObjectHit>,
    obj_running: bool,
    clone_name: String,
    ed: EditorState,
    graphs: graphs_view::GraphState,
    physics: physics_view::PhysicsState,
    alist: asset_list_view::AssetListState,
    small: small_tools_view::SmallState,
    mr: multi_replace_view::MultiReplaceState,
    pack: packaging_view::PackState,
    /// Scenario tab (list page / edit page).
    scen: scenario_list_view::ScenUi,
    /// The cached rail vehicles of the chosen providers, for the replacement pickers.
    vstore: std::cell::RefCell<vehicle_store::VehicleStore>,
    /// Replacement vehicles chosen in this session, most recent first.
    recent_vehicles: Vec<BlueprintRef>,
    /// Preview pictures of vehicles (replacement panel, details window).
    pictures: vehicle_pictures::Pictures,
    /// The small ones in the vehicle tiles.
    thumbs: vehicle_pictures::Pictures,
    /// Whether the tiles show pictures (setting, `view_settings.txt`).
    tile_pictures: bool,
    /// Zoom factor of the interface as last saved.
    ui_scale: f32,
    /// The open "What's new" dialog.
    whats_new: Option<Vec<whats_new::Section>>,
    /// Which vehicle was swapped to which how often (file next to the program); and a counter of its changes.
    swap_history: ts_core::vehicle_cache::SwapHistory,
    swap_history_gen: u64,
    /// The route list is shown in full while a scenario is open (else only a narrow strip).
    routes_strip_open: bool,
    /// Route tab "Fehlende Fahrzeuge" (all scenarios of the route at once).
    rmiss: route_missing_view::RouteMissingUi,
    /// Route details, health marker of the route list, all used assets (`route_extra`).
    rex: route_extra::RouteExtra,
    /// Dialogs that change route files: replace/remove objects, swap track type, delete route (`route_edit`).
    redit: route_edit::RouteEdit,
    /// Version check and self-update (settings card, status bar chip).
    upd: update_view::UpdateUi,
    status: String,
    tx: Sender<Job>,
    rx: Receiver<Job>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let env = std::env::var_os("TS_RAILWORKS").map(PathBuf::from);
        let railworks = start_railworks(env, vehicle_pictures::setting(RAILWORKS_KEY), SUGGESTED_RAILWORKS);
        let language = start_language(vehicle_pictures::setting(LANGUAGE_KEY));
        i18n::set_language(&language);
        let mut app = Self {
            save_as: String::new(),
            confirm_mixmap: false,
            time_conv: String::new(),
            templates: None,
            desc: Default::default(),
            backup_dir: String::new(),
            unused_items: None,
            weather_list: None,
            weather_sel: 0,
            weather_loading: false,
            weather_root: PathBuf::new(),
            imgui: Default::default(),
            bp_kind: 0,
            bp_name: String::new(),
            bp_x: String::new(),
            bp_y: String::new(),
            prov_name: String::new(),
            prod_name: String::new(),
            prov_assets: true,
            prov_source: false,
            find_query: String::new(),
            find_scope: 0,
            find_hits: Vec::new(),
            find_running: false,
            rtab: RouteTab::Overview,
            pend: Pending::default(),
            derived: None,
            stock_filter: String::new(),
            railworks: railworks.clone(),
            language: language.clone(),
            saved_railworks: railworks,
            saved_language: language,
            routes: Vec::new(),
            filter: String::new(),
            selected: None,
            index: None,
            index_building: false,
            pending_check: None,
            checking: false,
            report: None,
            #[cfg(feature = "dev")]
            track_maps: Default::default(),
            extra: None,
            extra_running: false,
            out_dir: default_out_dir(),
            confirm_delete: false,
            restore_props: None,
            close_wait: Default::default(),
            tab: Tab::Routes,
            cons: ConsistState::default(),
            scenarios: Vec::new(),
            obj_query: String::new(),
            track_delta: String::new(),
            subst_to: String::new(),
            confirm_remove: None,
            obj_hits: Vec::new(),
            obj_running: false,
            clone_name: String::new(),
            ed: EditorState::default(),
            graphs: Default::default(),
            physics: Default::default(),
            alist: Default::default(),
            small: Default::default(),
            mr: Default::default(),
            pack: Default::default(),
            scen: Default::default(),
            vstore: Default::default(),
            recent_vehicles: Vec::new(),
            pictures: Default::default(),
            thumbs: vehicle_pictures::Pictures::thumbnails(),
            tile_pictures: vehicle_pictures::tile_pictures_setting(),
            ui_scale: vehicle_pictures::ui_scale_setting(),
            whats_new: None,
            swap_history: ts_core::vehicle_cache::SwapHistory::load(&vehicle_store::history_path()),
            swap_history_gen: 0,
            routes_strip_open: false,
            park: Default::default(),
            rmiss: Default::default(),
            rex: Default::default(),
            redit: Default::default(),
            upd: update_view::UpdateUi::load(),
            status: String::new(),
            tx,
            rx,
        };
        app.load_routes();
        app
    }

    /// Writes a changed RailWorks folder or language, so that the next start (also after an update) has them.
    fn remember_choices(&mut self) {
        if self.railworks != self.saved_railworks && looks_like_railworks(std::path::Path::new(self.railworks.trim())) {
            self.saved_railworks = self.railworks.clone();
            if let Err(e) = vehicle_pictures::save_setting(RAILWORKS_KEY, self.railworks.trim()) {
                self.status = i18n::tf("Einstellung nicht gespeichert: {}", &[&e]);
            }
        }
        if self.language != self.saved_language {
            self.saved_language = self.language.clone();
            if let Err(e) = vehicle_pictures::save_setting(LANGUAGE_KEY, &self.language) {
                self.status = i18n::tf("Einstellung nicht gespeichert: {}", &[&e]);
            }
        }
    }

    fn load_routes(&mut self) {
        if self.railworks.trim().is_empty() {
            self.routes.clear();
            self.park = Default::default();
            self.status = i18n::tr("Kein RailWorks-Ordner gewählt (Einstellungen).");
            return;
        }
        let root = PathBuf::from(self.railworks.trim());
        self.park = Default::default();
        self.status = i18n::tr("Routen werden geladen …");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Job::Hidden(ts_core::route_park::list_parked(&root)));
            let _ = tx.send(Job::Routes(list_routes(&root)));
        });
    }

    /// Selecting a route starts its asset check. The index is built first if needed.
    fn select_route(&mut self, route: RouteInfo) {
        self.confirm_delete = false;
        self.scen = Default::default();
        self.obj_hits.clear();
        self.selected = Some(route.folder.clone());
        self.scenarios = list_scenarios(&PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(&route.folder), &self.language);
        self.report = None;
        self.derived = None;
        self.extra = None;
        if let Some(index) = self.index.clone() {
            self.spawn_check(route, index);
        } else {
            self.pending_check = Some(route);
            if !self.index_building {
                self.index_building = true;
                self.status = i18n::tr("Asset-Index wird einmalig aufgebaut …");
                let assets = PathBuf::from(self.railworks.trim()).join("Assets");
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let started = Instant::now();
                    let result = AssetIndex::scan(&assets)
                        .map(Arc::new)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Job::Index(result, started.elapsed().as_secs_f32()));
                });
            }
        }
    }

    /// Throws away everything computed from the installed assets (asset index, the route check, the missing-vehicle
    /// counts, the loaded scenario) and starts the check of the selected route again. Keeps the open scenario page and
    /// section. The consist tab reloads and the vehicle cache is rechecked (changed files only) when the new index is
    /// there.
    pub(crate) fn refresh_checks(&mut self) {
        let Some(folder) = self.selected.clone() else { return };
        let Some(route) = self.routes.iter().find(|r| r.folder == folder).cloned() else { return };
        let old = std::mem::take(&mut self.scen);
        // the track is read again, the tiles may have changed
        #[cfg(feature = "dev")]
        {
            let dir = self.route_dir();
            self.track_maps.remove(&dir);
        }
        self.index = None;
        self.select_route(route);
        self.scen.page = old.page;
        self.scen.ed.section = old.ed.section;
        self.scen.ed.consist_sel = old.ed.consist_sel;
        // the marks of the open scenario (and a running save) stay
        self.scen.ed.ws.pend = old.ed.ws.pend;
        self.status = i18n::tr("Neu prüfen: Assets werden neu eingelesen …");
    }

    fn spawn_check(&mut self, route: RouteInfo, index: Arc<AssetIndex>) {
        self.checking = true;
        self.status = i18n::tf("Prüfe {} …", &[&route.display_name(&self.language)]);
        let tx = self.tx.clone();
        let root = PathBuf::from(self.railworks.trim());
        thread::spawn(move || {
            let result = (|| -> Result<(RouteReport, ContentReport), String> {
                let route_report = check_route(&route.route_file, &index).map_err(|e| e.to_string())?;
                let route_dir = root.join("Content").join("Routes").join(&route.folder);
                let temp = std::env::temp_dir();
                let content = check_content(
                    &route_dir,
                    &root.join("serz64.exe"),
                    &index,
                    &temp.join("ts-tools-work"),
                    &temp.join("ts-tools-cache"),
                )
                .map_err(|e| e.to_string())?;
                Ok((route_report, content))
            })();
            let _ = tx.send(Job::Check(route.folder, result));
        });
    }

    /// Additional check: geometry, audio and texture files of the used blueprints.
    fn spawn_extra(&mut self) {
        let (Some(folder), Some(index), Some((_, content))) =
            (self.selected.clone(), self.index.clone(), self.report.as_ref())
        else {
            return;
        };
        let blueprints = content.blueprints.clone();
        self.extra_running = true;
        self.status = i18n::tr("Zusatzprüfung läuft (Geometrie, Audio, Texturen) …");
        let tx = self.tx.clone();
        let root = PathBuf::from(self.railworks.trim());
        thread::spawn(move || {
            let temp = std::env::temp_dir();
            let result = check_extras(
                &blueprints,
                &index,
                &root.join("serz64.exe"),
                &temp.join("ts-tools-extra-work"),
                &temp.join("ts-tools-cache"),
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(Job::Extra(folder, result));
        });
    }

    /// Runs a file operation on a background thread and reports its result in the status bar.
    fn spawn_task(&mut self, label: &str, task: impl FnOnce() -> Result<String, String> + Send + 'static) {
        self.status = format!("{} …", i18n::tr(label));
        let tx = self.tx.clone();
        let job = close_guard::WriteJob::start();
        thread::spawn(move || {
            let _job = job;
            let msg = task().unwrap_or_else(|e| i18n::tf("Fehler: {}", &[&e]));
            let _ = tx.send(Job::Message(msg));
        });
    }

    /// Replaces or removes a missing scenery item in the loose tiles of the selected route.
    fn run_substitution(&mut self, folder: String, from: BlueprintRef, action: Substitution) {
        let root = PathBuf::from(self.railworks.trim());
        let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
        let label = if matches!(action, Substitution::Remove) { "Entferne Objekt" } else { "Ersetze Objekt" };
        self.spawn_task(label, move || {
            let tmp = std::env::temp_dir();
            let r = substitute_in_route(&dir, &serz, &tmp.join("ts-tools-subst-work"), &tmp.join("ts-tools-cache"), &from, &action)
                .map_err(|e| e.to_string())?;
            Ok(i18n::tf(
                "{} Objekte in {} Tiles geändert (.bak je Tile). Route neu wählen, um erneut zu prüfen. Objekte in .ap-Tiles bleiben unverändert.",
                &[&r.items_changed, &r.tiles_changed],
            ))
        });
    }

    fn export_csv(&mut self, name: &str, header: &str, rows: Vec<String>) {
        let dir = PathBuf::from(self.out_dir.trim());
        let file = format!("{}_{}.csv", self.selected.clone().unwrap_or_default(), name);
        let header = header.to_string();
        self.spawn_task("Export", move || {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(file);
            write_csv(&path, &header, &rows).map_err(|e| e.to_string())?;
            Ok(i18n::tf("{} Zeilen geschrieben: {}", &[&rows.len(), &path.display()]))
        });
    }

    fn package(&mut self) {
        let (Some(folder), Some(index), Some((_, content))) =
            (self.selected.clone(), self.index.clone(), self.report.as_ref())
        else {
            return;
        };
        let blueprints = content.blueprints.clone();
        let dest = PathBuf::from(self.out_dir.trim()).join(format!("{folder}_package"));
        self.spawn_task("Paketiere Assets", move || {
            let r = package_assets(&blueprints, &index, &dest).map_err(|e| e.to_string())?;
            Ok(i18n::tf(
                "Paket: {} Dateien kopiert, {} nicht vorhanden → {}",
                &[&r.copied, &r.missing.len(), &dest.display()],
            ))
        });
    }

    fn drain_jobs(&mut self) {
        while let Ok(job) = self.rx.try_recv() {
            match job {
                Job::Hidden(routes) => self.park.hidden = routes,
                Job::Routes(routes) => {
                    self.status = i18n::tf("{} Routen geladen.", &[&routes.len()]);
                    self.routes = routes;
                    self.start_route_health();
                    self.selected = None;
                    self.report = None;
                    self.derived = None;
                }
                Job::Index(Ok(index), secs) => {
                    self.index_building = false;
                    self.status = i18n::tf("Index fertig: {} Dateien in {} s.", &[&index.len(), &format!("{:.1}", secs)]);
                    self.index = Some(index.clone());
                    self.recheck_vehicle_cache();
                    if self.tab == Tab::Consists && self.cons.selected.is_some() {
                        self.load_consists();
                    }
                    if let Some(route) = self.pending_check.take() {
                        if self.selected.as_deref() == Some(route.folder.as_str()) {
                            self.spawn_check(route, index);
                        }
                    }
                }
                Job::Index(Err(e), _) => {
                    self.index_building = false;
                    self.pending_check = None;
                    self.status = i18n::tf("Index-Fehler: {}", &[&e]);
                }
                Job::Check(folder, Ok((route_report, content))) => {
                    self.checking = false;
                    if self.selected.as_deref() == Some(folder.as_str()) {
                        let derived = Derived::new(&route_report, &content);
                        let missing = derived.route_missing.len() + derived.scenario_missing;
                        self.status = i18n::tf(
                            "Fehlend: {} (Strecke {}, Aufgaben {}) · mehrdeutig: {}",
                            &[
                                &missing,
                                &derived.route_missing.len(),
                                &derived.scenario_missing,
                                &(route_report.ambiguous.len() + content.ambiguous.len()),
                            ],
                        );
                        self.derived = Some(derived);
                        self.report = Some((route_report, content));
                    }
                }
                Job::Check(_, Err(e)) => {
                    self.checking = false;
                    self.status = i18n::tf("Prüfung fehlgeschlagen: {}", &[&e]);
                }
                Job::Message(msg) => self.status = msg,
                Job::Update(msg) => self.on_update_msg(msg),
                Job::Weather(root, list) => {
                    if root == self.weather_root {
                        self.weather_list = Some(list);
                        self.weather_loading = false;
                    }
                }
                Job::Found(hits) => {
                    self.find_running = false;
                    self.status = i18n::tf("{} Treffer.", &[&hits.len()]);
                    self.find_hits = hits;
                }
                Job::Objects(folder, result) => {
                    self.obj_running = false;
                    if self.selected.as_deref() == Some(folder.as_str()) {
                        match result {
                            Ok(hits) => {
                                self.status = i18n::tf("{} Treffer.", &[&hits.len()]);
                                self.obj_hits = hits;
                            }
                            Err(e) => self.status = i18n::tf("Objektsuche fehlgeschlagen: {}", &[&e]),
                        }
                    }
                }
                Job::Preloads(list) => {
                    self.status = i18n::tf("{} PreLoad-Ordner gefunden.", &[&list.len()]);
                    self.cons.folders = list;
                    self.cons.scanning = false;
                }
                Job::Consists(folder, result) => {
                    self.cons.loading = false;
                    if self.cons.selected.as_ref() == Some(&folder) {
                        match result {
                            Ok(files) => {
                                self.status = i18n::tf("{} Consists/Fragmente gelesen.", &[&files.len()]);
                                self.cons.files = files;
                            }
                            Err(e) => self.status = i18n::tf("Consists: {}", &[&e]),
                        }
                    }
                }
                Job::Extra(folder, result) => {
                    self.extra_running = false;
                    match result {
                        Ok(extra) if self.selected.as_deref() == Some(folder.as_str()) => {
                            self.status = i18n::tf(
                                "Zusatzprüfung fertig: Geometrie {} fehlend, Audio {} fehlend, Texturen {} fehlend, {} nicht lesbar",
                                &[&extra.geometry.missing.len(), &extra.audio.missing.len(), &extra.textures.missing.len(), &extra.unreadable.len()],
                            );
                            self.extra = Some(extra);
                        }
                        Ok(_) => {}
                        Err(e) => self.status = i18n::tf("Zusatzprüfung fehlgeschlagen: {}", &[&e]),
                    }
                }
            }
        }
    }

    /// The weather files of the install: from `weather_list.txt` next to the program, else scanned once in the
    /// background (and kept there); `rescan` reads `Assets` again.
    pub(crate) fn ensure_weather(&mut self, rescan: bool) {
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        if assets != self.weather_root {
            self.weather_root = assets.clone();
            self.weather_list = None;
            self.weather_loading = false;
        }
        if self.weather_loading || (self.weather_list.is_some() && !rescan) {
            return;
        }
        let file = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_default().join("weather_list.txt");
        if !rescan {
            self.weather_list = ts_core::weather::load_list(&file, &assets);
            if self.weather_list.is_some() {
                return;
            }
        }
        self.weather_loading = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let list = ts_core::weather::list_weather_with_archives(&assets);
            // an empty list may be a folder that is not there yet: not kept
            if !list.is_empty() {
                let _ = ts_core::weather::save_list(&file, &assets, &list);
            }
            let _ = tx.send(Job::Weather(assets, list));
        });
    }

    fn busy(&self) -> bool {
        self.checking || self.index_building || self.extra_running || self.find_running || self.weather_loading || self.cons.scanning || self.cons.loading
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        // the start window does not fit a low screen (Full HD at 125 % and up): use the whole work area there
        static FITTED: std::sync::Once = std::sync::Once::new();
        if let Some(monitor) = root.ctx().input(|i| i.viewport().monitor_size) {
            FITTED.call_once(|| {
                if monitor.y < 930.0 {
                    root.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
            });
        }
        pick::set_context(frame, self.railworks.trim());
        i18n::set_language(&self.language);
        let ctx = root.ctx().clone();
        self.drain_jobs();
        // changed in the settings or with Ctrl +/-: remember it
        if (ctx.zoom_factor() - self.ui_scale).abs() > 0.001 {
            self.ui_scale = ctx.zoom_factor();
            if let Err(e) = vehicle_pictures::save_ui_scale_setting(self.ui_scale) {
                self.status = e.to_string();
            }
        }
        self.poll_vehicle_scan(&ctx);
        self.poll_route_extra(&ctx);
        self.poll_route_edit(&ctx);
        self.update_tick(&ctx);
        if std::mem::take(&mut self.vstore.borrow_mut().want_index) {
            self.start_index_build();
        }
        if self.busy() || self.obj_running {
            ctx.request_repaint();
        }
        self.shell(root);
        self.remember_choices();
        self.editor_guard(root);
        self.scenario_guard(root);
        self.update_popup(&ctx);
        self.whats_new_dialog(&ctx);
        self.close_guard(&ctx);
        self.route_edit_dialogs(&ctx);
        self.run_pending();
    }
}

impl App {
    /// Runs the actions that the drawing code asked for.
    fn run_pending(&mut self) {
        let Pending {
            start_extra,
            do_package,
            fix_preload,
            subst_action,
            start_object_search,
            report_lines,
            delete_now,
            csv_job,
        } = std::mem::take(&mut self.pend);
        if start_extra {
            self.spawn_extra();
        }
        if do_package {
            self.package();
        }
        if let (Some(sets), Some(folder)) = (fix_preload, self.selected.clone()) {
            let file = PathBuf::from(self.railworks.trim()).join("Content").join("Routes").join(&folder).join("RouteProperties.xml");
            self.status = match std::fs::read_to_string(&file) {
                Err(e) => i18n::tf("RouteProperties.xml nicht lesbar: {}", &[&e]),
                Ok(text) => {
                    let (new, n) = ts_core::providers::add_missing_preloads(&text, &sets);
                    if n == 0 {
                        i18n::tr("Preload-Liste ist vollständig, nichts geändert.")
                    } else {
                        // keeps a .bak (once), deletes the .MD5 and writes nothing if the backup fails
                        match ts_core::editor::commit_files(&[(file.clone(), new.into_bytes())]) {
                            Ok(()) => i18n::tf("{} Einträge in RBlueprintSetPreLoad ergänzt (.bak angelegt).", &[&n]),
                            Err(e) => i18n::tf("Schreiben fehlgeschlagen: {}", &[&e]),
                        }
                    }
                }
            };
        }
        if let Some((path, remove)) = subst_action {
            self.confirm_remove = None;
            let from = parse_blueprint_path(&path);
            let to = parse_blueprint_path(&self.subst_to);
            match (self.selected.clone(), from, remove, to) {
                (Some(folder), Some(from), true, _) => self.run_substitution(folder, from, Substitution::Remove),
                (Some(folder), Some(from), false, Some(to)) => self.run_substitution(folder, from, Substitution::Replace(to)),
                (_, _, false, None) => self.status = i18n::tr(r"Bitte oben das Ersatz-Asset als Provider\Product\Pfad eintragen."),
                _ => {}
            }
        }
        if start_object_search && !self.obj_query.trim().is_empty() {
            if let Some(folder) = self.selected.clone() {
                self.obj_running = true;
                self.obj_hits.clear();
                let root = PathBuf::from(self.railworks.trim());
                let (dir, serz) = (root.join("Content").join("Routes").join(&folder), root.join("serz64.exe"));
                let query = self.obj_query.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let tmp = std::env::temp_dir();
                    let result = find_objects(&dir, &serz, &tmp.join("ts-tools-find-work"), &tmp.join("ts-tools-cache"), &query, 2000)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Job::Objects(folder, result));
                });
            }
        }
        if let Some(lines) = report_lines {
            let dir = PathBuf::from(self.out_dir.trim());
            let file = dir.join(format!("{}_Check_Selected_Route.csv", self.selected.clone().unwrap_or_default()));
            self.status = match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, lines.join("
") + "
")) {
                Ok(()) => i18n::tf("{} Zeilen → {}", &[&lines.len(), &file.display()]),
                Err(e) => i18n::tf("Export fehlgeschlagen: {}", &[&e]),
            };
        }
        if delete_now {
            self.confirm_delete = false;
            if let Some(folder) = self.selected.clone() {
                let routes = PathBuf::from(self.railworks.trim()).join("Content").join("Routes");
                match delete_route(&routes, &folder) {
                    Ok(()) => {
                        self.routes.retain(|r| r.folder != folder);
                        self.selected = None;
                        self.report = None;
                        self.status = i18n::tf("Route {} gelöscht.", &[&folder]);
                    }
                    Err(e) => self.status = i18n::tf("Löschen fehlgeschlagen: {}", &[&e]),
                }
            }
        }
        if let Some((name, header, rows)) = csv_job {
            self.export_csv(name, header, rows);
        }
    }
}

fn default_out_dir() -> String {
    std::env::var("USERPROFILE")
        .map(|h| format!(r"{h}\Documents\TS-Tools-Export"))
        .unwrap_or_else(|_| "TS-Tools-Export".into())
}

impl App {
    /// Starts the one-time asset index build (used by the route and the consist tab).
    fn start_index_build(&mut self) {
        if self.index.is_some() || self.index_building {
            return;
        }
        self.index_building = true;
        self.status = i18n::tr("Asset-Index wird einmalig aufgebaut …");
        let assets = PathBuf::from(self.railworks.trim()).join("Assets");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let started = Instant::now();
            let result = AssetIndex::scan(&assets).map(Arc::new).map_err(|e| e.to_string());
            let _ = tx.send(Job::Index(result, started.elapsed().as_secs_f32()));
        });
    }

    /// Reads the selected PreLoad folder; builds the index first if needed (continues when it is ready).
    fn load_consists(&mut self) {
        let Some(folder) = self.cons.selected.clone() else { return };
        let Some(index) = self.index.clone() else {
            self.start_index_build();
            return;
        };
        self.cons.loading = true;
        let serz = PathBuf::from(self.railworks.trim()).join("serz64.exe");
        let cache = std::env::temp_dir().join("ts-tools-cache");
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = check_consists_in(&folder, &serz, &index, &cache).map_err(|e| e.to_string());
            let _ = tx.send(Job::Consists(folder, result));
        });
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn a_chosen_folder_wins_over_the_suggestion() {
        let here = std::env::temp_dir();
        let suggested = here.to_string_lossy().into_owned();
        let saved = Some(r"Z:\not connected\RailWorks".to_string());
        assert_eq!(start_railworks(None, saved.clone(), &suggested), saved.clone().unwrap());
        assert_eq!(start_railworks(Some(here.clone()), saved, "x"), suggested);
        assert_eq!(start_railworks(None, None, &suggested), suggested);
        assert_eq!(start_railworks(None, Some(" ".into()), r"Z:\nothing"), "");
    }

    #[test]
    fn a_known_language_is_kept() {
        assert_eq!(start_language(Some("Dutch".into())), "Dutch");
        assert_eq!(start_language(Some("Klingon".into())), DEFAULT_LANGUAGE);
        assert_eq!(start_language(None), DEFAULT_LANGUAGE);
    }
}
