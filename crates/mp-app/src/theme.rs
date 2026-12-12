//! Colors and reusable UI pieces (dark Material-3-ish look).

use std::path::PathBuf;

use gpui::{
    div, img, prelude::*, px, rgb, rgba, svg, AnyElement, ClickEvent, Div, ElementId, FontWeight, ObjectFit,
    SharedString, Stateful, Window,
};

pub const BG: u32 = 0x100e16;
pub const SURFACE: u32 = 0x19161f;
pub const SURFACE_HI: u32 = 0x231f2c;
pub const SURFACE_TOP: u32 = 0x2d2838;
pub const BORDER: u32 = 0x2f2a3a;
pub const TEXT: u32 = 0xf0ecf7;
pub const SUBTEXT: u32 = 0xa69fb7;
pub const MUTED: u32 = 0x766e88;
pub const ACCENT: u32 = 0xc9b3ff;
pub const ACCENT_CONTAINER: u32 = 0x3d2a6b;
pub const ON_ACCENT: u32 = 0x250f57;
pub const GREEN: u32 = 0x74d69a;
pub const YELLOW: u32 = 0xf2c66d;
pub const RED: u32 = 0xff8080;

/// `rgb` with alpha 0..=255.
pub fn tint(color: u32, alpha: u8) -> gpui::Rgba {
    rgba((color << 8) | alpha as u32)
}

pub fn icon(name: &str, size: f32, color: u32) -> impl IntoElement {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(rgb(color))
}

pub fn section(title: impl Into<SharedString>) -> Div {
    let title: SharedString = title.into();
    div()
        .relative()
        .children(spot(&title, 12.0, 0.0))
        .px_1()
        .pt_3()
        .pb_1()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(SUBTEXT))
        .child(title)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().text_base().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(text.into())
}

pub fn sub(text: impl Into<SharedString>) -> Div {
    div().text_sm().text_color(rgb(SUBTEXT)).child(text.into())
}

pub fn small(text: impl Into<SharedString>, color: u32) -> Div {
    div().text_xs().text_color(rgb(color)).child(text.into())
}

/// Soft tinted pill.
pub fn chip(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .bg(tint(color, 0x26))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(text.into())
}

/// Chip with a leading icon.
pub fn icon_chip(name: &str, text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_full()
        .bg(rgb(SURFACE_HI))
        .child(icon(name, 14.0, color))
        .child(div().text_xs().text_color(rgb(TEXT)).child(text.into()))
}

/// Where an app icon comes from.
#[derive(Clone)]
pub enum IconSrc {
    File(PathBuf),
    /// No image yet: a colored letter tile.
    Letter(String, u32),
}

const TILE_COLORS: [u32; 8] = [0x7c5cf6, 0x34a37a, 0xd9704a, 0xa060d8, 0xd8a03a, 0x3a9fd8, 0xd8507a, 0x6a8a3a];

pub fn letter_icon(label: &str, package: &str) -> IconSrc {
    let letter = label.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
    let h = package.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    IconSrc::Letter(letter, TILE_COLORS[(h as usize) % TILE_COLORS.len()])
}

pub fn app_icon(src: IconSrc, size: f32) -> AnyElement {
    let radius = px(size * 0.26);
    match src {
        IconSrc::File(path) => div()
            .size(px(size))
            .flex_none()
            .rounded(radius)
            .overflow_hidden()
            .bg(rgb(SURFACE_HI))
            .child(img(path).size(px(size)).rounded(radius).object_fit(ObjectFit::Cover))
            .into_any_element(),
        IconSrc::Letter(l, color) => div()
            .size(px(size))
            .flex_none()
            .rounded(radius)
            .bg(rgb(color))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(0xffffff))
            .font_weight(FontWeight::BOLD)
            .when(size >= 56.0, |d| d.text_2xl())
            .when(size < 56.0, |d| d.text_lg())
            .child(l)
            .into_any_element(),
    }
}

/// Filled (primary) or tonal button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(44.0))
        .px_5()
        .rounded_full()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .flex_row()
        .gap_2()
        .items_center()
        .justify_center()
        .child(label.into());
    let styled = if primary {
        base.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT))
    } else {
        base.bg(rgb(SURFACE_HI)).text_color(rgb(TEXT))
    };
    styled.child(ink(999.0)).on_click(on_click)
}

