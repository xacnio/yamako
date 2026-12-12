//! Live smoke test against Play: `cargo run -p mp-play --example probe -- [package]`
//! Logs in anonymously, prints details and the delivery file list (no download).

fn main() -> anyhow::Result<()> {
    let pkg = std::env::args().nth(1).unwrap_or_else(|| "com.google.android.youtube".into());
    let cache = std::env::temp_dir().join("yamako-probe-session.json");
    let session = match std::fs::read(&cache).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(s) => s,
        None => {
            let s = mp_play::Session::anonymous(
                "https://auroraoss.com/api/auth",
                mp_play::Device::default_profile(),
                "en-US",
            )?;
            std::fs::write(&cache, serde_json::to_vec(&s)?)?;
            s
        }
    };
    println!("session: gsf_id={} config_token={}", session.gsf_id, !session.device_config_token.is_empty());
    let mut play = mp_play::Play::new(session);
    let info = play.details(&pkg)?;
    println!("{info:#?}");
    let bulk = play.bulk_details(&[pkg.clone(), "com.spotify.music".into()])?;
    for a in &bulk {
        println!("bulk: {} {} ({})", a.package, a.version_name, a.version_code);
    }
    for q in ["spotify", "whatsapp"] {
        let r = match play.search(q) { Ok(r) => r, Err(e) => { println!("search {q}: ERR {e:#}"); continue } };
        println!("search {q}: {} results", r.len());
        for a in r.iter().take(4) {
            println!("  {} | {} | {:?} | {:?} | icon={}", a.title, a.package, a.rating, a.downloads, a.icon_url.is_some());
        }
    }
    let d = play.delivery(&pkg, info.version_code, info.offer_type)?;
    println!("delivery vc={} total={} MB cookie={}", d.version_code, d.total_size() / 1_000_000, d.cookie.is_some());
    for f in &d.files {
        println!("  {:?} {} {} KB sha256={}", f.kind, f.name, f.size / 1000, f.sha256.is_some());
    }
    Ok(())
}
