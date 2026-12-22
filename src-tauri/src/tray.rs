use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::image::Image;
use tauri::menu::MenuBuilder;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, Rect, WebviewWindow, WindowEvent};

use crate::windows::{self, AppWindow};

pub const POPOVER_LABEL: &str = "popover";
const TRAY_ID: &str = "main";
const MENU_MEETINGS: &str = "menu-meetings";
const MENU_SETTINGS: &str = "menu-settings";
const MENU_QUIT: &str = "menu-quit";
const MENU_RECOVER: &str = "menu-recover";

fn open_window_or_log(app: &AppHandle, which: AppWindow) {
    if let Err(e) = windows::open(app, which) {
        eprintln!("could not open the {} window: {e}", which.label());
    }
}

/// Clicking the tray icon while the popover is open first blurs (hides) it, then fires the
/// click. Without this guard the click would immediately reopen it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

#[derive(Default)]
struct PopoverState {
    hidden_at: Mutex<Option<Instant>>,
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    app.manage(PopoverState::default());

    let popover = app
        .get_webview_window(POPOVER_LABEL)
        .expect("popover window is declared in tauri.conf.json");

    let hide_target = popover.clone();
    popover.on_window_event(move |event| {
        if let WindowEvent::Focused(false) = event {
            let _ = hide_target.hide();
            if let Some(state) = hide_target.try_state::<PopoverState>() {
                if let Ok(mut at) = state.hidden_at.lock() {
                    *at = Some(Instant::now());
                }
            }
        }
    });

    let icon = idle_icon()?;
    // Right click: Meetings, Settings, Quit. Left click still opens the popover.
    let menu = MenuBuilder::new(app)
        .text(MENU_MEETINGS, "Meetings")
        .text(MENU_SETTINGS, "Settings…")
        .text(MENU_RECOVER, "Make a note from a recording…")
        .separator()
        .text(MENU_QUIT, "Quit Muninn")
        .build()?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .icon_as_template(true)
        .tooltip("Muninn")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_MEETINGS => open_window_or_log(app, AppWindow::Meetings),
            MENU_SETTINGS => open_window_or_log(app, AppWindow::Settings),
            MENU_RECOVER => crate::controller::pick_recording(app),
            MENU_QUIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                toggle_popover(tray.app_handle(), rect);
            }
        })
        .build(app)?;
    Ok(())
}

fn idle_icon() -> tauri::Result<Image<'static>> {
    Image::from_bytes(include_bytes!("../icons/tray-idle.png"))
}

/// A solid dot (`#D92D20`) on a transparent `width` x `height` RGBA buffer. The diameter is 70%
/// of the shorter side, centred.
pub fn red_dot_rgba(width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as f32, height as f32);
    let radius = w.min(h) * 0.35;
    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - w / 2.0;
            let dy = y as f32 + 0.5 - h / 2.0;
            if dx * dx + dy * dy <= radius * radius {
                let i = ((y * width + x) as usize) * 4;
                buf[i..i + 4].copy_from_slice(&[0xD9, 0x2D, 0x20, 0xFF]);
            }
        }
    }
    buf
}

/// Red dot while recording (not a template, so macOS keeps the colour), the normal template
/// icon when idle. Failures are logged: a cosmetic problem must not break a recording.
pub fn set_recording(app: &AppHandle, recording: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let result = if recording {
        idle_icon().and_then(|idle| {
            let dot = Image::new_owned(red_dot_rgba(idle.width(), idle.height()), idle.width(), idle.height());
            tray.set_icon(Some(dot))?;
            tray.set_icon_as_template(false)?;
            tray.set_tooltip(Some("Muninn, recording"))
        })
    } else {
        idle_icon().and_then(|idle| {
            tray.set_icon(Some(idle))?;
            tray.set_icon_as_template(true)?;
            tray.set_tooltip(Some("Muninn"))
        })
    };
    if let Err(e) = result {
        eprintln!("could not update the tray icon: {e}");
    }
}

