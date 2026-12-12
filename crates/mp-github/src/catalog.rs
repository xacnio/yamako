//! Community patch bundle catalogs: brosssh/revanced-external-bundles (with
//! release versions) merged with morphe-patches.software's catalog, which
//! knows more bundles (e.g. HushGram for Instagram).

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub use mp_core::settings::{BundleCatalog, CatalogKind};

/// Registry used for imports of bundles that came without one.
pub const CATALOG: &str = "https://revanced-external-bundles.brosssh.com";
pub const OFFICIAL_REPO: &str = "MorpheApp/morphe-patches";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogPatch {
    pub name: String,
    pub description: Option<String>,
    /// App versions the patch was tested with; empty = any version.
    #[serde(default)]
    pub versions: Vec<String>,
}

/// The newest release of one community bundle that has patches for an app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommunityBundle {
    /// Repository URL as registered in the catalog.
    pub source_url: String,
    pub owner: String,
    pub repo: String,
    pub avatar_url: Option<String>,
    pub repo_description: Option<String>,
    pub stars: u32,
    pub version: String,
    pub prerelease: bool,
    /// Release time, `YYYY-MM-DDTHH:MM:SS`.
    pub released_at: Option<String>,
    pub download_url: String,
    /// All patches in the bundle.
    pub total_patches: u32,
    /// Patches for the requested package.
    pub patches: Vec<CatalogPatch>,
    /// Last push to the repository, `YYYY-MM-DDTHH:MM:SSZ`.
    #[serde(default)]
    pub pushed_at: Option<String>,
    /// Registry API that listed the bundle (for imports of non-GitHub ones).
    #[serde(default)]
    pub registry: Option<String>,
    /// Patch count and tested versions for the app when the catalog gave no
    /// patch names (`patches` empty).
    #[serde(default)]
    pub app_patch_count: u32,
    #[serde(default)]
    pub app_versions: Vec<String>,
    #[serde(default)]
    pub unrestricted: bool,
}

impl CommunityBundle {
    /// App versions any of the patches was tested with, newest first.
    pub fn versions(&self) -> Vec<String> {
        let mut v: Vec<String> = if self.patches.is_empty() {
            self.app_versions.clone()
        } else {
            self.patches.iter().flat_map(|p| p.versions.iter().cloned()).collect()
        };
        v.sort_by(|a, b| mp_core::version::Version::parse(b).cmp(&mp_core::version::Version::parse(a)));
        v.dedup();
        v
    }

    /// Some patch works on any version.
    pub fn any_version(&self) -> bool {
        if self.patches.is_empty() {
            return self.unrestricted;
        }
        self.patches.iter().any(|p| p.versions.is_empty())
    }

    /// Patches for the app (named or only counted).
    pub fn patch_count(&self) -> usize {
        if self.patches.is_empty() {
            self.app_patch_count as usize
        } else {
            self.patches.len()
        }
    }
}

impl CommunityBundle {
    /// `owner/repo`, lowercase: the same bundle in either catalog.
    pub fn key(&self) -> String {
        format!("{}/{}", self.owner, self.repo).to_lowercase()
    }

    pub fn is_github(&self) -> bool {
        self.source_url.starts_with("https://github.com/")
    }

    /// Web page of the source: the GitHub repo, or the source URL.
    pub fn page_url(&self) -> String {
        if self.is_github() {
            format!("https://github.com/{}/{}", self.owner, self.repo)
        } else {
            self.source_url.clone()
        }
    }

    pub fn is_official(&self) -> bool {
        format!("{}/{}", self.owner, self.repo).eq_ignore_ascii_case(OFFICIAL_REPO)
    }

    /// What to store as the patch source: `owner/repo` for GitHub (updates
    /// straight from the repo), otherwise the catalog's "latest" endpoint.
    pub fn source_input(&self) -> String {
        if self.is_github() {
            format!("{}/{}", self.owner, self.repo)
        } else {
            latest_url(self.registry.as_deref().unwrap_or(CATALOG), &self.source_url, self.prerelease)
        }
    }
}

