//! Messages from Java callbacks and background threads to the UI thread.
//! The UI drains this queue on a short timer.

use std::collections::VecDeque;
use std::sync::Mutex;

use mp_engine::{BundleStatus, Report};
use mp_play::AppInfo;

#[derive(Debug)]
pub enum Msg {
    /// A JSON event from the Java bridge.
    Java(serde_json::Value),
    Report(Report),
    CheckFailed(String),
    BundlesReady(Vec<BundleStatus>),
    AppDetails(String, Result<AppInfo, String>),
    /// Download/patch-input preparation progress (bytes).
    Progress { label: String, done: u64, total: u64 },
    /// Inputs ready for the patcher (request JSON, output APK path, version).
    ReadyToPatch { request: serde_json::Value, output: String, version_name: String },
    /// A self-update APK was downloaded.
    SelfUpdateReady(String),
    Error(String),
    Info(String),
    /// Play search results for a query.
    Search(String, Result<Vec<AppInfo>, String>),
    /// Apps installed on the device.
    LocalApps(Vec<crate::platform::LocalApp>),
    /// Play details for many packages (icons, titles).
    Bulk(Vec<AppInfo>),
    /// Community bundles with patches for a package.
    Catalog(String, Result<Vec<mp_github::catalog::CommunityBundle>, String>),
    /// Something outside the view changed (an icon downloaded).
    Redraw,
    /// Settings, library and patch lists, built off the UI thread.
    State(Box<crate::ui::State>),
}

static QUEUE: Mutex<VecDeque<Msg>> = Mutex::new(VecDeque::new());

pub fn push(msg: Msg) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push_back(msg);
    }
}

pub fn drain() -> Vec<Msg> {
    QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}
