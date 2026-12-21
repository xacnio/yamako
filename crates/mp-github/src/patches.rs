//! Patch bundle sources: where the newest `.mpp` lives, and what its patches
//! are compatible with (from `patches-list.json`), without loading the bundle.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::GitHub;

/// `patches-bundle.json` published at the root of a Morphe patches repo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleInfo {
    pub version: String,
    pub download_url: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Base64 ed25519 key the bundle's `MorpheSig1` zip comment is signed with.
    #[serde(default)]
    pub public_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub version: Option<String>,
    #[serde(default)]
    pub version_codes: Option<Vec<u64>>,
    #[serde(default)]
    pub is_experimental: bool,
    #[serde(default)]
    pub min_sdk: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatiblePackage {
    pub package_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub apk_file_type: Option<String>,
    #[serde(default)]
    pub app_icon_color: Option<String>,
    /// Allowed signing cert sha256s of the original app.
    #[serde(default)]
    pub signatures: Option<Vec<String>>,
    #[serde(default)]
    pub targets: Option<Vec<Target>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchOption {
    pub key: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub values: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawPatch")]
pub struct PatchMeta {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub category: Option<String>,
    /// `None` = universal patch (any app).
    #[serde(default)]
    pub compatible_packages: Option<Vec<CompatiblePackage>>,
    #[serde(default)]
    pub options: Vec<PatchOption>,
}

/// A patch entry as bundles write it, ReVanced-style lists included.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPatch {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, alias = "use")]
    default: bool,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    compatible_packages: Option<serde_json::Value>,
    #[serde(default)]
    compatibility: Option<serde_json::Value>,
    #[serde(default)]
    options: Vec<PatchOption>,
}

impl From<RawPatch> for PatchMeta {
    fn from(r: RawPatch) -> Self {
        let compat = match (&r.compatibility, &r.compatible_packages) {
            (Some(v @ serde_json::Value::Array(_)), _) => Some(v),
            (_, Some(v)) if !v.is_null() => Some(v),
            _ => None,
        };
        PatchMeta {
            name: r.name,
            description: r.description,
            default: r.default,
            category: r.category,
            compatible_packages: compat.map(compat_list),
            options: r.options,
        }
    }
}

fn compat_list(v: &serde_json::Value) -> Vec<CompatiblePackage> {
    use serde_json::Value;
    let str_of = |v: &Value| v.as_str().map(str::to_string);
    match v {
        Value::Array(items) => items
            .iter()
            .filter_map(|c| {
                Some(CompatiblePackage {
                    package_name: str_of(&c["packageName"])?,
                    name: str_of(&c["name"]),
                    apk_file_type: str_of(&c["apkFileType"]),
                    app_icon_color: match &c["appIconColor"] {
                        Value::Number(n) => n.as_u64().map(|n| format!("#{:06X}", n & 0xFF_FFFF)),
                        other => str_of(other),
                    },
                    signatures: c["signatures"].as_array().map(|a| a.iter().filter_map(str_of).collect()),
                    targets: c["targets"].as_array().map(|ts| {
                        ts.iter()
                            .map(|t| Target {
                                version: str_of(&t["version"]),
                                version_codes: match &t["versionCodes"] {
                                    Value::Array(a) => Some(a.iter().filter_map(Value::as_u64).collect()),
                                    Value::Object(m) => {
                                        let mut codes: Vec<u64> = m.values().filter_map(Value::as_u64).collect();
                                        codes.sort_unstable();
                                        codes.dedup();
                                        Some(codes)
                                    }
                                    _ => None,
                                },
                                is_experimental: t["isExperimental"].as_bool().or(t["experimental"].as_bool()).unwrap_or(false),
                                min_sdk: t["minSdk"].as_u64().map(|n| n as u32),
                            })
                            .collect()
                    }),
                })
            })
            .collect(),
        // ReVanced: {package: [versions] | null}.
        Value::Object(map) => map
            .iter()
            .map(|(pkg, versions)| CompatiblePackage {
                package_name: pkg.clone(),
                name: None,
                apk_file_type: None,
                app_icon_color: None,
                signatures: None,
                targets: versions.as_array().map(|vs| {
                    vs.iter()
                        .filter_map(str_of)
                        .map(|v| Target { version: Some(v), version_codes: None, is_experimental: false, min_sdk: None })
                        .collect()
                }),
            })
            .collect(),
        _ => vec![],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchList {
    pub version: String,
    pub patches: Vec<PatchMeta>,
}

/// One version a bundle supports for a package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportedVersion {
    pub version: String,
    pub version_codes: Vec<u64>,
    pub experimental: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSupport {
    pub package: String,
    pub name: String,
    pub icon_color: Option<String>,
    pub patch_count: usize,
    /// Newest first. Empty = any version.
    pub versions: Vec<SupportedVersion>,
}

impl PatchList {
    /// Apps this bundle has dedicated patches for, with supported versions.
    pub fn apps(&self) -> Vec<AppSupport> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, AppSupport> = BTreeMap::new();
        for p in &self.patches {
            for c in p.compatible_packages.iter().flatten() {
                let e = map.entry(c.package_name.clone()).or_insert_with(|| AppSupport {
                    package: c.package_name.clone(),
                    name: c.name.clone().unwrap_or_else(|| c.package_name.clone()),
                    icon_color: c.app_icon_color.clone(),
                    patch_count: 0,
                    versions: Vec::new(),
                });
                e.patch_count += 1;
                for t in c.targets.iter().flatten() {
                    let Some(v) = &t.version else { continue };
                    match e.versions.iter_mut().find(|x| &x.version == v) {
                        // A version is only "experimental" if every patch says so.
                        Some(x) => x.experimental &= t.is_experimental,
                        None => e.versions.push(SupportedVersion {
                            version: v.clone(),
                            version_codes: t.version_codes.clone().unwrap_or_default(),
                            experimental: t.is_experimental,
                        }),
                    }
                }
            }
        }
        let mut apps: Vec<_> = map.into_values().collect();
        for a in &mut apps {
            a.versions.sort_by(|x, y| {
                mp_core::version::Version::parse(&y.version).cmp(&mp_core::version::Version::parse(&x.version))
            });
        }
        apps.sort_by(|a, b| b.patch_count.cmp(&a.patch_count));
        apps
    }

    pub fn compatibility(&self, package: &str) -> mp_core::updates::Compatibility {
        let versions = self
            .apps()
            .into_iter()
            .find(|a| a.package == package)
            .map(|a| a.versions.into_iter().map(|v| v.version).collect::<Vec<_>>())
            .filter(|v| !v.is_empty());
        mp_core::updates::Compatibility { package: package.to_string(), versions }
    }

    /// Patches that apply to `package` (dedicated + universal).
    pub fn for_package<'a>(&'a self, package: &'a str) -> impl Iterator<Item = &'a PatchMeta> {
        self.patches.iter().filter(move |p| match &p.compatible_packages {
            None => true,
            Some(cs) => cs.iter().any(|c| c.package_name == package),
        })
    }

    /// The tested version whose patch set fits `version`: `version` itself
    /// when a patch lists it, else the newest tested version below it, else
    /// the oldest one above it. `None` when no patch is version-specific.
    ///
    /// Bundles can ship separate patch sets per app generation (piko: "old"
    /// X patches for 12.19, "NewX" patches for 12.45+); a set applied to the
    /// other generation fails.
    pub fn anchor_version(&self, package: &str, version: &str) -> Option<String> {
        use mp_core::version::Version;
        let tested: Vec<&str> = self.for_package(package).filter_map(|p| p.tested_versions(package)).flatten().collect();
        let v = Version::parse(version);
        let exact = tested.iter().find(|t| Version::parse(t).cmp(&v).is_eq());
        exact
            .or_else(|| tested.iter().filter(|t| Version::parse(t) < v).max_by_key(|t| Version::parse(t)))
            .or_else(|| tested.iter().min_by_key(|t| Version::parse(t)))
            .map(|t| t.to_string())
    }

    /// Patches for `package` that fit app `version` (see `anchor_version`);
    /// all of them when the version is unknown. One patch per name.
    pub fn for_version<'a>(&'a self, package: &'a str, version: Option<&str>) -> Vec<&'a PatchMeta> {
        let anchor = version.and_then(|v| self.anchor_version(package, v));
        let mut out: Vec<&PatchMeta> = Vec::new();
        for p in self.for_package(package) {
            if !p.fits(package, anchor.as_deref()) || out.iter().any(|q| q.name == p.name) {
                continue;
            }
            out.push(p);
        }
        out
    }
}

impl PatchMeta {
    /// Versions of `package` this patch lists; `None` = any version.
    pub fn tested_versions(&self, package: &str) -> Option<Vec<&str>> {
        let mut out = Vec::new();
        for c in self.compatible_packages.as_ref()?.iter().filter(|c| c.package_name == package) {
            let targets = c.targets.as_deref().unwrap_or_default();
            if targets.is_empty() {
                return None;
            }
            for t in targets {
                out.push(t.version.as_deref()?);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether this patch belongs to the set built for `anchor` (a version
    /// from `PatchList::anchor_version`).
    pub fn fits(&self, package: &str, anchor: Option<&str>) -> bool {
        use mp_core::version::Version;
        match (anchor, self.tested_versions(package)) {
            (Some(a), Some(vs)) => vs.iter().any(|v| Version::parse(v).cmp(&Version::parse(a)).is_eq()),
            _ => true,
        }
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[test]
    fn reads_revanced_style_lists() {
        let l: PatchList = serde_json::from_str(
            r##"{"version":"1","patches":[
                {"name":"A","use":true,"compatiblePackages":{"t":["1.0"]},
                 "compatibility":[{"packageName":"t","name":"T","appIconColor":16657493,
                   "targets":[{"version":"1.0","experimental":true,"versionCodes":{"ARM64_V8A":5,"X86":5}}]}]},
                {"name":"B","compatiblePackages":{"u":null}},
                {"name":"C","compatiblePackages":null}]}"##,
        )
        .unwrap();
        let a = &l.patches[0];
        assert!(a.default);
        let c = &a.compatible_packages.as_ref().unwrap()[0];
        assert_eq!((c.name.as_deref(), c.app_icon_color.as_deref()), (Some("T"), Some("#FE2C55")));
        let t = &c.targets.as_ref().unwrap()[0];
        assert_eq!((t.version_codes.clone(), t.is_experimental), (Some(vec![5]), true));
        assert_eq!(l.patches[1].compatible_packages.as_ref().unwrap()[0].package_name, "u");
        assert!(l.patches[2].compatible_packages.is_none());
        // What we save reads back the same.
        let again: PatchList = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(again, l);
    }

    fn x() -> PatchList {
        let t = |v: &[&str]| -> String {
            let ts: Vec<String> = v.iter().map(|v| format!(r#"{{"version":"{v}"}}"#)).collect();
            format!(r#"[{{"packageName":"x","targets":[{}]}}]"#, ts.join(","))
        };
        let old = t(&["12.19.1-release.0"]);
        let new = t(&["12.45.1-prod.01", "12.48.1-prod.01"]);
        serde_json::from_str(&format!(
            r#"{{"version":"1","patches":[
                {{"name":"Old","default":true,"compatiblePackages":{old}}},
                {{"name":"Updates","default":true,"compatiblePackages":{old}}},
                {{"name":"NewX: A","default":true,"compatiblePackages":{new}}},
                {{"name":"Updates","default":true,"compatiblePackages":{new}}},
                {{"name":"Any","default":true,"compatiblePackages":null}}]}}"#
        ))
        .unwrap()
    }

    fn names(l: &PatchList, v: Option<&str>) -> Vec<String> {
        l.for_version("x", v).iter().map(|p| format!("{}@{:?}", p.name, p.tested_versions("x").map(|v| v[0].to_string()))).collect()
    }

    #[test]
    fn picks_the_patch_set_of_the_version() {
        let l = x();
        assert_eq!(l.anchor_version("x", "12.50.0-prod.01").as_deref(), Some("12.48.1-prod.01"));
        assert_eq!(l.anchor_version("x", "12.19.1-release.0").as_deref(), Some("12.19.1-release.0"));
        assert_eq!(l.anchor_version("x", "12.30.0").as_deref(), Some("12.19.1-release.0"));
        assert_eq!(l.anchor_version("x", "11.0").as_deref(), Some("12.19.1-release.0"));
        let new = names(&l, Some("12.50.0-prod.01"));
        assert_eq!(new, ["NewX: A@Some(\"12.45.1-prod.01\")", "Updates@Some(\"12.45.1-prod.01\")", "Any@None"]);
        let old = names(&l, Some("12.19.1-release.0"));
        assert_eq!(old, ["Old@Some(\"12.19.1-release.0\")", "Updates@Some(\"12.19.1-release.0\")", "Any@None"]);
        assert_eq!(names(&l, None).len(), 4);
    }
}

/// Where a patch source lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// A GitHub repo publishing `patches-bundle.json` or `.mpp` releases.
    GitHub { owner: String, repo: String },
    /// A `patches-bundle.json`-style JSON URL, or a direct `.mpp` URL.
    Url(String),
}

impl SourceKind {
    /// Parse what a user typed: `owner/repo`, a github.com repo URL, a JSON
    /// URL or a direct `.mpp` link.
    pub fn parse(input: &str) -> Option<SourceKind> {
        let t = input.trim();
        let is_url = t.starts_with("https://") || t.starts_with("http://");
        if is_url {
            let rest = t.split_once("://").map(|x| x.1).unwrap_or(t);
            let path = rest.split(['?', '#']).next().unwrap_or(rest);
            let file_like = path.ends_with(".json") || path.ends_with(".mpp");
            if let Some(gh) = rest.strip_prefix("github.com/").or_else(|| rest.strip_prefix("www.github.com/")) {
                if !file_like && !gh.contains("/releases/download/") {
                    let (owner, repo) = crate::parse_repo(gh)?;
                    return Some(SourceKind::GitHub { owner, repo });
                }
            }
            return Some(SourceKind::Url(t.to_string()));
        }
        // Bare "owner/repo" (exactly two parts).
        let parts: Vec<&str> = t.trim_end_matches('/').split('/').collect();
        if parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && !p.contains(' ')) {
            return Some(SourceKind::GitHub { owner: parts[0].to_string(), repo: parts[1].trim_end_matches(".git").to_string() });
        }
        None
    }

    /// Stable id stored in settings (`owner/repo` or the URL).
    pub fn id(&self) -> String {
        match self {
            SourceKind::GitHub { owner, repo } => format!("{owner}/{repo}"),
            SourceKind::Url(u) => u.clone(),
        }
    }

    /// A short display name.
    pub fn default_name(&self) -> String {
        match self {
            SourceKind::GitHub { owner, repo } => {
                if repo.eq_ignore_ascii_case("morphe-patches") {
                    owner.clone()
                } else {
                    repo.clone()
                }
            }
            SourceKind::Url(u) => {
                let rest = u.split("://").nth(1).unwrap_or(u);
                let parts: Vec<&str> = rest.split('/').collect();
                let host = parts.first().copied().unwrap_or(rest);
                // raw.githubusercontent.com/<owner>/<repo>/… and github.com/<owner>/<repo>/releases/…
                if (host.ends_with("githubusercontent.com") || host.ends_with("github.com")) && parts.len() > 2 {
                    parts[2].to_string()
                } else {
                    host.to_string()
                }
            }
        }
    }
}

/// "patches-1.2.3.mpp" -> "1.2.3".
fn version_from_file(url: &str) -> Option<String> {
    let name = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let stem = name.strip_suffix(".mpp")?;
    let start = stem.find(|c: char| c.is_ascii_digit())?;
    let v = stem[start..].trim_start_matches(['v', 'V']);
    (!v.is_empty()).then(|| v.to_string())
}

fn branch(dev: bool) -> &'static str {
    if dev {
        "dev"
    } else {
        "main"
    }
}

fn minute_buster() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 60)
        .unwrap_or(0)
}

