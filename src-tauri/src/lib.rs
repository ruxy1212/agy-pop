pub mod contract;
pub mod focus;
pub mod hook;
pub mod hookcfg;
pub mod ipc;
pub mod server;
pub mod updater;

use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, RunEvent, State};

use crate::contract::UserAction;
use crate::focus::{apply_window_region, focus_window, WindowRegionRect};
use crate::hookcfg::{hook_exe_path, hooks_json_path, install_at, status_at, uninstall_at};
use crate::ipc::ipc_file_path;
use crate::server::{start_ipc_server, CardView, PopState, UiNotifier};
use crate::updater::{check_for_update, start_update, tray_update_label, UpdateInfo};

struct ManagedState(Arc<Mutex<PopState>>);
struct ManagedUpdate(Arc<Mutex<Option<UpdateInfo>>>);

struct TauriUiNotifier {
    app: AppHandle,
}

impl UiNotifier for TauriUiNotifier {
    fn on_cards_changed(&self, cards: Vec<CardView>) {
        let _ = self.app.emit("cards-updated", &cards);
        if let Some(window) = self.app.get_webview_window("main") {
            if cards.is_empty() {
                let _ = window.hide();
            } else {
                position_bottom_right(&window);
                let _ = window.show();
            }
        }
    }
}

fn position_bottom_right(window: &tauri::WebviewWindow) {
    if let Ok(Some(monitor)) = window.primary_monitor()
        && let Ok(outer) = window.outer_size()
    {
        let area = monitor.work_area();
        let margin = 16_i32;
        let x = area.position.x + (area.size.width as i32) - (outer.width as i32) - margin;
        let y = area.position.y + (area.size.height as i32) - (outer.height as i32) - margin;
        let _ = window.set_position(PhysicalPosition::new(
            x.max(area.position.x),
            y.max(area.position.y),
        ));
    }
}

#[tauri::command]
fn get_cards(state: State<'_, ManagedState>) -> Vec<CardView> {
    state.0.lock().unwrap().cards()
}

#[tauri::command]
fn get_available_update(state: State<'_, ManagedUpdate>) -> Option<UpdateInfo> {
    state.0.lock().unwrap().clone()
}

#[tauri::command]
fn trigger_update(app: AppHandle, state: State<'_, ManagedUpdate>) {
    if let Some(info) = state.0.lock().unwrap().clone() {
        start_update(app, info);
    }
}

#[tauri::command]
fn set_window_region(app: AppHandle, rects: Vec<WindowRegionRect>) {
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(windows)]
        if let Ok(hwnd) = window.hwnd() {
            apply_window_region(hwnd.0 as isize, &rects);
        }
        #[cfg(not(windows))]
        let _ = (window, rects);
    }
}

fn emit_and_hide_if_empty(app: &AppHandle, snapshot: &[CardView]) {
    let _ = app.emit("cards-updated", snapshot);
    if snapshot.is_empty()
        && let Some(window) = app.get_webview_window("main")
    {
        let _ = window.hide();
    }
}

#[tauri::command]
fn resolve_approval(
    app: AppHandle,
    state: State<'_, ManagedState>,
    request_id: String,
    action: UserAction,
) {
    let target = if action == UserAction::OpenTerminal {
        state.0.lock().unwrap().take_window_target(&request_id)
    } else {
        None
    };

    if let Some(ref win) = target {
        focus_window(win);
    }

    let snapshot = {
        let mut guard = state.0.lock().unwrap();
        guard.resolve_approval(&request_id, action);
        guard.cards()
    };
    emit_and_hide_if_empty(&app, &snapshot);
}

#[tauri::command]
fn dismiss_completion(app: AppHandle, state: State<'_, ManagedState>, request_id: String) {
    let snapshot = {
        let mut guard = state.0.lock().unwrap();
        guard.remove_card(&request_id);
        guard.cards()
    };
    emit_and_hide_if_empty(&app, &snapshot);
}

#[tauri::command]
fn open_completion_terminal(app: AppHandle, state: State<'_, ManagedState>, request_id: String) {
    let target = state.0.lock().unwrap().take_completion_target(&request_id);
    if let Some(ref win) = target {
        focus_window(win);
    }
    let snapshot = {
        let mut guard = state.0.lock().unwrap();
        guard.remove_card(&request_id);
        guard.cards()
    };
    emit_and_hide_if_empty(&app, &snapshot);
}

fn auto_install_hooks() {
    if let (Ok(hooks_path), Ok(exe)) = (hooks_json_path(), hook_exe_path())
        && exe.exists()
    {
        let _ = install_at(&hooks_path, &exe);
    }
}

