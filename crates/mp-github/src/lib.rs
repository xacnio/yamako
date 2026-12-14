//! Minimal GitHub Releases client.
//!
//! Used for two things:
//! - checking for Yamako's own updates (self-update),
//! - checking for and downloading new patch bundles.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod catalog;
pub mod patches;

const API: &str = "https://api.github.com";
const USER_AGENT: &str = concat!("Yamako/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    /// `sha256:<hex>`; GitHub fills this for assets uploaded since mid-2025.
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// API URL; downloads private files with a token.
    #[serde(default)]
    pub url: Option<String>,
}

impl Release {
    /// The version without a leading `v`.
    pub fn version(&self) -> &str {
        self.tag_name.trim_start_matches(['v', 'V'])
    }

    /// First asset whose name ends with one of the given suffixes.
    pub fn asset_with_suffix(&self, suffixes: &[&str]) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| suffixes.iter().any(|s| a.name.to_ascii_lowercase().ends_with(s)))
    }
}

impl Asset {
    pub fn sha256(&self) -> Option<&str> {
        self.digest.as_deref().and_then(|d| d.strip_prefix("sha256:"))
    }
}

#[derive(Clone)]
pub struct GitHub {
    agent: ureq::Agent,
    /// For API calls: answers with any status, to read the rate limit.
    api: ureq::Agent,
    token: Option<String>,
}

/// Where API answers are kept with their ETag. Asking again with the ETag
/// gets "304 Not Modified" when nothing changed, which GitHub doesn't count
/// against the rate limit.
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Unix time until which the API refuses us (rate limit), 0 when it doesn't.
static LIMITED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Keep API answers in `dir` (call once at start).
pub fn set_cache_dir(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = CACHE_DIR.set(dir);
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Serialize, Deserialize)]
struct Cached {
    etag: String,
    body: String,
}

fn cache_file(url: &str, token: bool) -> Option<PathBuf> {
    let dir = CACHE_DIR.get()?;
    let hash = hex::encode(&Sha256::digest(format!("{token}|{url}").as_bytes())[..12]);
    Some(dir.join(format!("{hash}.json")))
}

/// The error for a refused request, with when it works again.
fn limit_error(until: u64) -> anyhow::Error {
    let mins = until.saturating_sub(unix_now()).div_ceil(60).max(1);
    anyhow::anyhow!(
        "GitHub's hourly limit for requests without a GitHub token is used up. It resets in {mins} min; a token in Settings raises the limit."
    )
}

/// Whether `e` is the rate limit, not a real failure.
pub fn is_rate_limited(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.to_string().starts_with("GitHub's hourly limit"))
}

impl Default for GitHub {
    fn default() -> Self {
        Self::new(None)
    }
}

