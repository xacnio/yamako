//! Pull down on Home to check for updates.

use gpui::{div, prelude::*, px, rgb, svg, AnyElement, Context, ScrollEvent, ScrollSource, SharedString, TouchPhase, Window};

use super::{Screen, Yamako};
use crate::theme::*;

/// Pull distance that triggers a check.
const TRIGGER: f32 = 72.0;
const MAX: f32 = 120.0;
const SIZE: f32 = 40.0;

impl Yamako {
    pub(super) fn on_pull(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        if ev.source != ScrollSource::Touch || self.screen != Screen::Home {
            return;
        }
        let dy = f32::from(ev.delta.pixel_delta(px(20.0)).y);
        let at_top = f32::from(self.scroll_handle().offset().y) >= -0.5;
        match ev.touch_phase {
            TouchPhase::Started => {
                self.pull = (at_top && !self.checking).then_some(dy.max(0.0) * 0.5);
            }
            TouchPhase::Moved => {
                if let Some(pull) = self.pull {
                    let next = if at_top || dy < 0.0 { (pull + dy * 0.5).clamp(0.0, MAX) } else { pull };
                    self.pull = Some(next);
                    cx.notify();
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self.pull.take().is_some_and(|p| p >= TRIGGER) && ev.touch_phase == TouchPhase::Ended {
                    platform_haptic();
                    self.check();
                }
                cx.notify();
            }
        }
    }

    /// Spinner while pulling or checking.
    pub(super) fn pull_indicator(&self, window: &mut Window) -> Option<AnyElement> {
        if self.screen != Screen::Home {
            return None;
        }
        let pull = self.pull.filter(|p| *p > 1.0);
        let (top, angle, alpha) = match pull {
            Some(p) => (p - SIZE, p / TRIGGER * 300.0, (p / TRIGGER).min(1.0)),
            None if self.checking => {
                window.request_animation_frame();
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                (16.0, (ms % 900) as f32 / 900.0 * 360.0, 1.0)
            }
            None => return None,
        };
        let ready = pull.is_some_and(|p| p >= TRIGGER) || self.checking;
        Some(
            div()
                .absolute()
                .top(px(top.max(-SIZE)))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .size(px(SIZE))
                        .rounded_full()
                        .bg(rgb(SURFACE_TOP))
                        .shadow_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(alpha)
                        .child(
                            svg()
                                .path(SharedString::from("icons/refresh.svg"))
                                .size(px(22.0))
                                .text_color(rgb(if ready { ACCENT } else { SUBTEXT }))
                                .with_transformation(gpui::Transformation::rotate(gpui::radians(angle.to_radians()))),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn platform_haptic() {
    crate::platform::haptic();
}