fn hooks_are_installed() -> bool {
    if let (Ok(hooks_path), Ok(exe)) = (hooks_json_path(), hook_exe_path()) {
        return status_at(&hooks_path, &exe)
            .map(|s| s.installed)
            .unwrap_or(false);
    }
    false
}

fn spawn_update_check(
    app: AppHandle,
    update_state: Arc<Mutex<Option<UpdateInfo>>>,
    update_item: MenuItem<tauri::Wry>,
    delay_secs: u64,
) {
    std::thread::spawn(move || {
        if delay_secs > 0 {
            std::thread::sleep(std::time::Duration::from_secs(delay_secs));
        }
        if let Some(info) = check_for_update() {
            let label = tray_update_label(&info);
            *update_state.lock().unwrap() = Some(info.clone());
            let _ = update_item.set_text(label);
            let _ = app.emit("update-available", &info);
        }
    });
}

fn setup_tray(
    app: &AppHandle,
    state: Arc<Mutex<PopState>>,
    update_state: Arc<Mutex<Option<UpdateInfo>>>,
) -> tauri::Result<MenuItem<tauri::Wry>> {
    let toggle_item = MenuItem::with_id(app, "toggle_pause", "Pause Popups", true, None::<&str>)?;
    let initial_hook_label = if hooks_are_installed() {
        "Uninstall Antigravity Hooks"
    } else {
        "Install Antigravity Hooks"
    };
    let hooks_item = MenuItem::with_id(app, "toggle_hooks", initial_hook_label, true, None::<&str>)?;
    let update_item = MenuItem::with_id(app, "update_action", "Check for Updates", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle_item, &hooks_item, &update_item, &quit_item])?;

    let toggle_clone = toggle_item.clone();
    let hooks_clone = hooks_item.clone();
    let update_clone = update_item.clone();
    let update_state_for_menu = Arc::clone(&update_state);
    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("agy-pop")
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "toggle_pause" => {
                let paused = {
                    let mut guard = state.lock().unwrap();
                    let next = !guard.is_paused();
                    guard.set_paused(next);
                    next
                };
                let label = if paused {
                    "Resume Popups"
                } else {
                    "Pause Popups"
                };
                let _ = toggle_clone.set_text(label);
            }
            "toggle_hooks" => {
                if let (Ok(hooks_path), Ok(exe)) = (hooks_json_path(), hook_exe_path()) {
                    if hooks_are_installed() {
                        if uninstall_at(&hooks_path).is_ok() {
                            let _ = hooks_clone.set_text("Install Antigravity Hooks");
                        }
                    } else if exe.exists() && install_at(&hooks_path, &exe).is_ok() {
                        let _ = hooks_clone.set_text("Uninstall Antigravity Hooks");
                    }
                }
            }
            "update_action" => {
                let current = update_state_for_menu.lock().unwrap().clone();
                if let Some(info) = current {
                    start_update(app.clone(), info);
                } else {
                    spawn_update_check(
                        app.clone(),
                        Arc::clone(&update_state_for_menu),
                        update_clone.clone(),
                        0,
                    );
                }
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(update_item)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let pop_state = Arc::new(Mutex::new(PopState::new(ipc_file_path())));
    let update_state: Arc<Mutex<Option<UpdateInfo>>> = Arc::new(Mutex::new(None));
    let cleanup_state = Arc::clone(&pop_state);
    let tray_state = Arc::clone(&pop_state);
    let setup_update_state = Arc::clone(&update_state);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(ManagedState(Arc::clone(&pop_state)))
        .manage(ManagedUpdate(Arc::clone(&update_state)))
        .invoke_handler(tauri::generate_handler![
            get_cards,
            get_available_update,
            trigger_update,
            set_window_region,
            resolve_approval,
            dismiss_completion,
            open_completion_terminal
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let notifier = Arc::new(TauriUiNotifier {
                app: app.handle().clone(),
            });
            start_ipc_server(Arc::clone(&pop_state), notifier)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;
            auto_install_hooks();
            let update_item = setup_tray(app.handle(), tray_state, Arc::clone(&setup_update_state))?;
            spawn_update_check(
                app.handle().clone(),
                setup_update_state,
                update_item,
                3,
            );
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focusable(false);
                let _ = window.hide();
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |_app_handle, event| {
        if let RunEvent::Exit = event {
            cleanup_state.lock().unwrap().cleanup_ipc_file();
        }
    });
}
