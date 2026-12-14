mod autostart;
mod cockpit;
mod codex;
mod colab;
mod commands;
mod cred;
mod model;
mod oauth;
mod qoder;
mod quota;
mod single_instance;
mod stats;
mod store;
mod tray;
mod util;
mod vault;
mod workbuddy;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};
use std::time::Duration;
use tauri::{LogicalSize, Manager};

struct WindowTracker {
    ready: AtomicBool,
    gen: AtomicU64,
    state: Mutex<model::WindowState>,
}

impl WindowTracker {
    fn new(initial: model::WindowState) -> Self {
        Self {
            ready: AtomicBool::new(false),
            gen: AtomicU64::new(0),
            state: Mutex::new(initial),
        }
    }

    fn set_ready(&self, state: model::WindowState) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = state;
        }
        self.ready.store(true, Ordering::SeqCst);
    }

    fn on_resize(&self, width: f64, height: f64, maximized: bool) -> Option<(u64, model::WindowState)> {
        if !self.ready.load(Ordering::SeqCst) {
            return None;
        }
        let mut guard = self.state.lock().ok()?;
        let mut next = guard.clone();
        next.maximized = maximized;
        if !maximized {
            if !width.is_finite()
                || !height.is_finite()
                || width < model::MIN_WINDOW_WIDTH
                || height < model::MIN_WINDOW_HEIGHT
            {
                return None;
            }
            next.width = width.round();
            next.height = height.round();
        }
        if next == *guard {
            return None;
        }
        *guard = next.clone();
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        Some((gen, next))
    }

    fn snapshot(&self) -> Option<model::WindowState> {
        if !self.ready.load(Ordering::SeqCst) {
            return None;
        }
        self.state.lock().ok().map(|s| s.clone())
    }
}

fn clamp_window_size(window: &tauri::WebviewWindow, width: f64, height: f64) -> (f64, f64) {
    let mut w = width.max(model::MIN_WINDOW_WIDTH);
    let mut h = height.max(model::MIN_WINDOW_HEIGHT);
    if let Ok(Some(monitor)) = window.current_monitor() {
        let screen = monitor.size().to_logical::<f64>(monitor.scale_factor());
        if screen.width >= model::MIN_WINDOW_WIDTH {
            w = w.min(screen.width);
        }
        if screen.height >= model::MIN_WINDOW_HEIGHT {
            h = h.min(screen.height);
        }
    }
    (w.round(), h.round())
}

fn restore_window_state(window: &tauri::WebviewWindow) -> model::WindowState {
    let fallback = model::WindowState {
        width: 760.0,
        height: 460.0,
        maximized: false,
    };
    let Some(saved) = store::load_window_state() else {
        let _ = window.show();
        return fallback;
    };

    let (w, h) = clamp_window_size(window, saved.width, saved.height);
    let _ = window.set_size(LogicalSize::new(w, h));
    let _ = window.center();
    if saved.maximized {
        let _ = window.maximize();
    }
    let _ = window.show();

    model::WindowState {
        width: w,
        height: h,
        maximized: saved.maximized,
    }
}