/// Catalog URL answering with the newest bundle of a source (JSON with
/// version + download_url, like `patches-bundle.json`).
pub fn latest_url(registry: &str, source_url: &str, prerelease: bool) -> String {
    let enc: String = source_url
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!(
        "{}/api/v3/bundle?source_url={enc}&version=latest&channel={}",
        registry.trim_end_matches('/'),
        if prerelease { "any" } else { "stable" }
    )
}

const QUERY: &str = r#"query($pkg: String!) {
  bundle(
    where: { bundle_type: { _ilike: "morphe%" }, is_latest: { _eq: true }, patches: { patch_packages: { package: { name: { _eq: $pkg } } } } }
    order_by: { created_at: desc }
    limit: 100
  ) {
    version is_prerelease created_at download_url
    source { url source_metadatum { owner_name repo_name repo_stars owner_avatar_url repo_description is_repo_archived repo_pushed_at } }
    patches(where: { patch_packages: { package: { name: { _eq: $pkg } } } }) {
      name description
      patch_packages(where: { package: { name: { _eq: $pkg } } }) { package { version } }
    }
    patches_aggregate { aggregate { count } }
  }
}"#;

#[derive(Deserialize)]
struct Resp {
    data: Option<Data>,
    #[serde(default)]
    errors: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct Data {
    bundle: Vec<RawBundle>,
}
#[derive(Deserialize)]
struct RawBundle {
    version: String,
    is_prerelease: bool,
    created_at: Option<String>,
    download_url: String,
    source: RawSource,
    patches: Vec<RawPatch>,
    patches_aggregate: Agg,
}
#[derive(Deserialize)]
struct RawPatch {
    name: String,
    description: Option<String>,
    #[serde(default)]
    patch_packages: Vec<RawPatchPackage>,
}
#[derive(Deserialize)]
struct RawPatchPackage {
    package: RawPackage,
}
#[derive(Deserialize)]
struct RawPackage {
    version: Option<String>,
}
#[derive(Deserialize)]
struct RawSource {
    url: String,
    source_metadatum: Option<Meta>,
}
#[derive(Deserialize)]
struct Meta {
    owner_name: Option<String>,
    repo_name: Option<String>,
    repo_stars: Option<u32>,
    owner_avatar_url: Option<String>,
    repo_description: Option<String>,
    #[serde(default)]
    is_repo_archived: Option<bool>,
    #[serde(default)]
    repo_pushed_at: Option<String>,
}
#[derive(Deserialize)]
struct Agg {
    aggregate: Count,
}
#[derive(Deserialize)]
struct Count {
    count: u32,
}

/// Every Morphe bundle with patches for `package` in the enabled
/// `catalogs`: the newest stable release per source (or the newest
/// pre-release when there is no stable one). The official bundle comes
/// first, then the most starred (ties: more patches first). Fails only when
/// every catalog does.
pub fn for_package(package: &str, catalogs: &[BundleCatalog]) -> Result<Vec<CommunityBundle>> {
    let enabled: Vec<&BundleCatalog> = catalogs.iter().filter(|c| c.enabled).collect();
    let mut out: Vec<CommunityBundle> = Vec::new();
    let mut first_err = None;
    let mut ok = false;
    // Registries first: they know release versions.
    for c in enabled.iter().filter(|c| c.kind == CatalogKind::Registry) {
        match registry_for_package(&c.url, package) {
            Ok(list) => {
                ok = true;
                for b in list {
                    match out.iter_mut().find(|o| o.key() == b.key()) {
                        Some(known) => {
                            known.stars = known.stars.max(b.stars);
                            if known.patches.is_empty() && !b.patches.is_empty() {
                                known.patches = b.patches;
                            }
                        }
                        None => out.push(b),
                    }
                }
            }
            Err(e) => {
                log::warn!("{}: {e:#}", c.name);
                first_err.get_or_insert(e);
            }
        }
    }
    for c in enabled.iter().filter(|c| c.kind == CatalogKind::SiteJson) {
        match site::catalog(&c.url) {
            Ok(cat) => {
                ok = true;
                site::merge(&cat, package, &mut out);
            }
            Err(e) => {
                log::warn!("{}: {e:#}", c.name);
                first_err.get_or_insert(e);
            }
        }
    }
    if let (false, Some(e)) = (ok, first_err) {
        return Err(e);
    }
    out.sort_by(|a, b| {
        b.is_official()
            .cmp(&a.is_official())
            .then(b.stars.cmp(&a.stars))
            .then(b.patches.len().cmp(&a.patches.len()))
    });
    Ok(out)
}

/// GraphQL first (patch names); registries that refuse the query as too
/// expensive (Jman's) answer the REST app endpoint instead.
fn registry_for_package(base: &str, package: &str) -> Result<Vec<CommunityBundle>> {
    match registry_graphql_for_package(base, package) {
        Ok(list) => Ok(list),
        Err(e) => {
            log::info!("{base}: GraphQL failed ({e:#}); using REST");
            rest::for_package(base, package).map_err(|re| e.context(format!("REST too: {re:#}")))
        }
    }
}

fn registry_graphql_for_package(base: &str, package: &str) -> Result<Vec<CommunityBundle>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .build()
        .into();
    let body = serde_json::json!({ "query": QUERY, "variables": { "pkg": package } });
    let mut resp = agent
        .post(&format!("{}/hasura/v1/graphql", base.trim_end_matches('/')))
        .header("User-Agent", "Yamako")
        .send_json(&body)
        .context("bundle catalog")?;
    let resp: Resp = resp.body_mut().read_json().context("bundle catalog response")?;
    if let Some(e) = resp.errors {
        bail!("bundle catalog: {e}");
    }
    let raw = resp.data.map(|d| d.bundle).unwrap_or_default();

