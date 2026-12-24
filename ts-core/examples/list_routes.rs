//! Usage: cargo run -p ts-core --example list_routes -- <RailWorks root> [Language]
use std::path::PathBuf;
use std::time::Instant;
use ts_core::list_routes;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).expect("RailWorks root"));
    let lang = args.get(2).map(String::as_str).unwrap_or("German");
    let t = Instant::now();
    let routes = list_routes(&root);
    println!("{} routes in {:?}", routes.len(), t.elapsed());
    for r in &routes {
        println!("{:<40} {}", r.display_name(lang), r.folder);
    }
}
