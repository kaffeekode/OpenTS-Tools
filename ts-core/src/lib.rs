//! Core logic for OpenTS-Tools: route listing, asset indexing, route checks.

pub mod assets;
pub mod open_path;
pub mod qd;
pub mod qd_batch;
pub mod consists;
pub mod content;
pub mod curves;
pub mod dcsv;
pub mod editor;
pub mod savefile;
pub mod weather;
pub mod error;
pub mod extra;
pub mod placements;
pub mod markers;
pub mod physics;
pub mod providers;
pub mod route;
pub mod routes;
pub mod scenario_consists;
pub mod scenario_details;
pub mod scenario_grid;
pub mod scenario_saves;
pub mod scenario_stops;
pub mod scenario_props;
pub mod scenario_fields;
pub mod scenario_items;
pub mod scenario_marks;
pub mod scenario_time;
pub mod serz_read;
pub mod stock_index;
pub mod substitute;
pub mod dead;
pub mod textures;
pub mod trackheight;
pub mod trackswap;
pub mod xml_view;
pub mod tools;
pub mod lan;
pub mod route_info;
pub mod route_park;
pub mod clone;
pub mod clone_reskin;
pub mod where_used;
pub mod slip;
pub mod small_tools;
pub mod skeletons_route;
pub mod asset_edit;
pub mod asset_edit2;
pub mod asset_list;
pub mod asset_files;
pub mod image_view;
pub mod image_apps;
pub mod asset_tools;
pub mod packaging;
pub mod consist_build;
pub mod skeletons;
pub mod providers_edit;
pub mod testenv;
pub mod vehicle_swap;
pub mod swap_fixup;
pub mod swap_plan;
pub mod swap_rules;
pub mod route_missing;
pub mod vehicle_cache;
pub mod update;
pub mod multi_replace;
pub mod trackmap;
pub mod train_sets;
pub mod installed_sets;
pub mod set_replace;

use std::path::{Path, PathBuf};

pub use assets::AssetIndex;
pub use error::{Error, Result};
pub use routes::{list_routes, RouteInfo, LANGUAGES};

/// Result of checking one route's asset references.
#[derive(Debug, Default)]
pub struct RouteReport {
    pub route_file: PathBuf,
    /// Every distinct reference found in the route XML.
    pub references: Vec<String>,
    /// References that resolve to no file in the index.
    pub missing: Vec<String>,
    /// References that match several files and could not be narrowed down.
    pub ambiguous: Vec<(String, Vec<String>)>,
    /// References with an empty Provider or Product. These are reported
    /// as a description error, not as a missing asset.
    pub invalid: Vec<String>,
}

/// Checks the `RouteProperties.xml` at `route_file` against `index`.
pub fn check_route(route_file: &Path, index: &AssetIndex) -> Result<RouteReport> {
    let xml = routes::read_route_xml(route_file)?;
    let (blueprints, invalid) = route::split_invalid(route::extract_blueprints(&xml)?);
    let references = route::sorted_paths(&blueprints);
    let missing = missing_blueprints(&blueprints, index);
    Ok(RouteReport {
        route_file: route_file.to_path_buf(),
        references,
        missing,
        ambiguous: Vec::new(),
        invalid,
    })
}

/// Every blueprint whose file `Assets\<Provider>\<Product>\<BlueprintID>` does not
/// exist, checked exactly (no suffix guessing), in parallel.
pub fn missing_blueprints(blueprints: &[route::BlueprintRef], index: &AssetIndex) -> Vec<String> {
    use rayon::prelude::*;
    let mut missing: Vec<String> = blueprints
        .par_iter()
        .filter(|b| {
            // The XML names the source file, RailWorks ships the compiled one
            // (Clear.xml on disk is Clear.bin), so either spelling counts.
            !compiled_alternatives(&b.path()).iter().any(|p| index.contains_exact(p))
        })
        .map(route::BlueprintRef::path)
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// The reference itself plus its compiled-equivalent spelling, if any.
/// `.xml` -> `.bin` and `.proxyxml` -> `.proxybin`.
pub fn compiled_alternatives(reference: &str) -> Vec<String> {
    let mut out = vec![reference.to_string()];
    let lower = reference.to_ascii_lowercase();
    if lower.ends_with(".proxyxml") {
        let base = &reference[..reference.len() - ".proxyxml".len()];
        out.push(format!("{base}.proxybin"));
    } else if lower.ends_with(".xml") {
        let base = &reference[..reference.len() - ".xml".len()];
        out.push(format!("{base}.bin"));
    }
    out
}
