//! Long press on an app card: a sheet of quick actions.

use super::*;

/// Slide-in time of the sheet.
const SHEET_IN: f32 = 0.24;

impl Yamako {
    /// Put inside an app card: holding a finger on it opens the app's menu.
    /// gpui recognizes the long press (a tap or a scroll otherwise); taking
    /// it here keeps the release from also counting as a tap.
    pub(super) fn hold_area(&self, pkg: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let pkg = pkg.to_string();
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (me, pkg) = (me.clone(), pkg.clone());
                window.on_mouse_event(move |ev: &gpui::LongPressEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Bubble
                        || ev.phase != gpui::TouchPhase::Started
                        || window.default_prevented()
                        || !bounds.contains(&ev.start_position)
                    {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    let pkg = pkg.clone();
                    let _ = me.update(cx, |this, cx| {
                        if this.confirm.is_none() {
                            this.app_menu = Some((pkg, Instant::now()));
                            platform::haptic();
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(super) fn app_menu_sheet(&self, pkg: &str, since: Instant, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(app) = self.library.app(pkg) else {
            return div().into_any_element();
        };
        // Slide up and fade the scrim in.
        let t = (since.elapsed().as_secs_f32() / SHEET_IN).min(1.0);
        if t < 1.0 {
            window.request_animation_frame();
        }
        let ease = 1.0 - (1.0 - t).powi(3);
        let installed = app.installed_version.is_some();
        let auto = app.auto.enabled.unwrap_or(self.settings.auto_repatch);
        let update = match self.status_of(pkg) {
            Some(AppStatus::AppUpdate { to, .. }) => Some(format!("Update to {to}")),
            Some(AppStatus::PatchUpdate { .. }) => Some("Patch with the new patches".to_string()),
            Some(AppStatus::NotInstalled { .. }) => Some("Patch & install".to_string()),
            _ => None,
        };
        let version = app.installed_version.clone().unwrap_or_else(|| "Not installed".into());

        let item = |id: &'static str, name: &str, label: String, color: u32, f: Box<dyn Fn(&mut Self, &mut Context<Self>)>| {
            div()
                .id(id)
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap_4()
                .px_4()
                .h(px(54.0))
                .rounded(px(16.0))
                .child(icon(name, 22.0, color))
                .child(div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(if color == RED { RED } else { TEXT })).child(label))
                .child(ink(16.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app_menu = None;
                    f(this, cx);
                    cx.notify();
                }))
        };

        let p = pkg.to_string();
        let mut list = div().w_full().flex().flex_col();
        if installed {
            let p = p.clone();
            list = list.child(item("menu-open", "open", "Open app".into(), ACCENT, Box::new(move |_, _| {
                platform::launch(&p);
            })));
        }
        if let Some(label) = update {
            let p = p.clone();
            list = list.child(item("menu-update", "update", label, ACCENT, Box::new(move |this, cx| {
                let p = p.clone();
                this.after_ripple(cx, move |this, _| {
                    this.load_details(&p);
                    this.go(Screen::App(p));
                });
            })));
        }
        {
            let p = p.clone();
            list = list.child(item("menu-page", "apps", "Patches and versions".into(), ACCENT, Box::new(move |this, cx| {
                let p = p.clone();
                this.after_ripple(cx, move |this, _| {
                    this.load_details(&p);
                    this.go(Screen::App(p));
                });
            })));
        }
        {
            let p = p.clone();
            let label = if auto { "Turn off automatic updates" } else { "Update automatically" };
            list = list.child(item("menu-auto", "refresh", label.into(), ACCENT, Box::new(move |this, _| {
                let on = !auto;
                this.update_app(&p, move |a| a.auto.enabled = Some(on));
                this.toast(if on { "Updates automatically" } else { "Automatic updates off" }, false);
            })));
        }
        if installed {
            let p1 = p.clone();
            list = list.child(item("menu-info", "info", "App info".into(), ACCENT, Box::new(move |_, _| {
                platform::open_package_settings(&p1);
            })));
            let p2 = p.clone();
            list = list.child(item("menu-uninstall", "delete", "Uninstall".into(), RED, Box::new(move |_, _| {
                platform::uninstall(&p2);
            })));
        }
        list = list.child(item("menu-remove", "close", "Remove from Yamako".into(), RED, Box::new(move |this, _| {
            this.confirm = Some(Confirm::RemoveApp(p.clone()));
        })));

        let sheet = div()
            .id("app-menu")
            .w_full()
            .relative()
            .top(px(320.0 * (1.0 - ease)))
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_3()
            .pb(px(self.safe_bottom + 12.0))
            .rounded_t(px(28.0))
            .bg(rgb(SURFACE))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().w_full().flex().justify_center().child(div().w(px(36.0)).h(px(4.0)).rounded_full().bg(rgb(SURFACE_TOP))))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(app_icon(self.icon_for(pkg, &app.label, None), 48.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).truncate().child(app.label.clone()))
                            .child(small(version, SUBTEXT)),
                    ),
            )
            .child(divider())
            .child(list);
        div()
            .id("app-menu-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(tint(0x000000, (0xa0 as f32 * ease) as u8))
            .occlude()
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_menu = None;
                cx.notify();
            }))
            .child(sheet)
            .into_any_element()
    }
}