fn flush_window_state(window: &tauri::Window) {
    if let Some(tracker) = window.try_state::<WindowTracker>() {
        if let Some(state) = tracker.snapshot() {
            let _ = store::save_window_state(&state);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let instance_guard = match single_instance::acquire() {
        single_instance::AcquireResult::Primary(guard) => guard,
        single_instance::AcquireResult::AlreadyRunning => return,
    };

    tauri::Builder::default()
        .manage(instance_guard)
        .manage(WindowTracker::new(model::WindowState {
            width: 760.0,
            height: 460.0,
            maximized: false,
        }))
        .setup(|app| {
            single_instance::spawn_listener(app.handle().clone());
            commands::spawn_auto_sync(app.handle().clone());
            if store::load_config().tray_enabled {
                let _ = tray::sync(app.handle(), true);
            }
            if let Some(window) = app.get_webview_window("main") {
                let initial = restore_window_state(&window);
                app.state::<WindowTracker>().set_ready(initial);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Resized(size) => {
                    if size.width == 0 || size.height == 0 {
                        return;
                    }
                    if window.is_minimized().unwrap_or(false) {
                        return;
                    }
                    let maximized = window.is_maximized().unwrap_or(false);
                    let scale = window.scale_factor().unwrap_or(1.0);
                    let logical = size.to_logical::<f64>(scale);
                    if let Some(tracker) = window.try_state::<WindowTracker>() {
                        if let Some((gen, snapshot)) =
                            tracker.on_resize(logical.width, logical.height, maximized)
                        {
                            let app = window.app_handle().clone();
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(350)).await;
                                if let Some(t) = app.try_state::<WindowTracker>() {
                                    if t.gen.load(Ordering::SeqCst) == gen {
                                        let _ = store::save_window_state(&snapshot);
                                    }
                                }
                            });
                        }
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    flush_window_state(window);
                    if store::load_config().tray_enabled {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
                tauri::WindowEvent::Destroyed => {
                    flush_window_state(window);
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_accounts,
            commands::list_colab_runtimes,
            commands::assign_colab_runtime,
            commands::unassign_colab_runtime,
            commands::keepalive_colab_runtime,
            commands::checkin_workbuddy,
            commands::refresh_account,
            commands::refresh_platform,
            commands::switch_account,
            commands::launch_account,
            vault::get_account_note,
            vault::save_account_note,
            commands::rename_account,
            commands::set_avatar,
            commands::cache_avatar,
            commands::set_account_proxy,
            commands::remove_account,
            commands::reauth_account,
            commands::add_account,
            commands::add_antigravity_refresh_tokens,
            commands::add_colab_refresh_tokens,
            commands::start_oauth_login,
            commands::finish_oauth_login,
            commands::cancel_oauth_login,
            commands::open_oauth_url,
            commands::open_external_url,
            commands::import_current,
            commands::import_cockpit_tools,
            commands::get_app_config,
            commands::save_app_config,
            commands::get_token_stats,
        ])
        .run(tauri::generate_context!())
        .expect("failed to launch Switcher");
}

/// 联调探针：`SWITCHER_LIVE_PROBE=1 cargo test live_probe -- --nocapture`
/// 直接读本机凭据、必要时刷新、拉一次真实配额，用来验证后端链路。
#[cfg(test)]
mod live_probe {
    #[test]
    fn probe_current_account() {
        if std::env::var("SWITCHER_LIVE_PROBE").as_deref() != Ok("1") {
            return;
        }

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async {
            let mut credential = crate::cred::read_current()
                .expect("读取凭据失败")
                .expect("本机没有 Antigravity 凭据");

            let email = crate::cred::extract_email(&credential).expect("凭据里没有邮箱");
            println!("email  = {email}");

            let client = reqwest::Client::new();

            if crate::oauth::is_expired(&credential) {
                let refresh_token = crate::cred::token_field(&credential, "refresh_token")
                    .expect("缺少 refresh_token")
                    .to_string();
                let refreshed = crate::oauth::refresh(&client, &refresh_token)
                    .await
                    .expect("刷新令牌失败");
                crate::oauth::apply_refresh(&mut credential, &refreshed).expect("写回令牌失败");
                println!("token  = refreshed");
            }

            let token = crate::cred::token_field(&credential, "access_token")
                .expect("缺少 access_token")
                .to_string();

            let snapshot = crate::quota::fetch_all(&client, &token)
                .await
                .expect("拉取配额失败");

            println!("plan   = {}", snapshot.plan);
            for q in &snapshot.quotas {
                println!("window = {} {} {:?}% {:?}", q.id, q.label, q.remaining, q.reset_at);
            }
            if let Some(models) = &snapshot.models {
                println!("models = {}", models.len());
                for m in models {
                    println!("  {} | {} | {:?}%", m.id, m.name, m.remaining);
                }
            }

            assert!(!snapshot.quotas.is_empty(), "quota 应至少包含 2 个窗口");
        });
    }

    /// `SWITCHER_LIVE_IMPORT=1 cargo test import_current_account -- --nocapture`
    /// 把本机账号真的导进 `~/.switcher/accounts/antigravity/<email>/`。
    #[test]
    fn import_current_account() {
        if std::env::var("SWITCHER_LIVE_IMPORT").as_deref() != Ok("1") {
            return;
        }

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async {
            let list = crate::commands::import_current(Some("antigravity".to_string()))
                .await
                .expect("导入本机账号失败");
            println!("accounts = {}", list.len());
            for account in &list {
                println!(
                    "{} | {} | {} | current={} | {:?}",
                    account.id,
                    account.email,
                    account.plan,
                    account.is_current,
                    account
                        .quotas
                        .iter()
                        .map(|q| (q.id.as_str(), q.remaining))
                        .collect::<Vec<_>>()
                );
            }
            assert!(!list.is_empty(), "导入后至少应该有一个账号");
        });
    }
}