impl GitHub {
    /// Newest bundle of a patches repo. Uses the repo's `patches-bundle.json`
    /// (what Morphe Manager uses), falling back to the newest release that
    /// carries a `.mpp` asset for repos that don't publish that file.
    pub fn bundle_info(&self, owner: &str, repo: &str, dev: bool) -> Result<BundleInfo> {
        let url = format!(
            "https://raw.githubusercontent.com/{owner}/{repo}/{}/patches-bundle.json?t={}",
            branch(dev),
            minute_buster()
        );
        match self.fetch_string(&url).and_then(|s| Ok(serde_json::from_str::<BundleInfo>(&s)?)) {
            Ok(info) => return Ok(info),
            Err(e) => log::info!("{owner}/{repo}: no patches-bundle.json ({e:#}); using releases"),
        }
        let rel = self.latest(owner, repo, dev)?;
        let asset = rel
            .asset_with_suffix(&[".mpp", ".rvp"])
            .with_context(|| format!("{owner}/{repo} {} has no patch bundle asset", rel.tag_name))?;
        Ok(BundleInfo {
            version: rel.version().to_string(),
            download_url: asset.browser_download_url.clone(),
            created_at: rel.published_at.clone(),
            description: rel.body.clone(),
            public_key: None,
        })
    }

