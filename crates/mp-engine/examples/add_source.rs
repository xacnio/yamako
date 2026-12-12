//! Add a patch source in a temp dir and show what the engine does with it.
//! cargo run -p mp-engine --example add_source -- <owner/repo | url>
fn main() -> anyhow::Result<()> {
    let input = std::env::args().nth(1).expect("source");
    let dir = std::env::temp_dir().join("yamako-add-source");
    let _ = std::fs::remove_dir_all(&dir);
    let mut e = mp_engine::Engine::open(&dir, "en-US");
    match e.add_source("MorpheApp/morphe-patches") {
        Ok(_) => println!("unexpected: duplicate accepted"),
        Err(err) => println!("duplicate: {err:#}"),
    }
    let src = e.add_source(&input)?;
    println!("added {} ({}) bundle={:?}", src.name, src.repo, e.bundle_path(&src.repo));
    println!("list present: {}", e.patch_list(&src.repo).is_some());
    for r in e.list_requests() {
        println!("list request: source={} version={}", r["source"], r["version"]);
    }
    e.remove_source(&src.repo)?;
    println!("after remove: sources={:?}", e.settings.patch_sources.iter().map(|s| &s.repo).collect::<Vec<_>>());
    Ok(())
}