    // Newest-first already; keep the first stable per source, else the first.
    let mut by_source: BTreeMap<String, RawBundle> = BTreeMap::new();
    for b in raw {
        if b.source.source_metadatum.as_ref().and_then(|m| m.is_repo_archived).unwrap_or(false) {
            continue;
        }
        match by_source.get(&b.source.url) {
            None => {
                by_source.insert(b.source.url.clone(), b);
            }
            Some(cur) if cur.is_prerelease && !b.is_prerelease => {
                by_source.insert(b.source.url.clone(), b);
            }
            _ => {}
        }
    }

    let mut out: Vec<CommunityBundle> = by_source
        .into_values()
        .map(|b| {
            let meta = b.source.source_metadatum;
            let mut path = b.source.url.trim_end_matches('/').rsplit('/');
            let repo_fallback = path.next().unwrap_or_default().to_string();
            let owner_fallback = path.next().unwrap_or_default().to_string();
            let mut patches: Vec<CatalogPatch> = b
                .patches
                .into_iter()
                .map(|p| {
                    let mut versions: Vec<String> = p.patch_packages.into_iter().filter_map(|pp| pp.package.version).collect();
                    versions.sort();
                    versions.dedup();
                    CatalogPatch { name: p.name, description: p.description, versions }
                })
                .collect();
            patches.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            // Same name twice (one per app version): merge the versions;
            // "any version" wins.
            patches.dedup_by(|later, kept| {
                if later.name != kept.name {
                    return false;
                }
                if later.versions.is_empty() || kept.versions.is_empty() {
                    kept.versions.clear();
                } else {
                    kept.versions.append(&mut later.versions);
                    kept.versions.sort();
                    kept.versions.dedup();
                }
                true
            });
            CommunityBundle {
                owner: meta.as_ref().and_then(|m| m.owner_name.clone()).unwrap_or(owner_fallback),
                repo: meta.as_ref().and_then(|m| m.repo_name.clone()).unwrap_or(repo_fallback),
                avatar_url: meta.as_ref().and_then(|m| m.owner_avatar_url.clone()),
                pushed_at: meta.as_ref().and_then(|m| m.repo_pushed_at.clone()),
                repo_description: meta.as_ref().and_then(|m| m.repo_description.clone()),
                stars: meta.as_ref().and_then(|m| m.repo_stars).unwrap_or(0),
                source_url: b.source.url,
                version: b.version,
                prerelease: b.is_prerelease,
                released_at: b.created_at,
                download_url: b.download_url,
                total_patches: b.patches_aggregate.aggregate.count,
                patches,
                registry: Some(base.trim_end_matches('/').to_string()),
                app_patch_count: 0,
                app_versions: Vec::new(),
                unrestricted: false,
            }
        })
        .collect();
    // A renamed or moved repository can be registered under two URLs.
    out.sort_by(|a, b| b.stars.cmp(&a.stars));
    let mut seen = std::collections::HashSet::new();
    out.retain(|b| seen.insert(b.key()));
    Ok(out)
}