fn toggle_popover(app: &AppHandle, tray_rect: Rect) {
    let Some(window) = app.get_webview_window(POPOVER_LABEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        return;
    }
    let just_hidden = app
        .try_state::<PopoverState>()
        .and_then(|s| s.hidden_at.lock().ok().and_then(|at| *at))
        .is_some_and(|at| at.elapsed() < REOPEN_GUARD);
    if just_hidden {
        return;
    }
    place_under_tray(&window, tray_rect);
    let _ = window.show();
    let _ = window.set_focus();
}

/// Shows and focuses the popover under the tray icon (the prompt's "Ask and record" uses this).
/// Without a known icon position the popover keeps where it last was.
pub fn show_popover(app: &AppHandle) {
    let Some(window) = app.get_webview_window(POPOVER_LABEL) else {
        return;
    };
    if let Some(rect) = app.tray_by_id(TRAY_ID).and_then(|t| t.rect().ok().flatten()) {
        place_under_tray(&window, rect);
    }
    let _ = window.show();
    let _ = window.set_focus();
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PxRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

const POPOVER_GAP: f64 = 4.0;
const POPOVER_EDGE: f64 = 8.0;

/// Where the popover's top-left corner goes: centred on the tray icon, below it (macOS menu bar,
/// a top taskbar) or above it when the icon sits in the lower half of its monitor (a Windows
/// taskbar at the bottom), clamped to `monitor` on both axes. Without a monitor the horizontal
/// centring and the "below" placement are used unclamped, as before.
fn popover_position(icon: PxRect, win_w: f64, win_h: f64, monitor: Option<PxRect>) -> (f64, f64) {
    let mut x = icon.x + icon.w / 2.0 - win_w / 2.0;
    let mut y = icon.y + icon.h + POPOVER_GAP;
    if let Some(m) = monitor {
        let in_lower_half = icon.y + icon.h / 2.0 > m.y + m.h / 2.0;
        if in_lower_half {
            y = icon.y - win_h - POPOVER_GAP;
        }
        let (left, right) = (m.x, m.x + m.w);
        let (top, bottom) = (m.y, m.y + m.h);
        x = x.clamp(left + POPOVER_EDGE, (right - win_w - POPOVER_EDGE).max(left + POPOVER_EDGE));
        y = y.clamp(top + POPOVER_EDGE, (bottom - win_h - POPOVER_EDGE).max(top + POPOVER_EDGE));
    }
    (x, y)
}

/// The area the popover may use: the whole monitor on macOS (unchanged), the work area (monitor
/// minus the taskbar) on Windows so the popover never covers the taskbar.
fn monitor_bounds(monitor: &tauri::Monitor) -> PxRect {
    #[cfg(windows)]
    let (pos, size) = (monitor.work_area().position, monitor.work_area().size);
    #[cfg(not(windows))]
    let (pos, size) = (*monitor.position(), *monitor.size());
    PxRect { x: f64::from(pos.x), y: f64::from(pos.y), w: f64::from(size.width), h: f64::from(size.height) }
}

/// Centre the popover horizontally on the tray icon, below it or (bottom taskbar) above it,
/// clamped to the monitor.
fn place_under_tray(window: &WebviewWindow, tray_rect: Rect) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let icon_pos = tray_rect.position.to_physical::<f64>(scale);
    let icon_size = tray_rect.size.to_physical::<f64>(scale);
    let Ok(win_size) = window.outer_size() else {
        return;
    };
    let icon = PxRect { x: icon_pos.x, y: icon_pos.y, w: icon_size.width, h: icon_size.height };
    let monitor = window.current_monitor().ok().flatten().map(|m| monitor_bounds(&m));
    let (x, y) = popover_position(icon, f64::from(win_size.width), f64::from(win_size.height), monitor);
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], w: u32, x: u32, y: u32) -> &[u8] {
        let i = ((y * w + x) as usize) * 4;
        &buf[i..i + 4]
    }

    #[test]
    fn red_dot_has_the_right_length_a_red_centre_and_clear_corners() {
        let (w, h) = (44, 44);
        let buf = red_dot_rgba(w, h);
        assert_eq!(buf.len(), 44 * 44 * 4);
        assert_eq!(pixel(&buf, w, w / 2, h / 2), [0xD9, 0x2D, 0x20, 0xFF]);
        assert_eq!(pixel(&buf, w, 0, 0)[3], 0);
        assert_eq!(pixel(&buf, w, w - 1, h - 1)[3], 0);
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> PxRect {
        PxRect { x, y, w, h }
    }

    // A 2x Retina screen: 2880x1800 px, menu bar icon 44x44 px at the top, popover 720x1080 px.
    #[test]
    fn macos_menu_bar_icon_opens_the_popover_below_and_centred() {
        let mac = rect(0.0, 0.0, 2880.0, 1800.0);
        let icon = rect(2000.0, 4.0, 44.0, 44.0);
        // x: 2000 + 22 - 360 = 1662; y: 4 + 44 + 4 = 52 (what the old code computed).
        assert_eq!(popover_position(icon, 720.0, 1080.0, Some(mac)), (1662.0, 52.0));
    }

    #[test]
    fn macos_icon_at_the_right_edge_is_clamped_in_x_only() {
        let mac = rect(0.0, 0.0, 2880.0, 1800.0);
        let icon = rect(2800.0, 4.0, 44.0, 44.0);
        assert_eq!(popover_position(icon, 720.0, 1080.0, Some(mac)), (2880.0 - 720.0 - 8.0, 52.0));
    }

    #[test]
    fn no_monitor_means_no_clamping_and_below() {
        let icon = rect(100.0, 4.0, 44.0, 44.0);
        assert_eq!(popover_position(icon, 720.0, 1080.0, None), (100.0 + 22.0 - 360.0, 52.0));
    }

    #[test]
    fn bottom_taskbar_icon_opens_the_popover_above() {
        // 1920x1080 monitor, work area 1920x1040 (taskbar 40 px), icon 24x24 in the taskbar.
        let work = rect(0.0, 0.0, 1920.0, 1040.0);
        let icon = rect(1700.0, 1048.0, 24.0, 24.0);
        // x: 1700 + 12 - 180 = 1532; y: 1048 - 540 - 4 = 504, held 8 px above the work area edge (1040): 492.
        assert_eq!(popover_position(icon, 360.0, 540.0, Some(work)), (1532.0, 492.0));
    }

    #[test]
    fn bottom_taskbar_popover_is_clamped_to_the_top_and_the_right() {
        let work = rect(0.0, 0.0, 1920.0, 1040.0);
        // Icon far right and a window taller than the room above it.
        let icon = rect(1890.0, 1048.0, 24.0, 24.0);
        let (x, y) = popover_position(icon, 360.0, 1100.0, Some(work));
        assert_eq!(x, 1920.0 - 360.0 - 8.0);
        assert_eq!(y, 8.0);
    }

    #[test]
    fn a_second_monitor_with_an_offset_is_clamped_to_its_own_bounds() {
        // Monitor to the left of the primary: x from -1920, taskbar at its bottom.
        let work = rect(-1920.0, 0.0, 1920.0, 1040.0);
        let icon = rect(-1900.0, 1048.0, 24.0, 24.0);
        let (x, y) = popover_position(icon, 360.0, 540.0, Some(work));
        assert_eq!(x, -1920.0 + 8.0);
        assert_eq!(y, 492.0);
    }

    #[test]
    fn a_top_taskbar_on_windows_opens_below() {
        let work = rect(0.0, 40.0, 1920.0, 1040.0);
        let icon = rect(1700.0, 8.0, 24.0, 24.0);
        // 8 + 24 + 4 = 36 would overlap the taskbar, so it is pushed to the work area's top + 8.
        assert_eq!(popover_position(icon, 360.0, 540.0, Some(work)), (1532.0, 48.0));
    }

    #[test]
    fn the_dot_matches_the_real_idle_icon_size() {
        let idle = idle_icon().unwrap();
        let buf = red_dot_rgba(idle.width(), idle.height());
        assert_eq!(buf.len(), (idle.width() * idle.height() * 4) as usize);
    }
}
