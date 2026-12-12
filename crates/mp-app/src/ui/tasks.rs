//! Tasks screen and the patch job's notification.

use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight};
use serde::Deserialize;

use super::{gauge, Screen, Stage, Yamako};
use crate::platform;
use crate::theme::*;

/// Work the background update job is doing (from Java).
#[derive(Debug, Clone, Deserialize)]
pub(super) struct BgTask {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub step: String,
}

/// One row on the Tasks screen.
struct Row {
    id: String,
    icon: Option<(String, String)>,
    title: String,
    step: String,
    progress: Option<f32>,
    open: Option<Screen>,
}

impl Yamako {
    pub(super) fn on_tasks(&mut self, v: &serde_json::Value) {
        if self.demo {
            return;
        }
        self.bg_tasks = serde_json::from_value(v["items"].clone()).unwrap_or_default();
    }

    /// From a notification tap.
    pub(super) fn open_tasks(&mut self, target: &str) {
        self.confirm = None;
        self.app_menu = None;
        if self.screen == Screen::Tasks || (target == "job" && self.screen == Screen::Job) {
            return;
        }
        if !self.screen.is_tab() {
            self.switch_tab(Screen::Home);
        }
        self.go(Screen::Tasks);
        if target == "job" && self.job.is_some() {
            self.go(Screen::Job);
        }
    }

    fn job_running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| matches!(j.stage, Stage::Preparing | Stage::Patching | Stage::Installing | Stage::WaitingUser))
    }

    fn task_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some(job) = self.job.as_ref().filter(|_| self.job_running()) {
            rows.push(Row {
                id: "job".into(),
                icon: Some((job.package.clone(), job.label.clone())),
                title: format!("{} {}", job.label, job.version_name),
                step: job.step.clone(),
                progress: Some(gauge::job_target(job, 0.0).0),
                open: Some(Screen::Job),
            });
        }
        if let Some((repo, step, tracked)) = self.release_task() {
            rows.push(Row {
                id: format!("release:{repo}"),
                icon: None,
                title: self.release_label(&repo),
                step: step.into(),
                progress: None,
                open: tracked.then_some(Screen::Release(repo)),
            });
        }
        for t in &self.bg_tasks {
            let managed = self.library.apps.iter().any(|a| a.package == t.package);
            let open = if t.kind == "release" {
                self.releases_has(&t.package).map(Screen::Release)
            } else if managed {
                Some(Screen::App(t.package.clone()))
            } else {
                None
            };
            rows.push(Row {
                id: t.id.clone(),
                icon: (!t.package.is_empty()).then(|| (t.package.clone(), t.label.clone())),
                title: if t.kind == "update" { format!("Updating {}", t.label) } else { t.label.clone() },
                step: t.step.clone(),
                progress: None,
                open,
            });
        }
        if let Some(busy) = &self.busy {
            rows.push(Row { id: "busy".into(), icon: None, title: busy.clone(), step: String::new(), progress: None, open: None });
        }
        if self.checking {
            rows.push(Row {
                id: "check".into(),
                icon: None,
                title: "Checking for updates".into(),
                step: String::new(),
                progress: None,
                open: None,
            });
        }
        if let Some(src) = &self.listing {
            rows.push(Row {
                id: "listing".into(),
                icon: None,
                title: "Reading patches".into(),
                step: src.clone(),
                progress: None,
                open: None,
            });
        }
        rows
    }

    pub(super) fn task_count(&self) -> usize {
        self.task_rows().len()
    }

    /// Header button with the number of running tasks.
    pub(super) fn tasks_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.task_count();
        div()
            .relative()
            .flex_none()
            .child(icon_button(
                "tasks",
                "tasks",
                if count > 0 { ACCENT } else { TEXT },
                cx.listener(|this, _, _, cx| {
                    this.go(Screen::Tasks);
                    cx.notify();
                }),
            ))
            .when(count > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .min_w(px(18.0))
                        .h(px(18.0))
                        .px(px(4.0))
                        .rounded_full()
                        .bg(rgb(ACCENT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ON_ACCENT))
                        .child(count.to_string()),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_tasks(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.task_rows();
        let mut col = div().flex().flex_col().gap_3().px_4().pt_2();
        if rows.is_empty() {
            return col
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .pt_12()
                        .child(icon("tasks", 40.0, MUTED))
                        .child(div().text_base().text_color(rgb(SUBTEXT)).child("Nothing running"))
                        .child(small("Downloads, patching and installs show up here.", MUTED)),
                )
                .into_any_element();
        }
        for row in rows {
            let lead: AnyElement = match &row.icon {
                Some((pkg, label)) => app_icon(self.icon_for(pkg, label, None), 44.0).into_any_element(),
                None => div()
                    .size(px(44.0))
                    .flex_none()
                    .rounded(px(14.0))
                    .bg(rgb(ACCENT_CONTAINER))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("update", 22.0, ACCENT))
                    .into_any_element(),
            };
            let mut card = div()
                .id(gpui::SharedString::from(format!("task-{}", row.id)))
                .relative()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .border_1()
                .border_color(rgb(ACCENT_CONTAINER))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(lead)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(div().text_base().font_weight(FontWeight::MEDIUM).child(row.title.clone()))
                                .when(!row.step.is_empty(), |d| d.child(small(row.step.clone(), SUBTEXT))),
                        )
                        .when(row.open.is_some(), |d| d.child(icon("chevron", 20.0, SUBTEXT))),
                );
            card = match row.progress {
                Some(f) => card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().child(progress_bar(f)))
                        .child(small(format!("{}%", (f * 100.0).floor() as u32), ACCENT)),
                ),
                None => card,
            };
            if let Some(screen) = row.open {
                card = card.child(ink(24.0)).on_click(cx.listener(move |this, _, _, cx| {
                    let screen = screen.clone();
                    this.after_ripple(cx, move |this, _| {
                        if let Screen::App(pkg) = &screen {
                            this.load_details(pkg);
                        }
                        this.go(screen);
                    });
                }));
            }
            col = col.child(card);
        }
        col.into_any_element()
    }

    /// Updates the job notification when it changes.
    pub(super) fn sync_job_notice(&self) {
        let notice = match self.job.as_ref().filter(|_| self.job_running()) {
            Some(job) => {
                let percent = (gauge::job_target(job, 0.0).0 * 100.0).floor() as i32;
                let title = match job.stage {
                    Stage::Installing => format!("Installing {}", job.label),
                    Stage::WaitingUser => format!("{} is waiting for you", job.label),
                    _ => format!("Patching {}", job.label),
                };
                serde_json::json!({ "title": title, "text": job.step, "percent": percent }).to_string()
            }
            None => String::new(),
        };
        if *self.job_notice.borrow() != notice {
            platform::job_notice(&notice);
            *self.job_notice.borrow_mut() = notice;
        }
    }
}