/// An icon with a label under it, for fixed bottom bars.
pub fn bar_tile(
    id: impl Into<ElementId>,
    name: &str,
    label: impl Into<SharedString>,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(64.0))
        .h(px(52.0))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .rounded(px(16.0))
        .child(icon(name, 22.0, color))
        .child(div().text_xs().text_color(rgb(color)).child(label.into()))
        .child(ink(16.0)).on_click(on_click)
}

/// Round icon-only button.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &str,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(44.0))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, 24.0, color))
        .child(ink(999.0)).on_click(on_click)
}

/// Material switch.
pub fn switch(on: bool) -> Div {
    div()
        .w(px(48.0))
        .h(px(28.0))
        .flex_none()
        .rounded_full()
        .p(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .when(on, |d| d.bg(rgb(ACCENT)).justify_end())
        .when(!on, |d| d.bg(rgb(SURFACE_TOP)).justify_start())
        .child(div().size(px(20.0)).rounded_full().bg(rgb(if on { ON_ACCENT } else { MUTED })))
}

/// A settings row: title + description on the left, a value (text or element) on the right.
pub fn row(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    value: impl IntoElement,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let desc: SharedString = desc.into();
    let name: SharedString = name.into();
    div()
        .id(id)
        .relative()
        .children(spot(&name, 16.0, 12.0))
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .py_3()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1().min_w(px(0.0))
                .gap(px(2.0))
                .child(div().text_base().text_color(rgb(TEXT)).child(name))
                .when(!desc.is_empty(), |d| d.child(div().text_xs().text_color(rgb(SUBTEXT)).child(desc))),
        )
        .child(value)
        .child(ink(16.0)).on_click(on_click)
        .into_any_element()
}

pub fn value_text(text: impl Into<SharedString>) -> Div {
    div().flex_none().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(ACCENT)).child(text.into())
}

pub fn divider() -> Div {
    div().h(px(1.0)).w_full().bg(rgb(BORDER))
}

pub fn progress_bar(fraction: f32) -> Div {
    let f = fraction.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(8.0))
        .rounded_full()
        .bg(rgb(SURFACE_TOP))
        .child(div().h_full().rounded_full().bg(rgb(ACCENT)).w(gpui::relative(f)))
}

pub fn human_bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if n as f64 >= MB {
        format!("{:.1} MB", n as f64 / MB)
    } else {
        format!("{} KB", n / 1024)
    }
}

/// "4.5" for ratings.
pub fn rating_text(r: f32) -> String {
    format!("{:.1}", r)
}

// ── Touch ripple ─────────────────────────────────────────────────────────

use gpui::{point, Bounds, DispatchPhase, LongPressEvent, MouseDownEvent, MouseUpEvent, PathBuilder, Pixels, Point, ScrollEvent, TouchDragEvent, TouchPhase};
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// The press being shown: on which element (its bounds), where, and when.
struct Press {
    bounds: Bounds<Pixels>,
    at: Point<Pixels>,
    start: Instant,
    released: Option<Instant>,
    /// Turned into a scroll: fade out fast.
    cancelled: bool,
}

thread_local! {
    static PRESS: RefCell<Option<Press>> = const { RefCell::new(None) };
}

/// Time for the ripple to cover the element.
const GROW: f32 = 0.32;
/// Time to fade out after the finger lifts.
const FADE: f32 = 0.28;

