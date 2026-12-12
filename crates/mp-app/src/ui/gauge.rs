//! The animated ring on the patch job screen.

use super::*;
use gpui::{point, Bounds, PathBuilder, Pixels, Point};
use std::f32::consts::TAU;

/// What the ring shows for a job: overall fraction, and whether the current
/// step has no measurable progress (the ring then also spins).
pub(super) fn job_target(job: &Job, shown: f32) -> (f32, bool) {
    let frac = |(done, total): (u64, u64)| if total > 0 { Some((done as f32 / total as f32).clamp(0.0, 1.0)) } else { None };
    match &job.stage {
        Stage::Preparing => match job.progress.and_then(frac) {
            Some(f) => (0.02 + 0.28 * f, false),
            None => (0.02, true),
        },
        Stage::Patching => {
            if job.output.is_some() {
                // Patched: checking permissions before installing.
                return (0.92, true);
            }
            match job.phase.as_str() {
                "write" => (0.82, true),
                "sign" => (0.88, true),
                "patch" => {
                    let total = job.patches_total().max(job.patches_done + job.patches_failed).max(1);
                    let applied = (job.patches_done + job.patches_failed) as f32 / total as f32;
                    // Before the first patch the patcher decodes the APK.
                    let warmup = if applied == 0.0 { job.progress.and_then(frac).unwrap_or(0.0) * 0.04 } else { 0.04 };
                    (0.31 + warmup + 0.45 * applied, applied == 0.0 && job.progress.is_none())
                }
                _ => (0.31, true),
            }
        }
        Stage::Installing => (0.95, true),
        Stage::WaitingUser | Stage::Conflict => (0.94, false),
        Stage::Done => (1.0, false),
        Stage::Failed(_) => (shown, false),
    }
}

impl Yamako {
    /// The line under the ring: bytes, patches, or what the job is doing.
    pub(super) fn job_detail(&self, job: &Job) -> String {
        match &job.stage {
            Stage::Preparing => match job.progress.filter(|(_, t)| *t > 0) {
                Some((done, total)) => format!("{} of {}", human_bytes(done), human_bytes(total)),
                None => job.step.clone(),
            },
            Stage::Patching if job.phase == "patch" && job.output.is_none() => {
                let n = job.patches_done + job.patches_failed;
                if n == 0 {
                    job.step.clone()
                } else {
                    let total = job.patches_total().max(n);
                    let failed = if job.patches_failed > 0 { format!(" · {} failed", job.patches_failed) } else { String::new() };
                    format!("{n} of {total} patches{failed}")
                }
            }
            Stage::Done => "Patched and installed".into(),
            Stage::Failed(_) => "Something went wrong".into(),
            _ => job.step.clone(),
        }
    }

    /// Move the shown value toward `target`, smoothly. Returns the new value
    /// and whether it is still moving.
    pub(super) fn ease_gauge(&self, target: f32) -> (f32, bool) {
        let (shown, at) = self.gauge.get();
        let dt = at.elapsed().as_secs_f32().min(0.25);
        let next = shown + (target - shown) * (1.0 - (-dt * 4.0).exp());
        let next = if (target - next).abs() < 0.001 { target } else { next };
        self.gauge.set((next, Instant::now()));
        (next, next != target)
    }

