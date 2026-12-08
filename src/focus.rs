//! 前台焦点劫持追踪：纯用户态只读 SetWinEventHook(EVENT_SYSTEM_FOREGROUND) 监控与分类器。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::Utc;
use tokio::sync::mpsc;

use crate::model::{FocusEventItem, FocusHijackItem};

const MAX_HISTORY: usize = 100;
const MAX_HIJACKS: usize = 50;

fn is_ignored_hijacker(process_name: &str) -> bool {
    let lower = process_name.to_ascii_lowercase();
    lower.is_empty()
        || lower == "kotone-plugin-rig-check.exe"
        || lower == "kotone.exe"
        || lower == "lockapp.exe"
}

/// 纯函数：判定前后两次前台焦点切换是否构成「全屏游戏焦点被外部后台窗口抢占」。
pub fn classify_focus_hijack(
    prev: &FocusEventItem,
    curr: &FocusEventItem,
) -> Option<FocusHijackItem> {
    if !prev.is_fullscreen {
        return None;
    }
    if curr.pid == 0 || curr.pid == prev.pid {
        return None;
    }
    if curr.is_fullscreen {
        return None;
    }
    if is_ignored_hijacker(&curr.process_name) {
        return None;
    }
    Some(FocusHijackItem {
        hijacker_process: curr.process_name.clone(),
        hijacker_title: curr.window_title.clone(),
        previous_process: prev.process_name.clone(),
        timestamp: curr.timestamp.clone(),
    })
}

pub struct FocusStore {
    enabled: AtomicBool,
    history: Mutex<VecDeque<FocusEventItem>>,
    hijacks: Mutex<VecDeque<FocusHijackItem>>,
    last_event: Mutex<Option<FocusEventItem>>,
    hijack_tx: Mutex<Option<mpsc::UnboundedSender<FocusHijackItem>>>,
    thread_id: AtomicU32,
}

impl Default for FocusStore {
    fn default() -> Self {
        Self::new(true)
    }
}

impl FocusStore {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            history: Mutex::new(VecDeque::with_capacity(MAX_HISTORY)),
            hijacks: Mutex::new(VecDeque::with_capacity(MAX_HIJACKS)),
            last_event: Mutex::new(None),
            hijack_tx: Mutex::new(None),
            thread_id: AtomicU32::new(0),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_hijack_sender(&self, tx: mpsc::UnboundedSender<FocusHijackItem>) {
        *self.hijack_tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
    }

    pub fn record_event(&self, item: FocusEventItem) -> Option<FocusHijackItem> {
        if !self.is_enabled() {
            return None;
        }
        let mut last_guard = self.last_event.lock().unwrap_or_else(|p| p.into_inner());
        let hijack = last_guard
            .as_ref()
            .and_then(|prev| classify_focus_hijack(prev, &item));
        *last_guard = Some(item.clone());
        drop(last_guard);

        let mut hist = self.history.lock().unwrap_or_else(|p| p.into_inner());
        if hist.len() >= MAX_HISTORY {
            hist.pop_back();
        }
        hist.push_front(item);
        drop(hist);

        if let Some(ref h) = hijack {
            let mut hj = self.hijacks.lock().unwrap_or_else(|p| p.into_inner());
            if hj.len() >= MAX_HIJACKS {
                hj.pop_back();
            }
            hj.push_front(h.clone());
            drop(hj);

            if let Some(tx) = self
                .hijack_tx
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
            {
                let _ = tx.send(h.clone());
            }
        }
        hijack
    }

    pub fn snapshot(&self, limit: usize) -> (Vec<FocusEventItem>, Vec<FocusHijackItem>) {
        let lim = limit.clamp(1, MAX_HISTORY);
        let hist: Vec<FocusEventItem> = self
            .history
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .take(lim)
            .cloned()
            .collect();
        let hj: Vec<FocusHijackItem> = self
            .hijacks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .take(lim)
            .cloned()
            .collect();
        (hist, hj)
    }

    pub fn latest_hijack(&self) -> Option<FocusHijackItem> {
        self.hijacks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .front()
            .cloned()
    }
}

static GLOBAL_FOCUS_STORE: OnceLock<Arc<FocusStore>> = OnceLock::new();

