//! Play sessions: logging in (anonymous dispenser or Google AAS token),
//! device checkin and config upload.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use prost::Message;
use serde::{Deserialize, Serialize};

use crate::device::Device;
use crate::proto;

pub(crate) const BASE: &str = "https://android.clients.google.com";
const CALLER_SIG: &str = "38918a453d07199354f8b19af05ec6562ced5788";
pub(crate) const DISPENSER_UA: &str = concat!("com.aurora.store-", "4.8.5", "-77");

/// Everything needed to talk to Play. Contains secrets: keep it in private storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub email: String,
    /// Bearer token for FDFE.
    pub auth_token: String,
    /// Long-lived Google account token (only for Google login); lets us
    /// mint a new `auth_token` when it expires.
    #[serde(default)]
    pub aas_token: Option<String>,
    pub gsf_id: String,
    pub device_config_token: String,
    pub checkin_consistency_token: String,
    /// BCP 47, e.g. `en-US`.
    pub locale: String,
    pub device: Device,
    /// Token came from the anonymous dispenser.
    pub dispensed: bool,
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        // Play answers errors with useful bodies; read them ourselves.
        .http_status_as_error(false)
        .build()
        .into()
}

pub(crate) fn read_body(resp: &mut ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
    Ok(resp.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec()?)
}