    /// Newest bundle behind a URL source.
    pub fn bundle_info_url(&self, url: &str) -> Result<BundleInfo> {
        let path = url.split(['?', '#']).next().unwrap_or(url);
        if path.ends_with(".mpp") {
            return Ok(BundleInfo {
                version: version_from_file(url).unwrap_or_else(|| "1.0.0".into()),
                download_url: url.to_string(),
                created_at: None,
                description: None,
                public_key: None,
            });
        }
        let text = self.fetch_string(url)?;
        serde_json::from_str::<BundleInfo>(&text)
            .context("not a patch bundle JSON (expected version + download_url)")
    }

    /// `patches-list.json` for a bundle version (falls back to the branch head).
    pub fn patch_list(&self, owner: &str, repo: &str, version: &str, dev: bool) -> Result<PatchList> {
        let tagged = format!("https://raw.githubusercontent.com/{owner}/{repo}/v{version}/patches-list.json");
        let text = match self.fetch_string(&tagged) {
            Ok(t) => t,
            Err(_) => self.fetch_string(&format!(
                "https://raw.githubusercontent.com/{owner}/{repo}/{}/patches-list.json?t={}",
                branch(dev),
                minute_buster()
            ))?,
        };
        Ok(serde_json::from_str(&text).context("parse patches-list.json")?)
    }