    /// Big ring with the percentage in the middle.
    pub(super) fn job_gauge(&self, job: &Job) -> AnyElement {
        let (target, unknown) = job_target(job, self.gauge.get().0);
        let (shown, _) = self.ease_gauge(target);
        let active = matches!(job.stage, Stage::Preparing | Stage::Patching | Stage::Installing);
        let color = match job.stage {
            Stage::Done => GREEN,
            Stage::Failed(_) => RED,
            Stage::WaitingUser | Stage::Conflict => YELLOW,
            _ => ACCENT,
        };
        let t = self.gauge_epoch.elapsed().as_secs_f32();
        let label = match &job.stage {
            Stage::Preparing => "Downloading",
            Stage::Patching if job.output.is_some() => "Checking",
            Stage::Patching => match job.phase.as_str() {
                "write" => "Writing APK",
                "sign" => "Signing",
                "patch" => "Patching",
                _ => "Preparing",
            },
            Stage::Installing => "Installing",
            Stage::WaitingUser | Stage::Conflict => "Waiting for you",
            Stage::Done => "Done",
            Stage::Failed(_) => "Failed",
        };
        const SIZE: f32 = 208.0;
        div()
            .relative()
            .size(px(SIZE))
            .flex_none()
            .child(
                gpui::canvas(|_, _, _| {}, move |bounds, _, window, _| {
                    paint_ring(bounds, window, shown, color, active, unknown, t);
                })
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(match job.stage {
                        Stage::Done => icon("check", 56.0, GREEN).into_any_element(),
                        Stage::Failed(_) => icon("close", 56.0, RED).into_any_element(),
                        _ => div()
                            .flex()
                            .flex_row()
                            .items_end()
                            .child(
                                div()
                                    .text_size(px(48.0))
                                    .line_height(px(52.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!("{}", (shown * 100.0).floor() as u32)),
                            )
                            .child(div().pb_2().text_lg().font_weight(FontWeight::MEDIUM).text_color(rgb(SUBTEXT)).child("%"))
                            .into_any_element(),
                    })
                    .child(small(label, color)),
            )
            .into_any_element()
    }
}

fn at(c: Point<Pixels>, r: f32, a: f32) -> Point<Pixels> {
    point(c.x + px(r * a.sin()), c.y - px(r * a.cos()))
}

/// Stroke an arc from angle `from` to `to` (radians, clockwise from the top)
/// with round ends.
fn arc(window: &mut Window, c: Point<Pixels>, r: f32, from: f32, to: f32, width: f32, color: gpui::Rgba) {
    if to - from < 0.001 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(at(c, r, from));
    let n = ((to - from) / 0.04).ceil().max(1.0) as usize;
    for i in 1..=n {
        b.line_to(at(c, r, from + (to - from) * i as f32 / n as f32));
    }
    if let Ok(p) = b.build() {
        window.paint_path(p, color);
    }
    dot(window, at(c, r, from), width / 2.0, color);
    dot(window, at(c, r, to), width / 2.0, color);
}

fn dot(window: &mut Window, c: Point<Pixels>, r: f32, color: gpui::Rgba) {
    let pts: Vec<Point<Pixels>> = (0..28).map(|i| at(c, r, i as f32 / 28.0 * TAU)).collect();
    let mut b = PathBuilder::fill();
    b.add_polygon(&pts, true);
    if let Ok(p) = b.build() {
        window.paint_path(p, color);
    }
}

fn paint_ring(bounds: Bounds<Pixels>, window: &mut Window, shown: f32, color: u32, active: bool, unknown: bool, t: f32) {
    const W: f32 = 14.0;
    let c = bounds.center();
    let r = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0 - W;
    // Track, and a thin halo ring outside it.
    arc(window, c, r, 0.0, TAU - 0.0005, W, rgb(SURFACE_TOP));
    arc(window, c, r + W, 0.0, TAU - 0.0005, 2.0, tint(color, 0x22));
    // A light sweep running around the track while something is going on;
    // faster when there is nothing to measure.
    if active {
        let speed = if unknown { 0.9 } else { 0.45 };
        let head = (t * speed).fract() * TAU;
        let len = 0.9;
        let tail = head - len;
        for k in 0..6 {
            let a = tail + len * k as f32 / 6.0;
            let alpha = 0x10 + (k as u8) * 0x0c;
            arc(window, c, r, a.max(tail), a + len / 6.0, W, tint(color, alpha));
        }
    }
    let end = shown.clamp(0.0, 1.0) * TAU;
    if end > 0.0 {
        arc(window, c, r, 0.0, end, W, rgb(color));
    }
    // Head of the progress: a pulsing glow.
    if active && end > 0.0 {
        let pulse = 0.5 + 0.5 * (t * 4.0).sin();
        let p = at(c, r, end);
        dot(window, p, W * (0.9 + 0.35 * pulse), tint(color, (0x30 as f32 + 0x30 as f32 * pulse) as u8));
        dot(window, p, W * 0.32, rgb(TEXT));
    }
}

