use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::image::Image;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, Rect, WebviewWindow, WindowEvent};

pub const POPOVER_LABEL: &str = "popover";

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

    let icon = Image::from_bytes(include_bytes!("../icons/tray-idle.png"))?;
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .icon_as_template(true)
        .tooltip("Muninn")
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
