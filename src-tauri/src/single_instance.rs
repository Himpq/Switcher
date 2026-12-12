//! 单实例进程互斥与唤醒已有窗口。
//!
//! Windows 下通过系统命名互斥量 `Local\ai.switcher.app.single-instance` 保证仅运行一个实例
//! （进程异常退出时内核自动释放，不会留下死锁文件）；第二个实例启动时向本机环回端口发送唤醒指令，
//! 让已在后台或最小化的主窗口立即切到前台，然后自身直接退出。

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;
use tauri::AppHandle;
use tokio::io::AsyncReadExt;

use crate::{store, tray, util};

const MUTEX_NAME: &str = "Local\\ai.switcher.app.single-instance";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstanceEndpoint {
    port: u16,
    token: String,
}

pub enum AcquireResult {
    Primary(InstanceGuard),
    AlreadyRunning,
}

#[cfg(windows)]
pub struct InstanceGuard {
    handle: *mut core::ffi::c_void,
}

#[cfg(windows)]
unsafe impl Send for InstanceGuard {}
#[cfg(windows)]
unsafe impl Sync for InstanceGuard {}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
        if let Ok(path) = store::instance_path() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(not(windows))]
pub struct InstanceGuard;

#[cfg(windows)]
mod win32 {
    use core::ffi::c_void;

    pub const ERROR_ALREADY_EXISTS: u32 = 183;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateMutexW(
            attributes: *const c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        pub fn GetLastError() -> u32;
        pub fn CloseHandle(object: *mut c_void) -> i32;
    }
}

#[cfg(windows)]
use win32::{CloseHandle, CreateMutexW, GetLastError, ERROR_ALREADY_EXISTS};

#[cfg(windows)]
fn acquire_named_mutex(name: &str) -> Result<Option<InstanceGuard>, String> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);

    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, wide.as_ptr()) };
    if handle.is_null() {
        return Err("创建进程互斥锁失败".to_string());
    }
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return Ok(None);
    }
    Ok(Some(InstanceGuard { handle }))
}

/// 尝试获取单实例锁。
/// - 返回 `Primary(guard)`：当前是主实例，请保持 `guard` 存活至进程退出。
/// - 返回 `AlreadyRunning`：已有实例在运行，并已尝试通知其显示主窗口。
pub fn acquire() -> AcquireResult {
    #[cfg(windows)]
    {
        match acquire_named_mutex(MUTEX_NAME) {
            Ok(Some(guard)) => AcquireResult::Primary(guard),
            Ok(None) => {
                notify_existing();
                AcquireResult::AlreadyRunning
            }
            // CreateMutexW 极少数失败时不阻断用户启动
            Err(_) => AcquireResult::Primary(InstanceGuard {
                handle: std::ptr::null_mut(),
            }),
        }
    }

    #[cfg(not(windows))]
    {
        if send_show_if_alive() {
            AcquireResult::AlreadyRunning
        } else {
            AcquireResult::Primary(InstanceGuard)
        }
    }
}

fn read_endpoint(path: &Path) -> Option<InstanceEndpoint> {
    let value = util::read_json(path)?;
    serde_json::from_value(value).ok()
}

fn send_show_once(path: &Path) -> bool {
    let Some(endpoint) = read_endpoint(path) else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let payload = format!("SHOW {}\n", endpoint.token);
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let mut ack = [0u8; 4];
    let _ = stream.read(&mut ack);
    true
}

#[cfg(not(windows))]
fn send_show_if_alive() -> bool {
    let Ok(path) = store::instance_path() else {
        return false;
    };
    send_show_once(&path)
}

fn notify_existing() {
    let Ok(path) = store::instance_path() else {
        return;
    };
    // 并发双开时，第一个实例可能尚未写好 instance.json，短暂重试等待
    for _ in 0..10 {
        if send_show_once(&path) {
            return;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn random_token() -> String {
    let mut buf = [0u8; 24];
    if getrandom::fill(&mut buf).is_ok() {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
    } else {
        format!("{}", crate::model::now_ms())
    }
}

/// 在主实例启动时开启本地唤醒监听；若监听或写文件失败也不影响主程序运行。
pub fn spawn_listener(app: AppHandle) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    if listener.set_nonblocking(true).is_err() {
        return;
    }

    let token = random_token();
    if let Ok(path) = store::instance_path() {
        if let Ok(value) = serde_json::to_value(&InstanceEndpoint {
            port: addr.port(),
            token: token.clone(),
        }) {
            let _ = util::write_json_atomic(&path, &value);
        }
    }

    tauri::async_runtime::spawn(async move {
        let Ok(async_listener) = tokio::net::TcpListener::from_std(listener) else {
            return;
        };
        let expected = format!("SHOW {token}");
        loop {
            let Ok((mut socket, _)) = async_listener.accept().await else {
                break;
            };
            let app = app.clone();
            let expected = expected.clone();
            tauri::async_runtime::spawn(async move {
                let mut buf = [0u8; 128];
                if let Ok(n) = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut buf)).await
                {
                    if let Ok(len) = n {
                        let line = String::from_utf8_lossy(&buf[..len]);
                        if line.trim() == expected {
                            tray::show_main_window(&app);
                            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, b"OK\n").await;
                        }
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn named_mutex_detects_second_holder_and_releases_on_drop() {
        let name = format!("Local\\ai.switcher.app.test-{}", crate::model::now_ms());
        let first = acquire_named_mutex(&name).expect("first acquire");
        assert!(first.is_some());

        let second = acquire_named_mutex(&name).expect("second acquire");
        assert!(second.is_none(), "second holder must see ERROR_ALREADY_EXISTS");

        drop(first);

        let third = acquire_named_mutex(&name).expect("third acquire after drop");
        assert!(third.is_some(), "mutex must become available after drop");
    }

    #[test]
    fn endpoint_wake_signal_round_trips_over_loopback() {
        let dir = std::env::temp_dir().join(format!("switcher-si-{}", crate::model::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("instance.json");

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "test-wake-token".to_string();
        let value = serde_json::to_value(&InstanceEndpoint {
            port,
            token: token.clone(),
        })
        .unwrap();
        util::write_json_atomic(&path, &value).unwrap();

        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 64];
            let n = conn.read(&mut buf).unwrap();
            conn.write_all(b"OK\n").unwrap();
            String::from_utf8_lossy(&buf[..n]).trim().to_string()
        });

        assert!(send_show_once(&path));
        assert_eq!(handle.join().unwrap(), "SHOW test-wake-token");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
