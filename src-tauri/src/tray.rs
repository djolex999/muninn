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

/// Centre the popover horizontally under the tray icon, clamped to the monitor.
fn place_under_tray(window: &WebviewWindow, tray_rect: Rect) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let icon_pos = tray_rect.position.to_physical::<f64>(scale);
    let icon_size = tray_rect.size.to_physical::<f64>(scale);
    let Ok(win_size) = window.outer_size() else {
        return;
    };
    let win_w = f64::from(win_size.width);

    let mut x = icon_pos.x + icon_size.width / 2.0 - win_w / 2.0;
    if let Ok(Some(monitor)) = window.current_monitor() {
        let left = f64::from(monitor.position().x);
        let right = left + f64::from(monitor.size().width);
        x = x.clamp(left + 8.0, (right - win_w - 8.0).max(left + 8.0));
    }
    let y = icon_pos.y + icon_size.height + 4.0;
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

    #[test]
    fn the_dot_matches_the_real_idle_icon_size() {
        let idle = idle_icon().unwrap();
        let buf = red_dot_rgba(idle.width(), idle.height());
        assert_eq!(buf.len(), (idle.width() * idle.height() * 4) as usize);
    }
}