/// How much a package is patched across the catalog's Morphe bundles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageSummary {
    /// Bundles (sources) with patches for the package.
    pub bundles: u32,
    /// Distinct patch names for the package.
    pub patches: u32,
}

fn graphql(base: &str, query: &str, variables: serde_json::Value) -> Result<serde_json::Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build()
        .into();
    let body = serde_json::json!({ "query": query, "variables": variables });
    let mut resp = agent
        .post(&format!("{}/hasura/v1/graphql", base.trim_end_matches('/')))
        .header("User-Agent", "Yamako")
        .send_json(&body)
        .context("bundle catalog")?;
    let mut v: serde_json::Value = resp.body_mut().with_config().limit(32 << 20).read_json().context("bundle catalog response")?;
    if let Some(e) = v.get("errors") {
        bail!("bundle catalog: {e}");
    }
    Ok(v["data"].take())
}

const LATEST_MORPHE: &str = r#"{ patch: { bundle: { is_latest: { _eq: true }, bundle_type: { _ilike: "morphe%" } } } }"#;

/// Packages any current Morphe bundle in the catalog has patches for.
pub fn patched_packages(catalogs: &[BundleCatalog]) -> Result<std::collections::HashSet<String>> {
    let q = format!("{{ package(distinct_on: name, where: {{ patch_packages: {LATEST_MORPHE} }}) {{ name }} }}");
    let mut all = std::collections::HashSet::new();
    let (mut ok, mut first_err) = (false, None);
    for c in catalogs.iter().filter(|c| c.enabled) {
        let r = match c.kind {
            CatalogKind::Registry => match graphql(&c.url, &q, serde_json::json!({})) {
                Ok(data) => {
                    all.extend(data["package"].as_array().into_iter().flatten().filter_map(|p| p["name"].as_str().map(str::to_string)));
                    Ok(())
                }
                Err(e) => rest::apps(&c.url).map(|apps| all.extend(apps.into_keys())).map_err(|re| e.context(format!("REST too: {re:#}"))),
            },
            CatalogKind::SiteJson => site::catalog(&c.url).map(|cat| {
                all.extend(cat.bundles.iter().flat_map(|b| b.target_apps.iter().cloned()));
            }),
        };
        match r {
            Ok(()) => ok = true,
            Err(e) => {
                log::warn!("{}: {e:#}", c.name);
                first_err.get_or_insert(e);
            }
        }
    }
    if let (false, Some(e)) = (ok, first_err) {
        return Err(e);
    }
    Ok(all)
}