fn parse_kv(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn lang_country(locale: &str) -> (String, String) {
    let mut it = locale.split(['-', '_']);
    let lang = it.next().unwrap_or("en").to_ascii_lowercase();
    let country = it.next().unwrap_or("us").to_ascii_lowercase();
    (lang, country)
}

#[derive(Debug, Deserialize)]
struct DispenserAuth {
    email: String,
    #[serde(rename = "authToken")]
    auth_token: String,
}

/// Device checkin: returns (gsf_id hex, consistency token).
pub fn checkin(device: &Device, locale: &str) -> Result<(String, String)> {
    let body = device.checkin_request(locale).encode_to_vec();
    let mut resp = agent()
        .post(&format!("{BASE}/checkin"))
        .header("app", "com.google.android.gms")
        .header("User-Agent", &device.auth_user_agent())
        .header("Content-Type", "application/x-protobuffer")
        .header("Host", "android.clients.google.com")
        .send(&body[..])
        .context("checkin")?;
    let status = resp.status();
    let bytes = read_body(&mut resp)?;
    if !status.is_success() {
        bail!("checkin failed: HTTP {status}");
    }
    let r = proto::AndroidCheckinResponse::decode(&bytes[..]).context("decode checkin")?;
    let id = r.android_id.context("checkin returned no androidId")?;
    Ok((format!("{id:x}"), r.device_checkin_consistency_token.unwrap_or_default()))
}

impl Session {
    fn blank(device: Device, locale: &str) -> Session {
        Session {
            email: String::new(),
            auth_token: String::new(),
            aas_token: None,
            gsf_id: String::new(),
            device_config_token: String::new(),
            checkin_consistency_token: String::new(),
            locale: locale.to_string(),
            device,
            dispensed: false,
        }
    }

    /// Anonymous login through an Aurora-style dispenser.
    pub fn anonymous(dispenser_url: &str, device: Device, locale: &str) -> Result<Session> {
        let props: BTreeMap<&str, &str> =
            device.props.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut resp = agent()
            .post(dispenser_url)
            .header("User-Agent", DISPENSER_UA)
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(&props)?.as_slice())
            .context("dispenser request")?;
        let status = resp.status().as_u16();
        let bytes = read_body(&mut resp)?;
        match status {
            200..=299 => {}
            403 => bail!("dispenser refused the request (VPN/proxy?)"),
            429 => bail!("dispenser rate limit; try again later"),
            503 => bail!("dispenser under maintenance"),
            s => bail!("dispenser error HTTP {s}"),
        }
        let auth: DispenserAuth = serde_json::from_slice(&bytes).context("dispenser response")?;

        let mut s = Session::blank(device, locale);
        s.email = auth.email;
        s.auth_token = auth.auth_token;
        s.dispensed = true;
        s.register_device()?;
        Ok(s)
    }

    /// Google account login: `oauth_token` is the cookie from the
    /// accounts.google.com/EmbeddedSetup web flow.
    pub fn google(email: &str, oauth_token: &str, device: Device, locale: &str) -> Result<Session> {
        let aas = aas_token(email, oauth_token, locale)?;
        Session::from_aas(email, &aas, device, locale)
    }

    /// Build a session from a stored AAS token.
    pub fn from_aas(email: &str, aas: &str, device: Device, locale: &str) -> Result<Session> {
        let mut s = Session::blank(device, locale);
        s.email = email.to_string();
        s.aas_token = Some(aas.to_string());
        // Device config upload happens with a blank bearer; then the real token.
        s.register_device()?;
        s.refresh_auth_token()?;
        Ok(s)
    }

    /// Checkin + uploadDeviceConfig with the current (maybe blank) bearer.
    fn register_device(&mut self) -> Result<()> {
        let (gsf, consistency) = checkin(&self.device, &self.locale)?;
        self.gsf_id = gsf;
        self.checkin_consistency_token = consistency;

        let req = proto::UploadDeviceConfigRequest {
            device_configuration: Some(self.device.device_config()),
            ..Default::default()
        };
        let mut builder = agent().post(&format!("{BASE}/fdfe/uploadDeviceConfig"));
        for (k, v) in self.dfe_headers() {
            builder = builder.header(k, &v);
        }
        let mut resp = builder
            .header("Host", "android.clients.google.com")
            .header("Content-Type", "application/x-protobuf")
            .send(&req.encode_to_vec()[..])
            .context("uploadDeviceConfig")?;
        let status = resp.status();
        let bytes = read_body(&mut resp)?;
        if !status.is_success() {
            bail!("uploadDeviceConfig failed: HTTP {status}");
        }
        let w = proto::ResponseWrapper::decode(&bytes[..])?;
        self.device_config_token = w
            .payload
            .and_then(|p| p.upload_device_config_response)
            .and_then(|r| r.upload_device_config_token)
            .unwrap_or_default();
        Ok(())
    }

    /// Mint a new bearer token from the AAS token (Google login only).
    pub fn refresh_auth_token(&mut self) -> Result<()> {
        let aas = self.aas_token.clone().context("anonymous sessions can't refresh; log in again")?;
        let (lang, country) = lang_country(&self.locale);
        let gsf = self.device.get("GSF.version").to_string();
        let sdk = self.device.get("Build.VERSION.SDK_INT").to_string();
        let mut q: Vec<(&str, &str)> = Vec::new();
        if !self.gsf_id.is_empty() {
            q.push(("androidId", &self.gsf_id));
        }
        q.extend([
            ("sdk_version", sdk.as_str()),
            ("Email", self.email.as_str()),
            ("google_play_services_version", gsf.as_str()),
            ("device_country", country.as_str()),
            ("lang", lang.as_str()),
            ("callerSig", CALLER_SIG),
            ("app", "com.android.vending"),
            ("client_sig", CALLER_SIG),
            ("callerPkg", "com.google.android.gms"),
            ("Token", aas.as_str()),
            ("oauth2_foreground", "1"),
            ("token_request_options", "CAA4AVAB"),
            ("check_email", "1"),
            ("system_partition", "1"),
            ("droidguard_results", "null"),
            ("service", "oauth2:https://www.googleapis.com/auth/googleplay"),
        ]);
        let mut req = agent()
            .post(&format!("{BASE}/auth"))
            .query_pairs(q)
            .header("app", "com.google.android.gms")
            .header("User-Agent", &self.device.auth_user_agent());
        if !self.gsf_id.is_empty() {
            req = req.header("device", &self.gsf_id);
        }
        let mut resp = req.send_empty().context("auth token")?;
        let status = resp.status();
        let text = String::from_utf8_lossy(&read_body(&mut resp)?).into_owned();
        if !status.is_success() {
            bail!("auth token request failed: HTTP {status}: {}", text.trim());
        }
        self.auth_token = parse_kv(&text).remove("Auth").context("no Auth in token response")?;
        Ok(())
    }

    /// Headers for every authenticated FDFE request.
    pub(crate) fn dfe_headers(&self) -> Vec<(&'static str, String)> {
        let mut h = vec![
            ("Authorization", format!("Bearer {}", self.auth_token)),
            ("User-Agent", self.device.play_user_agent()),
            ("X-DFE-Device-Id", self.gsf_id.clone()),
            ("Accept-Language", self.locale.clone()),
            ("X-DFE-Encoded-Targets", ENCODED_TARGETS.into()),
            ("X-DFE-Phenotype", PHENOTYPE.into()),
            ("X-DFE-Client-Id", "am-android-google".into()),
            ("X-DFE-Network-Type", "4".into()),
            ("X-DFE-Content-Filters", String::new()),
            ("X-Limit-Ad-Tracking-Enabled", "false".into()),
            ("X-Ad-Id", String::new()),
            ("X-DFE-UserLanguages", self.locale.replace('-', "_")),
            ("X-DFE-Request-Params", "timeoutMs=4000".into()),
        ];
        if !self.checkin_consistency_token.is_empty() {
            h.push(("X-DFE-Device-Checkin-Consistency-Token", self.checkin_consistency_token.clone()));
        }
        if !self.device_config_token.is_empty() {
            h.push(("X-DFE-Device-Config-Token", self.device_config_token.clone()));
        }
        let mccmnc = self.device.get("SimOperator");
        if !mccmnc.is_empty() {
            h.push(("X-DFE-MCCMNC", mccmnc.to_string()));
        }
        h
    }
}