/// Material-style ripple; add it as the element's last child. Clipped to the
/// element's rounded shape (`radius` over half the height makes a pill).
pub fn ink(radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // On a touch screen a tap only arrives (as mouse down + up) when
            // the finger lifts; the moment it lands is the touch-drag offer
            // gpui makes to every element. Start the ripple there.
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match ev.phase {
                    TouchPhase::Started => {
                        if press(bounds, ev.start_position, false) {
                            window.refresh();
                        }
                    }
                    // Someone took the touch as a drag (a reorder grip).
                    _ => release(true),
                }
            });
            // A mouse (desktop), or a tap whose landing we missed.
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && press(bounds, ev.position, true) {
                    window.refresh();
                }
            });
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble {
                    release(false);
                    window.refresh();
                }
            });
            // The finger moved on: it's a scroll, not a press.
            window.on_mouse_event(|ev: &ScrollEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && ev.touch_phase == TouchPhase::Started {
                    release(true);
                    window.refresh();
                }
            });
            window.on_mouse_event(|ev: &LongPressEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && matches!(ev.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    release(false);
                    window.refresh();
                }
            });
            paint_press(bounds, radius, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A press at `at` on the element at `bounds`; the smallest element under the finger wins.
/// `tap`: a mouse down, which also ends a touch tap that already started a ripple.
fn press(bounds: Bounds<Pixels>, at: Point<Pixels>, tap: bool) -> bool {
    if !bounds.contains(&at) {
        return false;
    }
    PRESS.with(|p| {
        let mut p = p.borrow_mut();
        if let Some(x) = p.as_ref() {
            let held = x.released.is_none();
            if tap && held && x.bounds.contains(&at) {
                return false;
            }
            let same_touch = held && x.start.elapsed() < Duration::from_millis(40);
            if same_touch && area(bounds) >= area(x.bounds) {
                return false;
            }
        }
        *p = Some(Press { bounds, at, start: Instant::now(), released: None, cancelled: false });
        true
    })
}

fn area(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.width) * f32::from(b.size.height)
}

fn release(cancel: bool) {
    PRESS.with(|p| {
        if let Some(x) = p.borrow_mut().as_mut() {
            if x.released.is_none() {
                x.released = Some(Instant::now());
                x.cancelled = cancel;
            }
        }
    });
}

fn paint_press(bounds: Bounds<Pixels>, radius: f32, window: &mut Window) {
    let state = PRESS.with(|p| {
        let p = p.borrow();
        let x = p.as_ref().filter(|x| x.bounds == bounds)?;
        let grow = (x.start.elapsed().as_secs_f32() / GROW).min(1.0);
        let fade = match x.released {
            None => 0.0,
            Some(r) => {
                // A quick tap still shows the ripple growing before it fades.
                let (wait, len) = if x.cancelled { (0.0, 0.12) } else { (0.12, FADE) };
                let from = r.max(x.start + Duration::from_secs_f32(wait));
                (Instant::now().saturating_duration_since(from).as_secs_f32() / len).min(1.0)
            }
        };
        Some((x.at, grow, fade))
    });
    let Some((at, grow, fade)) = state else { return };
    if fade >= 1.0 {
        PRESS.with(|p| *p.borrow_mut() = None);
        return;
    }
    window.request_animation_frame();
    let grow = 1.0 - (1.0 - grow).powi(3);
    let (x0, y0) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (ax, ay) = (f32::from(at.x), f32::from(at.y));
    // Far enough to reach the farthest corner.
    let reach = [(x0, y0), (x0 + w, y0), (x0, y0 + h), (x0 + w, y0 + h)]
        .iter()
        .map(|(cx, cy)| (cx - ax).hypot(cy - ay))
        .fold(0.0, f32::max);
    let r = reach * (0.2 + 0.8 * grow);
    let circle: Vec<(f32, f32)> = (0..48)
        .map(|i| {
            let a = i as f32 / 48.0 * std::f32::consts::TAU;
            (ax + r * a.cos(), ay + r * a.sin())
        })
        .collect();
    let shape = rounded_rect(x0, y0, w, h, radius.min(w / 2.0).min(h / 2.0));
    let clipped = clip(&circle, &shape);
    if clipped.len() < 3 {
        return;
    }
    let alpha = (0x30 as f32 * (1.0 - fade)) as u8;
    let pts: Vec<Point<Pixels>> = clipped.iter().map(|(x, y)| point(px(*x), px(*y))).collect();
    let mut b = PathBuilder::fill();
    b.add_polygon(&pts, true);
    if let Ok(path) = b.build() {
        window.paint_path(path, tint(TEXT, alpha));
    }
}