/// Bundle and patch counts for `packages` (ask only for patched ones; see
/// `patched_packages`).
pub fn summaries(packages: &[String], catalogs: &[BundleCatalog]) -> Result<BTreeMap<String, PackageSummary>> {
    use std::collections::{BTreeSet, HashMap};
    if packages.is_empty() {
        return Ok(BTreeMap::new());
    }
    // Per package: bundle keys (owner/repo) and patch names.
    let mut acc: HashMap<String, (BTreeSet<String>, BTreeSet<String>)> = HashMap::new();
    let q = format!(
        "query($names: [String!]!) {{ package(where: {{ name: {{ _in: $names }} }}) {{ name patch_packages(where: {LATEST_MORPHE}) {{ patch {{ name bundle {{ source {{ url }} }} }} }} }} }}"
    );
    let (mut ok, mut first_err) = (false, None);
    let mut counted: HashMap<String, (u32, u32)> = HashMap::new();
    for c in catalogs.iter().filter(|c| c.enabled) {
        let r = match c.kind {
            CatalogKind::Registry => match graphql(&c.url, &q, serde_json::json!({ "names": packages })) {
                Err(e) => rest::apps(&c.url)
                    .map(|apps| {
                        for pkg in packages {
                            if let Some(&(bundles, patches)) = apps.get(pkg) {
                                counted.entry(pkg.clone()).and_modify(|c: &mut (u32, u32)| *c = (c.0.max(bundles), c.1.max(patches))).or_insert((bundles, patches));
                            }
                        }
                    })
                    .map_err(|re| e.context(format!("REST too: {re:#}"))),
                Ok(data) => {
                for p in data["package"].as_array().into_iter().flatten() {
                    let Some(name) = p["name"].as_str() else { continue };
                    let e = acc.entry(name.to_string()).or_default();
                    for pp in p["patch_packages"].as_array().into_iter().flatten() {
                        if let Some(url) = pp["patch"]["bundle"]["source"]["url"].as_str() {
                            e.0.insert(source_key(url));
                        }
                        if let Some(n) = pp["patch"]["name"].as_str() {
                            e.1.insert(n.to_string());
                        }
                    }
                }
                Ok(())
                }
            },
            CatalogKind::SiteJson => site::catalog(&c.url).map(|cat| {
                for pkg in packages {
                    for b in cat.bundles.iter().filter(|b| b.target_apps.contains(pkg)) {
                        let names: Vec<String> = cat.patches_for(b, pkg).into_iter().map(|p| p.name).collect();
                        if names.is_empty() {
                            continue;
                        }
                        let e = acc.entry(pkg.clone()).or_default();
                        e.0.insert(b.repo.to_lowercase());
                        e.1.extend(names);
                    }
                }
            }),
        };
        match r {
            Ok(()) => ok = true,
            Err(e) => {
                log::warn!("{}: {e:#}", c.name);
                first_err.get_or_insert(e);
            }
        }
    }
    if let (false, Some(e)) = (ok, first_err) {
        return Err(e);
    }
    let mut out: BTreeMap<String, PackageSummary> = acc
        .into_iter()
        .filter(|(_, (s, _))| !s.is_empty())
        .map(|(k, (s, n))| (k, PackageSummary { bundles: s.len() as u32, patches: n.len() as u32 }))
        .collect();
    // Count-only registries sum patches over bundles (not distinct names):
    // use them only for apps no other catalog knows.
    for (pkg, (bundles, patches)) in counted {
        out.entry(pkg).or_insert(PackageSummary { bundles, patches });
    }
    Ok(out)
}