/// Exchange the web-login `oauth_token` cookie for a long-lived AAS token.
pub fn aas_token(email: &str, oauth_token: &str, locale: &str) -> Result<String> {
    let (_, country) = lang_country(locale);
    // Aurora sends this body without URL-encoding; the token is URL-safe.
    let body = [
        ("lang", locale.to_string()),
        ("google_play_services_version", "19629032".into()),
        ("sdk_version", "28".into()),
        ("device_country", country),
        ("Email", email.to_string()),
        ("service", "ac2dm".into()),
        ("get_accountid", "1".into()),
        ("ACCESS_TOKEN", "1".into()),
        ("callerPkg", "com.google.android.gms".into()),
        ("add_account", "1".into()),
        ("Token", oauth_token.to_string()),
        ("callerSig", CALLER_SIG.into()),
        ("droidguard_results", "null".into()),
    ]
    .iter()
    .map(|(k, v)| format!("{k}={v}"))
    .collect::<Vec<_>>()
    .join("&");
    let mut resp = agent()
        .post(&format!("{BASE}/auth"))
        .header("app", "com.google.android.gms")
        .header("User-Agent", "")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body.as_bytes())
        .context("AAS token request")?;
    let status = resp.status();
    let text = String::from_utf8_lossy(&read_body(&mut resp)?).into_owned();
    if !status.is_success() {
        bail!("AAS token request failed: HTTP {status}: {}", text.trim());
    }
    parse_kv(&text).remove("Token").context("no Token in AAS response")
}

const ENCODED_TARGETS: &str = "CAESN/qigQYC2AMBFfUbyA7SM5Ij/CvfBoIDgxHqGP8R3xzIBvoQtBKFDZ4HAY4FrwSVMasHBO0O2Q8akgYRAQECAQO7AQEpKZ0CnwECAwRrAQYBr9PPAoK7sQMBAQMCBAkIDAgBAwEDBAICBAUZEgMEBAMLAQEBBQEBAcYBARYED+cBfS8CHQEKkAEMMxcBIQoUDwYHIjd3DQ4MFk0JWGYZEREYAQOLAYEBFDMIEYMBAgICAgICOxkCD18LGQKEAcgDBIQBAgGLARkYCy8oBTJlBCUocxQn0QUBDkkGxgNZQq0BZSbeAmIDgAEBOgGtAaMCDAOQAZ4BBIEBKUtQUYYBQscDDxPSARA1oAEHAWmnAsMB2wFyywGLAxol+wImlwOOA80CtwN26A0WjwJVbQEJPAH+BRDeAfkHK/ABASEBCSAaHQemAzkaRiu2Ad8BdXeiAwEBGBUBBN4LEIABK4gB2AFLfwECAdoENq0CkQGMBsIBiQEtiwGgA1zyAUQ4uwS8AwhsvgPyAcEDF27vApsBHaICGhl3GSKxAR8MC6cBAgItmQYG9QIeywLvAeYBDArLAh8HASI4ELICDVmVBgsY/gHWARtcAsMBpALiAdsBA7QBpAJmIArpByn0AyAKBwHTARIHAX8D+AMBcRIBBbEDmwUBMacCHAciNp0BAQF0OgQLJDuSAh54kwFSP0eeAQQ4M5EBQgMEmwFXywFo0gFyWwMcapQBBugBPUW2AVgBKmy3AR6PAbMBGQxrUJECvQR+8gFoWDsYgQNwRSczBRXQAgtRswEW0ALMAREYAUEBIG6yATYCRE8OxgER8gMBvQEDRkwLc8MBTwHZAUOnAXiiBakDIbYBNNcCIUmuArIBSakBrgFHKs0EgwV/G3AD0wE6LgECtQJ4xQFwFbUCjQPkBS6vAQqEAUZF3QIM9wEhCoYCQhXsBCyZArQDugIziALWAdIBlQHwBdUErQE6qQaSA4EEIvYBHir9AQVLmgMCApsCKAwHuwgrENsBAjNYswEVmgIt7QJnN4wDEnta+wGfAcUBxgEtEFXQAQWdAUAeBcwBAQM7rAEJATJ0LENrdh73A6UBhAE+qwEeASxLZUMhDREuH0CGARbd7K0GlQo";

const PHENOTYPE: &str = "H4sIAAAAAAAAAB3OO3KjMAAA0KRNuWXukBkBQkAJ2MhgAZb5u2GCwQZbCH_EJ77QHmgvtDtbv-Z9_H63zXXU0NVPB1odlyGy7751Q3CitlPDvFd8lxhz3tpNmz7P92CFw73zdHU2Ie0Ad2kmR8lxhiErTFLt3RPGfJQHSDy7Clw10bg8kqf2owLokN4SecJTLoSwBnzQSd652_MOf2d1vKBNVedzg4ciPoLz2mQ8efGAgYeLou-l-PXn_7Sna1MfhHuySxt-4esulEDp8Sbq54CPPKjpANW-lkU2IZ0F92LBI-ukCKSptqeq1eXU96LD9nZfhKHdtjSWwJqUm_2r6pMHOxk01saVanmNopjX3YxQafC4iC6T55aRbC8nTI98AF_kItIQAJb5EQxnKTO7TZDWnr01HVPxelb9A2OWX6poidMWl16K54kcu_jhXw-JSBQkVcD_fPsLSZu6joIBAAA";