    /// Download a bundle file (no GitHub digest available from a raw URL;
    /// the Morphe signature is verified by the patcher bridge on device).
    pub fn download_url(&self, url: &str, dest: &std::path::Path, progress: impl FnMut(u64, u64)) -> Result<()> {
        let asset = crate::Asset {
            name: dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            size: 0,
            browser_download_url: url.to_string(),
            digest: None,
            content_type: None,
            url: None,
        };
        self.download(&asset, dest, progress)
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn parses_sources() {
        let gh = |o: &str, r: &str| Some(SourceKind::GitHub { owner: o.into(), repo: r.into() });
        assert_eq!(SourceKind::parse("MorpheApp/morphe-patches"), gh("MorpheApp", "morphe-patches"));
        assert_eq!(SourceKind::parse("https://github.com/foo/bar"), gh("foo", "bar"));
        assert_eq!(SourceKind::parse("https://github.com/foo/bar/releases"), gh("foo", "bar"));
        assert!(matches!(SourceKind::parse("https://example.com/bundle.json"), Some(SourceKind::Url(_))));
        assert!(matches!(
            SourceKind::parse("https://github.com/foo/bar/releases/download/v1/patches-1.0.mpp"),
            Some(SourceKind::Url(_))
        ));
        assert_eq!(SourceKind::parse("nope"), None);
        let raw = SourceKind::parse("https://raw.githubusercontent.com/o/cool-patches/main/patches-bundle.json").unwrap();
        assert_eq!(raw.default_name(), "cool-patches");
        assert_eq!(version_from_file("https://x/y/patches-2.5.0.mpp").as_deref(), Some("2.5.0"));
    }
}