impl GitHub {
    /// `token` is optional; it raises the API rate limit (60/h anonymous) and
    /// reads the user's private repositories.
    pub fn new(token: Option<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(USER_AGENT)
            .build()
            .into();
        let api = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent, api, token: token.filter(|t| !t.trim().is_empty()) }
    }

    /// GET an API URL as text: from the ETag cache when unchanged, and the
    /// last answer while the rate limit is used up.
    fn api_text(&self, url: &str) -> Result<String> {
        let file = cache_file(url, self.token.is_some());
        let cached: Option<Cached> = file.as_ref().and_then(|f| serde_json::from_slice(&std::fs::read(f).ok()?).ok());
        let until = LIMITED_UNTIL.load(Ordering::Relaxed);
        if until > unix_now() {
            return cached.map(|c| c.body).ok_or_else(|| limit_error(until));
        }
        let mut req = self
            .api
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(t) = &self.token {
            req = req.header("Authorization", &format!("Bearer {t}"));
        }
        if let Some(c) = &cached {
            req = req.header("If-None-Match", &c.etag);
        }
        let mut resp = req.call().with_context(|| format!("GET {url}"))?;
        let status = resp.status().as_u16();
        let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        match status {
            304 => {
                if let Some(c) = cached {
                    return Ok(c.body);
                }
                bail!("GET {url}: http status: 304")
            }
            200..=299 => {
                let etag = header("etag");
                let body = resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string()?;
                if let (Some(f), Some(etag)) = (file, etag) {
                    let _ = std::fs::write(f, serde_json::to_vec(&Cached { etag, body: body.clone() }).unwrap_or_default());
                }
                Ok(body)
            }
            403 | 429 if header("x-ratelimit-remaining").as_deref() == Some("0") || header("retry-after").is_some() => {
                let now = unix_now();
                let until = header("x-ratelimit-reset")
                    .and_then(|r| r.parse::<u64>().ok())
                    .or_else(|| header("retry-after").and_then(|r| r.parse::<u64>().ok()).map(|s| now + s))
                    .unwrap_or(now + 600)
                    .max(now + 30);
                LIMITED_UNTIL.store(until, Ordering::Relaxed);
                log::warn!("GitHub rate limit reached, waiting until {until}");
                cached.map(|c| c.body).ok_or_else(|| limit_error(until))
            }
            _ => bail!("GET {url}: http status: {status}"),
        }
    }

    fn api_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        serde_json::from_str(&self.api_text(url)?).with_context(|| format!("GET {url}: unexpected answer"))
    }


    /// Releases of a repo, newest first (drafts are never returned to anonymous callers).
    pub fn releases(&self, owner: &str, repo: &str, per_page: u8) -> Result<Vec<Release>> {
        self.api_json(&format!("{API}/repos/{owner}/{repo}/releases?per_page={per_page}"))
    }

    /// Newest release, optionally considering pre-releases (dev channel).
    pub fn latest(&self, owner: &str, repo: &str, include_prerelease: bool) -> Result<Release> {
        if !include_prerelease {
            return self.api_json(&format!("{API}/repos/{owner}/{repo}/releases/latest"));
        }
        self.releases(owner, repo, 10)?
            .into_iter()
            .find(|r| !r.draft)
            .context("repository has no releases")
    }

    /// Download an asset to `dest`, verifying the GitHub sha256 digest when present.
    /// `progress(done, total)` is called as bytes arrive.
    pub fn download(
        &self,
        asset: &Asset,
        dest: &Path,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<()> {
        let tmp = dest.with_extension("part");
        let url = &asset.browser_download_url;
        let mut resp = match self.agent.get(url).header("Accept", "application/octet-stream").call() {
            Ok(r) => r,
            // A private repo's file needs the token, through the API.
            Err(ureq::Error::StatusCode(404)) if self.token.is_some() => {
                let api = self.private_asset_url(url).with_context(|| format!("download {}", asset.name))?;
                self.authed(self.agent.get(&api))
                    .header("Accept", "application/octet-stream")
                    .call()
                    .with_context(|| format!("download {}", asset.name))?
            }
            Err(e) => return Err(e).with_context(|| format!("download {}", asset.name)),
        };
        let total = asset.size;
        let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
        let mut file = std::fs::File::create(&tmp)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            done += n as u64;
            progress(done, total);
        }
        file.flush()?;
        drop(file);
        if let Some(expected) = asset.sha256() {
            let actual = hex::encode(hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = std::fs::remove_file(&tmp);
                bail!("sha256 mismatch for {}: expected {expected}, got {actual}", asset.name);
            }
        }
        std::fs::rename(&tmp, dest)?;
        Ok(())
    }

    /// Fetch a small text/JSON file (e.g. a patches list asset).
    pub fn fetch_string(&self, url: &str) -> Result<String> {
        let mut req = self.agent.get(url);
        // Lets files of the user's private repos load; sent to GitHub only.
        if url.starts_with("https://raw.githubusercontent.com/") {
            req = self.authed(req);
        }
        let mut resp = req.call().with_context(|| format!("GET {url}"))?;
        Ok(resp.body_mut().read_to_string()?)
    }

    fn authed<B>(&self, req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match &self.token {
            Some(t) => req.header("Authorization", &format!("Bearer {t}")),
            None => req,
        }
    }

    /// API download URL of `https://github.com/<owner>/<repo>/releases/download/<tag>/<file>`.
    fn private_asset_url(&self, url: &str) -> Result<String> {
        let path = url.strip_prefix("https://github.com/").context("not a GitHub release file")?;
        let parts: Vec<&str> = path.splitn(6, '/').collect();
        let [owner, repo, "releases", "download", tag, name] = parts[..] else { bail!("not a GitHub release file") };
        let rel: Release = self.api_json(&format!("{API}/repos/{owner}/{repo}/releases/tags/{tag}"))?;
        let name = name.replace("%20", " ");
        rel.assets
            .iter()
            .find(|a| a.name == name)
            .and_then(|a| a.url.clone())
            .with_context(|| format!("{owner}/{repo} {tag} has no {name}"))
    }
}

/// Split `owner/repo` or a `https://github.com/owner/repo[...]` URL.
pub fn parse_repo(input: &str) -> Option<(String, String)> {
    let s = input
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("github.com/")
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = s.split('/');
    let owner = parts.next().filter(|p| !p.is_empty())?;
    let repo = parts.next().filter(|p| !p.is_empty())?;
    Some((owner.to_string(), repo.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repo_forms() {
        let want = Some(("MorpheApp".into(), "morphe-patches".into()));
        assert_eq!(parse_repo("MorpheApp/morphe-patches"), want);
        assert_eq!(parse_repo("https://github.com/MorpheApp/morphe-patches"), want);
        assert_eq!(parse_repo("https://github.com/MorpheApp/morphe-patches/releases"), want);
        assert_eq!(parse_repo("github.com/MorpheApp/morphe-patches.git"), want);
        assert_eq!(parse_repo("nope"), None);
    }
}