/// Check that `input` is a bundle catalog Yamako can read, and describe it.
/// Accepts a registry API base (brosssh/Jman style), a catalog.json URL, or a
/// site serving `/data/catalog.json`.
pub fn probe(input: &str) -> Result<BundleCatalog> {
    let mut url = input.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        bail!("Enter the catalog's address");
    }
    if !url.contains("://") {
        url = format!("https://{url}");
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("Use an http(s) address");
    }
    let host = url.split("://").nth(1).unwrap_or_default().split('/').next().unwrap_or_default().to_string();
    let catalog = |url: String, kind| BundleCatalog { name: host.clone(), url, kind, enabled: true, builtin: false };

    let site_ok = |u: &str| -> Result<()> {
        let cat = site::fetch(u)?;
        let morphe = cat.bundles.iter().any(|b| !b.target_apps.is_empty() && !b.repo.is_empty());
        if !morphe {
            bail!("the catalog lists no Morphe bundles");
        }
        Ok(())
    };
    if url.ends_with(".json") {
        return match site_ok(&url) {
            Ok(()) => Ok(catalog(url, CatalogKind::SiteJson)),
            Err(e) => Err(e.context("not a compatible catalog.json (needs \"bundles\" with \"repo\", \"targetApps\" and \"patches\")")),
        };
    }
    let q = r#"{ bundle(where: { bundle_type: { _ilike: "morphe%" }, is_latest: { _eq: true } }, limit: 1) { version source { url } } }"#;
    match graphql(&url, q, serde_json::json!({})) {
        Ok(data) if data["bundle"].as_array().is_some_and(|b| !b.is_empty()) => return Ok(catalog(url, CatalogKind::Registry)),
        Ok(_) => bail!("{host} answers like a bundle registry but has no Morphe bundles"),
        Err(e) => log::info!("probe {url} as registry: {e:#}"),
    }
    let json = format!("{url}/data/catalog.json");
    if site_ok(&json).is_ok() {
        return Ok(catalog(json, CatalogKind::SiteJson));
    }
    bail!(
        "No compatible bundle catalog at {url}. Yamako reads registry APIs like revanced-external-bundles (…/hasura/v1/graphql) and catalog.json files like morphe-patches.software's."
    )
}

/// `owner/repo` (lowercase) of a GitHub source URL; other URLs as they are.
fn source_key(url: &str) -> String {
    let url = url.trim_end_matches('/').trim_end_matches(".git");
    match url.strip_prefix("https://github.com/") {
        Some(path) => path.to_lowercase(),
        None => url.to_lowercase(),
    }
}