pub struct FocusMonitor {
    store: Arc<FocusStore>,
    join_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl FocusMonitor {
    pub fn start(enabled: bool) -> Arc<Self> {
        let store = Arc::new(FocusStore::new(enabled));
        let monitor = Arc::new(Self {
            store: store.clone(),
            join_handle: Mutex::new(None),
        });
        #[cfg(windows)]
        {
            if GLOBAL_FOCUS_STORE.set(store.clone()).is_ok() {
                monitor.spawn_hook_thread();
            } else if let Some(existing) = GLOBAL_FOCUS_STORE.get() {
                // 在单进程多测试实例复用场景下保持现有全局 store 同步
                existing.set_enabled(enabled);
                return Arc::new(Self {
                    store: existing.clone(),
                    join_handle: Mutex::new(None),
                });
            }
        }
        monitor
    }

    pub fn store(&self) -> Arc<FocusStore> {
        self.store.clone()
    }

    #[cfg(windows)]
    fn spawn_hook_thread(&self) {
        let store = self.store.clone();
        if let Ok(handle) = std::thread::Builder::new()
            .name("rig-check-focus-hook".to_string())
            .spawn(move || run_win_event_loop(store))
        {
            *self.join_handle.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        }
    }

    pub fn shutdown(&self) {
        #[cfg(windows)]
        {
            let tid = self.store.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }
        if let Some(handle) = self
            .join_handle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
fn run_win_event_loop(store: Arc<FocusStore>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PeekMessageW, TranslateMessage, EVENT_SYSTEM_FOREGROUND,
        MSG, PM_NOREMOVE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    };

    // 强制创建线程消息队列，确保外部 PostThreadMessageW(WM_QUIT) 永不丢失
    let mut dummy = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut dummy, None, 0, 0, PM_NOREMOVE);
    }
    let tid = unsafe { GetCurrentThreadId() };
    store.thread_id.store(tid, Ordering::SeqCst);

    unsafe extern "system" fn hook_proc(
        _h_hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        _id_object: i32,
        _id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        if event != EVENT_SYSTEM_FOREGROUND || hwnd.0.is_null() {
            return;
        }
        let Some(store) = GLOBAL_FOCUS_STORE.get() else {
            return;
        };
        if !store.is_enabled() {
            return;
        }
        if let Some(ev) = capture_window_focus_info(hwnd) {
            let _ = store.record_event(ev);
        }
    }

    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(hook_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_invalid() {
        store.thread_id.store(0, Ordering::SeqCst);
        return;
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        let _ = UnhookWinEvent(hook);
    }
    store.thread_id.store(0, Ordering::SeqCst);
}

#[cfg(windows)]
fn capture_window_focus_info(hwnd: windows::Win32::Foundation::HWND) -> Option<FocusEventItem> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    };

    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }

    let mut title_buf = [0u16; 256];
    let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    let window_title = if title_len > 0 {
        String::from_utf16_lossy(&title_buf[..title_len as usize])
            .trim()
            .to_string()
    } else {
        String::new()
    };

    let mut process_name = format!("pid-{pid}");
    if let Ok(hproc) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        let mut pbuf = [0u16; 512];
        let mut plen = pbuf.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(
                hproc,
                PROCESS_NAME_WIN32,
                PWSTR(pbuf.as_mut_ptr()),
                &mut plen,
            )
        }
        .is_ok()
            && plen > 0
        {
            let full = String::from_utf16_lossy(&pbuf[..plen as usize]);
            if let Some(name) = std::path::Path::new(&full)
                .file_name()
                .and_then(|s| s.to_str())
            {
                if !name.is_empty() {
                    process_name = name.to_string();
                }
            }
        }
        let _ = unsafe { CloseHandle(hproc) };
    }

    let mut rect = RECT::default();
    let mut is_fullscreen = false;
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if !hmon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                let mr = mi.rcMonitor;
                let w_ok = (rect.right - rect.left) >= (mr.right - mr.left - 4);
                let h_ok = (rect.bottom - rect.top) >= (mr.bottom - mr.top - 4);
                let pos_ok = rect.left <= mr.left + 2 && rect.top <= mr.top + 2;
                is_fullscreen = w_ok && h_ok && pos_ok;
            }
        }
    }

    Some(FocusEventItem {
        timestamp: Utc::now().to_rfc3339(),
        pid,
        process_name,
        window_title,
        rect: [rect.left, rect.top, rect.right, rect.bottom],
        is_fullscreen,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_fullscreen_focus_hijack() {
        let game = FocusEventItem {
            timestamp: "2026-12-08T08:00:00Z".to_string(),
            pid: 4000,
            process_name: "VALORANT-Win64-Shipping.exe".to_string(),
            window_title: "VALORANT".to_string(),
            rect: [0, 0, 2560, 1440],
            is_fullscreen: true,
        };
        let updater = FocusEventItem {
            timestamp: "2026-12-08T08:00:05Z".to_string(),
            pid: 9120,
            process_name: "OneDriveSetup.exe".to_string(),
            window_title: "Microsoft OneDrive".to_string(),
            rect: [400, 300, 900, 700],
            is_fullscreen: false,
        };

        let hijack = classify_focus_hijack(&game, &updater).expect("should detect hijack");
        assert_eq!(hijack.hijacker_process, "OneDriveSetup.exe");
        assert_eq!(hijack.previous_process, "VALORANT-Win64-Shipping.exe");

        // 非全屏窗口之间正常切换不算劫持
        let normal_switch = classify_focus_hijack(&updater, &game);
        assert!(normal_switch.is_none());
    }
}