/// Outline of a rounded rectangle, clockwise on screen (y down).
fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::new();
    let corners = [
        (x + w - r, y + r, -90.0f32),
        (x + w - r, y + h - r, 0.0),
        (x + r, y + h - r, 90.0),
        (x + r, y + r, 180.0),
    ];
    for (cx, cy, start) in corners {
        for i in 0..=6 {
            let a = (start + 90.0 * i as f32 / 6.0).to_radians();
            pts.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    pts
}

/// Part of `subject` inside the convex polygon `clip` (Sutherland–Hodgman);
/// both go the same way round.
fn clip(subject: &[(f32, f32)], clip: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let cross = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        if (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3 {
            continue;
        }
        let input = std::mem::take(&mut out);
        if input.is_empty() {
            break;
        }
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (cp, cq) = (cross(a, b, p), cross(a, b, q));
            if cp >= 0.0 {
                out.push(p);
            }
            if (cp >= 0.0) != (cq >= 0.0) {
                let t = cp / (cp - cq);
                out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
    }
    out
}

// ── Spotlight: scroll to a setting and flash it ─────────────────────────────

struct Spot {
    key: String,
    at: Instant,
    scroll: gpui::ScrollHandle,
    scrolled: bool,
}

thread_local! {
    static SPOT: RefCell<Option<Spot>> = const { RefCell::new(None) };
}

const SPOT_LEN: f32 = 2.0;

/// Scroll the page of `scroll` to the element marked with `key` and flash it.
pub fn spotlight(key: impl Into<String>, scroll: gpui::ScrollHandle) {
    SPOT.with(|s| *s.borrow_mut() = Some(Spot { key: key.into(), at: Instant::now(), scroll, scrolled: false }));
}

/// Overlay for a `.relative()` element named `key`; empty unless it's the spotlight.
pub fn spot(key: &str, radius: f32, pad_x: f32) -> Option<AnyElement> {
    let on = SPOT.with(|s| s.borrow().as_ref().is_some_and(|s| s.key == key && s.at.elapsed().as_secs_f32() < SPOT_LEN + 1.0));
    on.then(|| {
        gpui::canvas(|_, _, _| (), move |bounds, _, window, _| paint_spot(bounds, radius, pad_x, window))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element()
    })
}

fn paint_spot(bounds: Bounds<Pixels>, radius: f32, pad_x: f32, window: &mut Window) {
    let alpha = SPOT.with(|s| {
        let mut s = s.borrow_mut();
        let spot = s.as_mut()?;
        if !spot.scrolled {
            let view = spot.scroll.bounds();
            if f32::from(view.size.height) > 0.0 {
                let offset = spot.scroll.offset();
                let max = f32::from(spot.scroll.max_offset().y);
                // Put it a quarter of the way down the page.
                let want = f32::from(bounds.top() - view.top()) - f32::from(view.size.height) * 0.25;
                let y = (f32::from(offset.y) - want).clamp(-max, 0.0);
                spot.scroll.set_offset(point(offset.x, px(y)));
                spot.scrolled = true;
                spot.at = Instant::now();
            }
            return Some(0.0);
        }
        let t = spot.at.elapsed().as_secs_f32() - 0.15;
        if t >= SPOT_LEN {
            *s = None;
            return None;
        }
        let rise = (t / 0.25).clamp(0.0, 1.0);
        let fall = ((SPOT_LEN - t) / 0.6).clamp(0.0, 1.0);
        Some(rise.min(fall))
    });
    let Some(alpha) = alpha else { return };
    window.request_animation_frame();
    if alpha <= 0.0 {
        return;
    }
    let area = Bounds::new(
        point(bounds.origin.x - px(pad_x), bounds.origin.y),
        gpui::size(bounds.size.width + px(pad_x * 2.0), bounds.size.height),
    );
    window.paint_quad(gpui::fill(area, tint(ACCENT, (0x40 as f32 * alpha) as u8)).corner_radii(px(radius)));
}

/// Scroll only along the axis a swipe starts on, so a sideways swipe doesn't
/// scroll a vertical list.
pub fn lock_axis<E: Styled>(mut e: E) -> E {
    e.style().restrict_scroll_to_axis = Some(true);
    e
}