/// REST side of a registry (Jman's Patch Bundle Registry).
mod rest {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    fn get(url: &str) -> Result<serde_json::Value> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        agent
            .get(url)
            .header("User-Agent", "Yamako")
            .call()
            .with_context(|| format!("GET {url}"))?
            .body_mut()
            .with_config()
            .limit(16 << 20)
            .read_json()
            .context("registry response")
    }

    /// Pages of `{data,total}` (100 per page, up to `max` pages).
    fn pages(url: &str, max: usize) -> Result<Vec<serde_json::Value>> {
        let mut rows = Vec::new();
        for page in 0..max {
            let sep = if url.contains('?') { '&' } else { '?' };
            let v = get(&format!("{url}{sep}limit=100&offset={}", page * 100))?;
            if let Some(e) = v["error"].as_str() {
                bail!("{e}");
            }
            let data = v["data"].as_array().cloned().unwrap_or_default();
            let n = data.len();
            rows.extend(data);
            let total = v["total"].as_u64().unwrap_or(0) as usize;
            if n == 0 || rows.len() >= total {
                break;
            }
        }
        Ok(rows)
    }

    pub fn for_package(base: &str, package: &str) -> Result<Vec<CommunityBundle>> {
        let base = base.trim_end_matches('/');
        let rows = pages(&format!("{base}/apps/{package}/bundles?ecosystem=morphe&release=latest"), 5)?;
        let mut out = Vec::new();
        for b in rows {
            let src = &b["source"];
            let meta = &src["source_metadatum"];
            let url = src["url"].as_str().unwrap_or_default().trim_end_matches('/').to_string();
            if url.is_empty() || meta["is_repo_archived"].as_bool() == Some(true) {
                continue;
            }
            let mut path = url.rsplit('/');
            let repo_fallback = path.next().unwrap_or_default().to_string();
            let owner_fallback = path.next().unwrap_or_default().to_string();
            let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
            let compat = &b["app_compatibility"];
            out.push(CommunityBundle {
                owner: text(&meta["owner_name"]).unwrap_or(owner_fallback),
                repo: text(&meta["repo_name"]).unwrap_or(repo_fallback),
                avatar_url: text(&meta["owner_avatar_url"]).or_else(|| text(&b["owner_avatar_url"])),
                pushed_at: text(&meta["repo_pushed_at"]),
                repo_description: text(&meta["repo_description"]),
                stars: meta["repo_stars"].as_u64().unwrap_or(0) as u32,
                source_url: url,
                version: text(&b["version"]).unwrap_or_default(),
                prerelease: b["is_prerelease"].as_bool().unwrap_or(false),
                released_at: text(&b["created_at"]),
                download_url: text(&b["download_url"]).unwrap_or_default(),
                total_patches: b["patch_count"].as_u64().unwrap_or(0) as u32,
                patches: Vec::new(),
                registry: Some(base.to_string()),
                app_patch_count: compat["patch_count"].as_u64().unwrap_or(0) as u32,
                app_versions: compat["versions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
                unrestricted: compat["unrestricted"].as_bool().unwrap_or(false),
            });
        }
        let mut seen = std::collections::HashSet::new();
        out.sort_by(|a, b| b.stars.cmp(&a.stars));
        out.retain(|b| seen.insert(b.key()));
        Ok(out)
    }

    /// Every app with Morphe patches: package -> (bundles, patches). Cached
    /// for six hours; it takes a couple of dozen pages.
    pub fn apps(base: &str) -> Result<HashMap<String, (u32, u32)>> {
        static CACHE: Mutex<Vec<(String, Instant, HashMap<String, (u32, u32)>)>> = Mutex::new(Vec::new());
        let base = base.trim_end_matches('/');
        if let Some((_, at, apps)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(u, _, _)| u == base) {
            if at.elapsed() < Duration::from_secs(6 * 3600) {
                return Ok(apps.clone());
            }
        }
        let rows = pages(&format!("{base}/apps?ecosystem=morphe&release=latest"), 60)?;
        let apps: HashMap<String, (u32, u32)> = rows
            .iter()
            .filter_map(|a| {
                let name = a["package_name"].as_str()?.to_string();
                Some((name, (a["source_count"].as_u64().unwrap_or(0) as u32, a["patch_count"].as_u64().unwrap_or(0) as u32)))
            })
            .collect();
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|(u, _, _)| u != base);
        cache.push((base.to_string(), Instant::now(), apps.clone()));
        Ok(apps)
    }
}

