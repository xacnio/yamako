//! Device profiles: the Java `.properties` files that describe the phone we
//! present to Play (build fingerprint, ABIs, features, GSF/Vending versions).

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::proto;

/// Built-in profiles: (id, file contents).
pub const BUILTIN: &[(&str, &str)] = &[
    ("px_9a", include_str!("../devices/px_9a.properties")),
    ("sm_s25u", include_str!("../devices/sm_s25u.properties")),
];

pub const DEFAULT_ID: &str = "px_9a";

const REQUIRED: &[&str] = &[
    "UserReadableName", "Build.HARDWARE", "Build.RADIO", "Build.BOOTLOADER",
    "Build.FINGERPRINT", "Build.ID", "Build.BRAND", "Build.DEVICE",
    "Build.VERSION.SDK_INT", "Build.VERSION.RELEASE", "Build.MODEL",
    "Build.MANUFACTURER", "Build.PRODUCT", "TouchScreen", "Keyboard", "Navigation",
    "ScreenLayout", "HasHardKeyboard", "HasFiveWayNavigation", "GL.Version",
    "GSF.version", "Vending.version", "Vending.versionString", "Screen.Density",
    "Screen.Width", "Screen.Height", "Platforms", "SharedLibraries", "Features",
    "Locales", "CellOperator", "SimOperator", "Roaming", "Client", "TimeZone",
    "GL.Extensions",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub props: BTreeMap<String, String>,
}

impl Device {
    pub fn builtin(id: &str) -> Result<Device> {
        match BUILTIN.iter().find(|(i, _)| *i == id) {
            Some((id, text)) => Device::parse(id, text),
            None => bail!("unknown device profile {id}"),
        }
    }

    pub fn default_profile() -> Device {
        Device::builtin(DEFAULT_ID).expect("default profile is valid")
    }

    pub fn parse(id: &str, text: &str) -> Result<Device> {
        let props = parse_properties(text);
        let missing: Vec<_> = REQUIRED.iter().filter(|k| !props.contains_key(**k)).collect();
        if !missing.is_empty() {
            bail!("device profile {id} is missing {missing:?}");
        }
        Ok(Device { id: id.to_string(), props })
    }

    pub fn get(&self, key: &str) -> &str {
        self.props.get(key).map(String::as_str).unwrap_or("")
    }

    pub fn int(&self, key: &str) -> i32 {
        self.get(key).trim().parse().unwrap_or(0)
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key).trim().eq_ignore_ascii_case("true")
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        self.get(key)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn name(&self) -> &str {
        self.get("UserReadableName")
    }

    /// Finsky user agent for FDFE requests.
    pub fn play_user_agent(&self) -> String {
        format!(
            "Android-Finsky/{} (api=3,versionCode={},sdk={},device={},hardware={},product={},platformVersionRelease={},model={},buildId={},isWideScreen=0,supportedAbis={})",
            self.get("Vending.versionString"),
            self.get("Vending.version"),
            self.get("Build.VERSION.SDK_INT"),
            self.get("Build.DEVICE"),
            self.get("Build.HARDWARE"),
            self.get("Build.PRODUCT"),
            self.get("Build.VERSION.RELEASE"),
            self.get("Build.MODEL"),
            self.get("Build.ID"),
            self.list("Platforms").join(";"),
        )
    }

    /// User agent for `/auth` and `/checkin`.
    pub fn auth_user_agent(&self) -> String {
        format!("GoogleAuth/1.4 ({} {})", self.get("Build.DEVICE"), self.get("Build.ID"))
    }

    pub fn device_config(&self) -> proto::DeviceConfigurationProto {
        let opt_i32 = |k: &str, d: i32| self.props.get(k).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
        let features = self.list("Features");
        proto::DeviceConfigurationProto {
            touch_screen: Some(self.int("TouchScreen")),
            keyboard: Some(self.int("Keyboard")),
            navigation: Some(self.int("Navigation")),
            screen_layout: Some(self.int("ScreenLayout")),
            has_hard_keyboard: Some(self.bool("HasHardKeyboard")),
            has_five_way_navigation: Some(self.bool("HasFiveWayNavigation")),
            low_ram_device: Some(opt_i32("LowRamDevice", 0)),
            max_num_of_cpu_cores: Some(opt_i32("MaxNumOfCPUCores", 8)),
            total_memory_bytes: Some(
                self.props.get("TotalMemoryBytes").and_then(|v| v.trim().parse().ok()).unwrap_or(8_589_935_000),
            ),
            device_class: Some(0),
            screen_density: Some(self.int("Screen.Density")),
            screen_width: Some(self.int("Screen.Width")),
            screen_height: Some(self.int("Screen.Height")),
            native_platform: self.list("Platforms"),
            system_shared_library: self.list("SharedLibraries"),
            system_available_feature: features.clone(),
            system_supported_locale: self.list("Locales"),
            gl_es_version: Some(self.int("GL.Version")),
            gl_extension: self.list("GL.Extensions"),
            device_feature: features
                .into_iter()
                .map(|name| proto::DeviceFeature { name: Some(name), value: Some(0) })
                .collect(),
            ..Default::default()
        }
    }

