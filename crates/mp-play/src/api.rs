//! FDFE API: app details, bulk details (update checks), purchase + delivery
//! (download URLs for base APK, splits and OBBs), and downloading them.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use base64::Engine;
use prost::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::proto;
use crate::session::{agent, read_body, Session, BASE};

#[derive(Debug, thiserror::Error)]
pub enum PlayError {
    #[error("session expired or invalid; log in again")]
    Unauthorized,
    #[error("app not found on Play: {0}")]
    NotFound(String),
    #[error("Play rate limit; try again later")]
    RateLimited,
    #[error("{0}")]
    Delivery(&'static str),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppInfo {
    pub package: String,
    pub title: String,
    pub developer: String,
    pub version_code: u64,
    pub version_name: String,
    pub icon_url: Option<String>,
    pub changes_html: Option<String>,
    pub offer_type: i32,
    pub free: bool,
    pub cert_hashes: Vec<String>,
    #[serde(default)]
    pub rating: Option<f32>,
    /// e.g. "10B+"
    #[serde(default)]
    pub downloads: Option<String>,
}

impl AppInfo {
    fn from_item(item: &proto::Item) -> Option<AppInfo> {
        let app = item.details.as_ref()?.app_details.as_ref()?;
        let offer = item.offer.first();
        Some(AppInfo {
            package: app.package_name.clone().or_else(|| item.id.clone())?,
            title: item.title.clone().unwrap_or_default(),
            developer: app.developer_name.clone().unwrap_or_default(),
            version_code: app.version_code.unwrap_or(0) as u64,
            version_name: app.version_string.clone().unwrap_or_default(),
            // imageType 4 = icon
            icon_url: item
                .image
                .iter()
                .find(|i| i.image_type == Some(4))
                .and_then(|i| i.image_url.clone()),
            changes_html: app.recent_changes_html.clone(),
            offer_type: offer.and_then(|o| o.offer_type).unwrap_or(1),
            free: offer.map_or(true, |o| o.micros.unwrap_or(0) == 0),
            cert_hashes: app.certificate_hash.clone(),
            rating: item.aggregate_rating.as_ref().and_then(|r| r.star_rating).filter(|r| *r > 0.0),
            downloads: app
                .download_label_abbreviated
                .clone()
                .or_else(|| app.download_label.clone()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    Base,
    Split,
    Obb,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryFile {
    pub kind: FileKind,
    /// File name to save as (`base.apk`, `config.arm64_v8a.apk`, `main.123.pkg.obb`).
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex sha256 when Play provides it.
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub package: String,
    pub version_code: u64,
    pub files: Vec<DeliveryFile>,
    /// `Cookie` header value for the downloads, when Play sends cookies.
    pub cookie: Option<String>,
}

impl Delivery {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    pub fn apks(&self) -> impl Iterator<Item = &DeliveryFile> {
        self.files.iter().filter(|f| f.kind != FileKind::Obb)
    }
}

/// Play's hashes are base64 (sometimes URL-safe); we compare in hex.
fn b64_to_hex(s: &str) -> Option<String> {
    let s = s.trim();
    let e = base64::engine::general_purpose::STANDARD;
    let u = base64::engine::general_purpose::URL_SAFE;
    let nopad = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    e.decode(s)
        .or_else(|_| u.decode(s))
        .or_else(|_| nopad.decode(s.trim_end_matches('=')))
        .ok()
        .map(hex::encode)
}

const LEGACY_USER_AGENT: &str = "Android-Finsky/29.2.15-21 [0] [PR] 426536134 (api=3,versionCode=82921510,sdk=25)";

pub struct Play {
    pub session: Session,
}

impl Play {
    pub fn new(session: Session) -> Self {
        Self { session }
    }

    fn request(&mut self, method: &str, path: &str, query: &[(&str, &str)], body: Option<&[u8]>) -> Result<proto::ResponseWrapper> {
        self.request_with(method, path, query, body, &[])
    }

    fn request_with(
        &mut self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&[u8]>,
        overrides: &[(&'static str, &str)],
    ) -> Result<proto::ResponseWrapper> {
        for attempt in 0..2 {
            let url = format!("{BASE}/fdfe/{path}");
            let mut headers = self.session.dfe_headers();
            for (k, v) in overrides {
                headers.retain(|(h, _)| h != k);
                headers.push((k, v.to_string()));
            }
            let mut resp = if method == "GET" {
                let mut r = agent().get(&url).query_pairs(query.iter().copied());
                for (k, v) in &headers {
                    r = r.header(*k, v);
                }
                r.call()
            } else {
                let mut r = agent().post(&url).query_pairs(query.iter().copied());
                for (k, v) in &headers {
                    r = r.header(*k, v);
                }
                match body {
                    Some(b) => r.header("Content-Type", "application/x-protobuf").send(b),
                    None => r.send_empty(),
                }
            }
            .with_context(|| format!("{method} {path}"))?;
            let status = resp.status().as_u16();
            let bytes = read_body(&mut resp)?;
            match status {
                200..=299 => return Ok(proto::ResponseWrapper::decode(&bytes[..])?),
                401 if attempt == 0 && self.session.aas_token.is_some() => {
                    log::info!("play: token expired, refreshing");
                    self.session.refresh_auth_token()?;
                    continue;
                }
                401 => return Err(PlayError::Unauthorized.into()),
                404 => return Err(PlayError::NotFound(path.to_string()).into()),
                429 => {
                    log::warn!("{path}: HTTP 429 {}", String::from_utf8_lossy(&bytes[..bytes.len().min(120)]));
                    return Err(PlayError::RateLimited.into());
                }
                s => bail!("{method} {path}: HTTP {s}"),
            }
        }
        Err(PlayError::Unauthorized.into())
    }

    pub fn details(&mut self, package: &str) -> Result<AppInfo> {
        let w = self.request("GET", "details", &[("doc", package)], None)?;
        w.payload
            .and_then(|p| p.details_response)
            .and_then(|d| d.item)
            .as_ref()
            .and_then(AppInfo::from_item)
            .ok_or_else(|| PlayError::NotFound(package.to_string()).into())
    }

    /// Search suggestions (what Aurora's search box uses): packages + icons.
    pub fn suggest(&mut self, query: &str) -> Result<Vec<(String, String, Option<String>)>> {
        let w = self.request_with(
            "GET",
            "searchSuggest?sb=5&sst=2&sst=3",
            &[("q", query)],
            None,
            &[("User-Agent", LEGACY_USER_AGENT)],
        )?;
        Ok(w.payload
            .and_then(|p| p.search_suggest_response)
            .map(|r| {
                r.entry
                    .into_iter()
                    .filter_map(|e| {
                        let pkg = e.package_name_container?.package_name?;
                        Some((pkg, e.title.unwrap_or_default(), e.image_container.and_then(|i| i.image_url)))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Search Play apps. The FDFE `search` endpoint answers anonymous
    /// accounts with "Server busy", so package ids come from Play's public
    /// web search and their details from `bulkDetails` (icons, versions…).
    pub fn search(&mut self, query: &str) -> Result<Vec<AppInfo>> {
        let ids = web_search(query, &self.session.locale)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = self.bulk_details(&ids)?;
        found.sort_by_key(|a| ids.iter().position(|id| *id == a.package).unwrap_or(usize::MAX));
        Ok(found)
    }

    /// Details for many packages in one request (update checks).
    /// Unknown packages are simply missing from the result.
    pub fn bulk_details(&mut self, packages: &[String]) -> Result<Vec<AppInfo>> {
        let req = proto::BulkDetailsRequest { doc_id: packages.to_vec(), ..Default::default() };
        let w = self.request("POST", "bulkDetails", &[], Some(&req.encode_to_vec()))?;
        Ok(w.payload
            .and_then(|p| p.bulk_details_response)
            .map(|r| r.entry.iter().filter_map(|e| e.item.as_ref().and_then(AppInfo::from_item)).collect())
            .unwrap_or_default())
    }

    /// Resolve download URLs for `version_code` (an older code works when
    /// Play still serves it).
    pub fn delivery(&mut self, package: &str, version_code: u64, offer_type: i32) -> Result<Delivery> {
        let vc = version_code.to_string();
        let ot = offer_type.to_string();
        // Best effort, like Aurora: acquire "registers" the free app.
        if let Err(e) = self.acquire(package, version_code, offer_type) {
            log::debug!("acquire {package}: {e:#}");
        }
        let token = match self.request("POST", "purchase", &[("ot", &ot), ("doc", package), ("vc", &vc)], None) {
            Ok(w) => w.payload.and_then(|p| p.buy_response).and_then(|b| b.encoded_delivery_token),
            Err(e) => {
                log::debug!("purchase {package}: {e:#}");
                None
            }
        }
        .unwrap_or_default();

        let mut q = vec![("ot", ot.as_str()), ("doc", package), ("vc", vc.as_str())];
        if !token.is_empty() {
            q.push(("dtok", token.as_str()));
        }
        let w = self.request("GET", "delivery", &q, None)?;
        let resp = w.payload.and_then(|p| p.delivery_response).context("no delivery response")?;
        match resp.status.unwrap_or(1) {
            1 => {}
            2 => return Err(PlayError::Delivery("app not available in this region / for this device").into()),
            3 => return Err(PlayError::Delivery("app not purchased (paid app?)").into()),
            7 => return Err(PlayError::Delivery("app was removed from Play").into()),
            9 => return Err(PlayError::Delivery("app is incompatible with this device profile").into()),
            _ => return Err(PlayError::Delivery("Play refused the delivery").into()),
        }
        let data = resp.app_delivery_data.context("delivery without data (version no longer served?)")?;
        let served = data.served_version_code.map(|v| v as u64).filter(|v| *v > 0).unwrap_or(version_code);

        let mut files = vec![DeliveryFile {
            kind: FileKind::Base,
            name: "base.apk".into(),
            url: data.download_url.clone().context("delivery without base URL")?,
            size: data.download_size.unwrap_or(0) as u64,
            sha256: data.sha256.as_deref().and_then(b64_to_hex),
        }];
        for s in &data.split_delivery_data {
            let (Some(name), Some(url)) = (&s.name, &s.download_url) else { continue };
            files.push(DeliveryFile {
                kind: FileKind::Split,
                name: format!("{name}.apk"),
                url: url.clone(),
                size: s.download_size.unwrap_or(0) as u64,
                sha256: s.sha256.as_deref().and_then(b64_to_hex),
            });
        }
        for f in &data.additional_file {
            let Some(url) = &f.download_url else { continue };
            let kind = if f.file_type.unwrap_or(0) == 0 { "main" } else { "patch" };
            let vc = f.version_code.filter(|v| *v > 0).map(|v| v as u64).unwrap_or(served);
            files.push(DeliveryFile {
                kind: FileKind::Obb,
                name: format!("{kind}.{vc}.{package}.obb"),
                url: url.clone(),
                size: f.size.unwrap_or(0) as u64,
                sha256: None,
            });
        }
        let cookie = (!data.download_auth_cookie.is_empty()).then(|| {
            data.download_auth_cookie
                .iter()
                .filter_map(|c| Some(format!("{}={}", c.name.as_ref()?, c.value.as_ref()?)))
                .collect::<Vec<_>>()
                .join("; ")
        });
        Ok(Delivery { package: package.to_string(), version_code: served, files, cookie })
    }

    fn acquire(&mut self, package: &str, version_code: u64, offer_type: i32) -> Result<()> {
        use proto::acquire_request as ar;
        let mut nonce = [0u8; 256];
        rand::Rng::fill(&mut rand::rng(), &mut nonce[..]);
        let req = proto::AcquireRequest {
            package: Some(ar::Package {
                payload: Some(ar::package::Payload { package_name: Some(package.into()), f2: Some(1), f3: Some(3) }),
                f2: Some(1),
            }),
            version: Some(ar::Version { version_code: Some(version_code), f3: Some(0) }),
            f15: Some(0),
            offer_type: Some(offer_type as u32),
            nonce: Some(format!(
                "nonce={}",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce)
            )),
            f25: Some(2),
            m30: Some(ar::Message30 { f1: Some(2), f2: Some(0) }),
            ..Default::default()
        };
        self.request("POST", "acquire", &[], Some(&req.encode_to_vec()))?;
        Ok(())
    }
}

/// Package ids from play.google.com's web search, in result order.
pub fn web_search(query: &str, locale: &str) -> Result<Vec<String>> {
    let mut parts = locale.split(['-', '_']);
    let hl = parts.next().unwrap_or("en").to_string();
    let gl = parts.next().unwrap_or("US").to_string();
    let mut resp = agent()
        .get("https://play.google.com/store/search")
        .query_pairs([("q", query), ("c", "apps"), ("hl", hl.as_str()), ("gl", gl.as_str())])
        .header(
            "User-Agent",
            "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36",
        )
        .call()
        .context("Play web search")?;
    if !resp.status().is_success() {
        bail!("Play web search: HTTP {}", resp.status());
    }
    let html = String::from_utf8_lossy(&read_body(&mut resp)?).into_owned();
    let mut ids: Vec<String> = Vec::new();
    for part in html.split("/store/apps/details?id=").skip(1) {
        let id: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_').collect();
        if id.contains('.') && !ids.contains(&id) {
            ids.push(id);
        }
        if ids.len() >= 40 {
            break;
        }
    }
    Ok(ids)
}

/// The download was cancelled (partial files are kept for resuming).
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Download every file of a delivery into `dir`, verifying sha256 when known.
/// Resumes partial `.part` files. `progress(done, total)` covers all files.
pub fn download(delivery: &Delivery, dir: &Path, progress: impl FnMut(u64, u64)) -> Result<Vec<PathBuf>> {
    download_cancellable(delivery, dir, progress, &std::sync::atomic::AtomicBool::new(false))
}

/// `download` that stops with `Cancelled` soon after `cancel` is set.
pub fn download_cancellable(
    delivery: &Delivery,
    dir: &Path,
    mut progress: impl FnMut(u64, u64),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<PathBuf>> {
    use std::sync::atomic::Ordering;
    std::fs::create_dir_all(dir)?;
    let total = delivery.total_size();
    let mut done_before = 0u64;
    let mut out = Vec::new();
    for f in &delivery.files {
        let dest = dir.join(&f.name);
        let part = dir.join(format!("{}.part", f.name));
        if dest.exists() && f.size > 0 && dest.metadata()?.len() == f.size && verify(&dest, f.sha256.as_deref())? {
            done_before += f.size;
            progress(done_before, total);
            out.push(dest);
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let mut have = part.metadata().map(|m| m.len()).unwrap_or(0);
        let mut req = agent().get(&f.url);
        if let Some(c) = &delivery.cookie {
            req = req.header("Cookie", c);
        }
        if have > 0 {
            req = req.header("Range", &format!("bytes={have}-"));
        }
        let mut resp = req.call().with_context(|| format!("download {}", f.name))?;
        let status = resp.status().as_u16();
        let append = status == 206;
        if !(200..300).contains(&status) {
            bail!("download {}: HTTP {status}", f.name);
        }
        if !append {
            have = 0;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&part)?;
        let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.flush()?;
                return Err(Cancelled.into());
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            have += n as u64;
            progress(done_before + have, total);
        }
        file.flush()?;
        drop(file);
        if !verify(&part, f.sha256.as_deref())? {
            let _ = std::fs::remove_file(&part);
            bail!("{}: sha256 mismatch", f.name);
        }
        std::fs::rename(&part, &dest)?;
        done_before += have;
        out.push(dest);
    }
    Ok(out)
}

fn verify(path: &Path, sha256_hex: Option<&str>) -> Result<bool> {
    let Some(expected) = sha256_hex else { return Ok(true) };
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected))
}