/// morphe-patches.software's catalog.json.
mod site {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Deserialize)]
    pub struct Catalog {
        pub bundles: Vec<Bundle>,
        #[serde(default)]
        compatibilities: Vec<serde_json::Value>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Bundle {
        source: String,
        /// `owner/repo`.
        pub repo: String,
        #[serde(default)]
        author: String,
        #[serde(default)]
        patches: Vec<Patch>,
        #[serde(default)]
        patch_count: u32,
        #[serde(default)]
        pub target_apps: Vec<String>,
        #[serde(default)]
        app_updates: BTreeMap<String, u64>,
        #[serde(default)]
        updated_at: Option<u64>,
        #[serde(default)]
        stars: u32,
        #[serde(default)]
        avatar_url: Option<String>,
        #[serde(default)]
        repo_description: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Patch {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        compatible_packages_key: Option<usize>,
        #[serde(default)]
        compatibility_key: Option<usize>,
    }

    /// The catalog at `url`, downloaded at most once an hour per process.
    pub fn catalog(url: &str) -> Result<Arc<Catalog>> {
        static CACHE: Mutex<Vec<(String, Instant, Arc<Catalog>)>> = Mutex::new(Vec::new());
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, at, cat)) = cache.iter().find(|(u, _, _)| u == url) {
            if at.elapsed() < Duration::from_secs(3600) {
                return Ok(cat.clone());
            }
        }
        let cat = Arc::new(fetch(url)?);
        cache.retain(|(u, _, _)| u != url);
        cache.push((url.to_string(), Instant::now(), cat.clone()));
        Ok(cat)
    }

    pub fn fetch(url: &str) -> Result<Catalog> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into();
        let cat: Catalog = agent
            .get(url)
            .header("User-Agent", "Yamako")
            .call()
            .context("site bundle catalog")?
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_json()
            .context("site bundle catalog response")?;
        Ok(cat)
    }

    impl Catalog {
        /// Tested versions of `package` in compatibility entry `key`
        /// (Some(empty) = any version), None when it doesn't target it.
        fn versions(&self, key: usize, package: &str) -> Option<Vec<String>> {
            let entry = self.compatibilities.get(key)?;
            let versions: Vec<String> = if let Some(list) = entry.as_array() {
                let app = list.iter().find(|a| a["packageName"].as_str() == Some(package))?;
                app["targets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t["version"].as_str().or_else(|| t.as_str()).map(str::to_string))
                    .collect()
            } else {
                let v = entry.as_object()?.get(package)?;
                v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
            };
            Some(versions)
        }

        pub fn patches_for(&self, b: &Bundle, package: &str) -> Vec<CatalogPatch> {
            let mut out: Vec<CatalogPatch> = b
                .patches
                .iter()
                .filter_map(|p| {
                    let key = p.compatible_packages_key.or(p.compatibility_key)?;
                    let mut versions = self.versions(key, package)?;
                    versions.sort();
                    versions.dedup();
                    Some(CatalogPatch { name: p.name.clone(), description: p.description.clone(), versions })
                })
                .collect();
            out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            out.dedup_by(|a, b| a.name == b.name);
            out
        }
    }

    /// Add the site's bundles for `package` that `out` (from brosssh) lacks;
    /// refresh star counts of the ones it has.
    pub fn merge(cat: &Catalog, package: &str, out: &mut Vec<CommunityBundle>) {
        for b in cat.bundles.iter().filter(|b| b.target_apps.iter().any(|a| a == package)) {
            let key = b.repo.to_lowercase();
            if let Some(known) = out.iter_mut().find(|c| c.key() == key || source_key(&c.source_url) == key) {
                known.stars = known.stars.max(b.stars);
                if known.patches.is_empty() {
                    known.patches = cat.patches_for(b, package);
                }
                continue;
            }
            // Only GitHub sources can be added without a brosssh release URL.
            if b.source != "github" {
                continue;
            }
            let patches = cat.patches_for(b, package);
            if patches.is_empty() {
                continue;
            }
            let (owner, repo) = b.repo.split_once('/').unwrap_or((b.author.as_str(), b.repo.as_str()));
            let released = b.app_updates.get(package).copied().or(b.updated_at);
            out.push(CommunityBundle {
                source_url: format!("https://github.com/{}", b.repo),
                owner: owner.to_string(),
                repo: repo.to_string(),
                avatar_url: b.avatar_url.clone(),
                repo_description: b.repo_description.clone(),
                stars: b.stars,
                version: String::new(),
                prerelease: false,
                released_at: released.map(iso_from_millis),
                download_url: String::new(),
                total_patches: b.patch_count,
                patches,
                pushed_at: None,
                registry: None,
                app_patch_count: 0,
                app_versions: Vec::new(),
                unrestricted: false,
            });
        }
    }

    /// Unix milliseconds as `YYYY-MM-DDTHH:MM:SS` (UTC).
    fn iso_from_millis(ms: u64) -> String {
        let secs = (ms / 1000) as i64;
        let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
        // Civil-from-days (Howard Hinnant).
        let z = days + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn millis_to_iso() {
            assert_eq!(super::iso_from_millis(1796568318000), "2026-12-06T14:45:18");
            assert_eq!(super::iso_from_millis(0), "1970-01-01T00:00:00");
        }
    }
}