    pub fn checkin_request(&self, locale: &str) -> proto::AndroidCheckinRequest {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        proto::AndroidCheckinRequest {
            id: Some(0),
            checkin: Some(proto::AndroidCheckinProto {
                build: Some(proto::AndroidBuildProto {
                    id: Some(self.get("Build.FINGERPRINT").into()),
                    product: Some(self.get("Build.HARDWARE").into()),
                    carrier: Some(self.get("Build.BRAND").into()),
                    radio: Some(self.get("Build.RADIO").into()),
                    bootloader: Some(self.get("Build.BOOTLOADER").into()),
                    device: Some(self.get("Build.DEVICE").into()),
                    sdk_version: Some(self.int("Build.VERSION.SDK_INT")),
                    model: Some(self.get("Build.MODEL").into()),
                    manufacturer: Some(self.get("Build.MANUFACTURER").into()),
                    build_product: Some(self.get("Build.PRODUCT").into()),
                    client: Some(self.get("Client").into()),
                    ota_installed: Some(self.bool("OtaInstalled")),
                    timestamp: Some(now),
                    google_services: Some(self.int("GSF.version")),
                }),
                last_checkin_msec: Some(0),
                cell_operator: Some(self.get("CellOperator").into()),
                sim_operator: Some(self.get("SimOperator").into()),
                roaming: Some(self.get("Roaming").into()),
                user_number: Some(0),
                ..Default::default()
            }),
            // Java Locale.toString(): en_US
            locale: Some(locale.replace('-', "_")),
            time_zone: Some(self.get("TimeZone").into()),
            version: Some(3),
            device_configuration: Some(self.device_config()),
            fragment: Some(0),
            ..Default::default()
        }
    }
}

/// Minimal Java `.properties` parser: `#`/`!` comments, `=` or `:` separators,
/// backslash escapes and line continuations.
pub fn parse_properties(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut logical = String::new();
    for raw in text.lines() {
        let line = if logical.is_empty() { raw.trim_start() } else { raw.trim_start() };
        if logical.is_empty() && (line.is_empty() || line.starts_with('#') || line.starts_with('!')) {
            continue;
        }
        // Odd number of trailing backslashes = continuation.
        let trailing = line.chars().rev().take_while(|c| *c == '\\').count();
        if trailing % 2 == 1 {
            logical.push_str(&line[..line.len() - 1]);
            continue;
        }
        logical.push_str(line);
        let entry = std::mem::take(&mut logical);
        if let Some((k, v)) = split_entry(&entry) {
            out.insert(unescape(&k), unescape(v.trim_start()));
        }
    }
    out
}

fn split_entry(s: &str) -> Option<(String, &str)> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '=' | ':' => return Some((s[..i].trim_end().to_string(), &s[i + 1..])),
            c if c.is_whitespace() => {
                let rest = s[i..].trim_start();
                let rest = rest.strip_prefix(['=', ':']).unwrap_or(rest);
                return Some((s[..i].to_string(), rest));
            }
            _ => {}
        }
    }
    Some((s.to_string(), ""))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_profiles_parse() {
        for (id, _) in BUILTIN {
            let d = Device::builtin(id).unwrap();
            assert!(d.get("Build.FINGERPRINT").contains(':'), "fingerprint unescaped");
            assert!(!d.list("Platforms").is_empty());
            assert!(d.play_user_agent().starts_with("Android-Finsky/"));
        }
    }

    #[test]
    fn properties_escapes() {
        let p = parse_properties("a=b\\:c\n# x\nlong = one,\\\n   two\nkey\\ with\\ space : v");
        assert_eq!(p["a"], "b:c");
        assert_eq!(p["long"], "one,two");
        assert_eq!(p["key with space"], "v");
    }
}
