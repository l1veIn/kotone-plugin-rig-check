//! 核心协调引擎：抽象硬件采集 Provider（支持真机 Win32 与测试 Mock）、状态同步、问题/焦点/崩溃事件分发。

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::audio;
use crate::crash;
use crate::display_power;
use crate::focus::{FocusMonitor, FocusStore};
use crate::input;
use crate::model::{
    evaluate_issues_and_score, AudioSnapshot, AudioSwitchResult, CrashReportItem, DisplayInfo,
    FocusEventItem, FocusHijackItem, GpuInfo, InputInfo, NetworkInfo, PluginConfig, PowerInfo,
    ProcessTopItem, RestoreRefreshResult, RigInspectSnapshot, RigStateSnapshot, VolumeSetResult,
};
use crate::network_sys;

pub trait BridgeSink: Send + Sync + 'static {
    fn patch_state(&self, patch: Value);
    fn emit_event(&self, event: &str, data: Value);
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait RigProvider: Send + Sync + 'static {
    fn inspect_display_power(&self) -> BoxFuture<'_, (DisplayInfo, PowerInfo)>;
    fn inspect_input(&self) -> BoxFuture<'_, InputInfo>;
    fn inspect_audio(&self) -> BoxFuture<'_, AudioSnapshot>;
    fn inspect_network(&self) -> BoxFuture<'_, NetworkInfo>;
    fn collect_top_processes(&self, limit: usize) -> BoxFuture<'_, Vec<ProcessTopItem>>;
    fn query_gpu(&self, enabled: bool) -> BoxFuture<'_, Option<GpuInfo>>;

    fn restore_max_refresh(
        &self,
        dry_run: bool,
    ) -> BoxFuture<'_, Result<RestoreRefreshResult, String>>;
    fn set_app_volume(
        &self,
        process: String,
        volume: Option<u8>,
        mute: Option<bool>,
    ) -> BoxFuture<'_, Result<VolumeSetResult, String>>;
    fn switch_audio_device(
        &self,
        device_id: Option<String>,
        name: Option<String>,
        flow: String,
        role: String,
    ) -> BoxFuture<'_, Result<AudioSwitchResult, String>>;
    fn query_crash_reports(&self, hours: u32) -> BoxFuture<'_, Vec<CrashReportItem>>;
}

pub struct WinRigProvider {
    sys: Arc<Mutex<sysinfo::System>>,
}

impl WinRigProvider {
    pub fn new() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_processes();
        Self {
            sys: Arc::new(Mutex::new(sys)),
        }
    }
}

impl Default for WinRigProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl RigProvider for WinRigProvider {
    fn inspect_display_power(&self) -> BoxFuture<'_, (DisplayInfo, PowerInfo)> {
        Box::pin(async move {
            tokio::task::spawn_blocking(display_power::inspect_display_and_power)
                .await
                .unwrap_or_default()
        })
    }

    fn inspect_input(&self) -> BoxFuture<'_, InputInfo> {
        Box::pin(async move {
            tokio::task::spawn_blocking(input::inspect_input)
                .await
                .unwrap_or_default()
        })
    }

    fn inspect_audio(&self) -> BoxFuture<'_, AudioSnapshot> {
        let sys = self.sys.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let guard = sys.lock().unwrap_or_else(|p| p.into_inner());
                audio::inspect_audio(&guard)
            })
            .await
            .unwrap_or_default()
        })
    }

    fn inspect_network(&self) -> BoxFuture<'_, NetworkInfo> {
        Box::pin(async move {
            tokio::task::spawn_blocking(network_sys::inspect_network)
                .await
                .unwrap_or_default()
        })
    }

    fn collect_top_processes(&self, limit: usize) -> BoxFuture<'_, Vec<ProcessTopItem>> {
        let sys = self.sys.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut guard = sys.lock().unwrap_or_else(|p| p.into_inner());
                network_sys::collect_top_processes(&mut guard, limit)
            })
            .await
            .unwrap_or_default()
        })
    }

    fn query_gpu(&self, enabled: bool) -> BoxFuture<'_, Option<GpuInfo>> {
        Box::pin(async move {
            if !enabled {
                return None;
            }
            network_sys::query_nvidia_smi().await
        })
    }

    fn restore_max_refresh(
        &self,
        dry_run: bool,
    ) -> BoxFuture<'_, Result<RestoreRefreshResult, String>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || display_power::restore_max_refresh(dry_run))
                .await
                .map_err(|e| format!("后台任务失败：{e}"))?
        })
    }

    fn set_app_volume(
        &self,
        process: String,
        volume: Option<u8>,
        mute: Option<bool>,
    ) -> BoxFuture<'_, Result<VolumeSetResult, String>> {
        let sys = self.sys.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let guard = sys.lock().unwrap_or_else(|p| p.into_inner());
                audio::set_app_volume(&process, volume, mute, &guard)
            })
            .await
            .map_err(|e| format!("后台任务失败：{e}"))?
        })
    }

    fn switch_audio_device(
        &self,
        device_id: Option<String>,
        name: Option<String>,
        flow: String,
        role: String,
    ) -> BoxFuture<'_, Result<AudioSwitchResult, String>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                audio::switch_audio_device(device_id.as_deref(), name.as_deref(), &flow, &role)
            })
            .await
            .map_err(|e| format!("后台任务失败：{e}"))?
        })
    }

    fn query_crash_reports(&self, hours: u32) -> BoxFuture<'_, Vec<CrashReportItem>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || crash::query_crash_reports(hours))
                .await
                .unwrap_or_default()
        })
    }
}

#[derive(Clone)]
pub struct RigCheckEngine {
    inner: Arc<EngineInner>,
}

struct EngineInner {
    config: Mutex<PluginConfig>,
    provider: Arc<dyn RigProvider>,
    focus_monitor: Arc<FocusMonitor>,
    sink: Mutex<Option<Arc<dyn BridgeSink>>>,
    last_inspect: Mutex<Option<RigInspectSnapshot>>,
    last_crash_summary: Mutex<Option<String>>,
    emitted_issue_codes: Mutex<HashSet<String>>,
    emitted_crash_keys: Mutex<HashSet<String>>,
}

impl RigCheckEngine {
    pub fn new(config: PluginConfig, provider: Arc<dyn RigProvider>) -> Self {
        let focus_monitor = FocusMonitor::start(config.enable_focus_monitor);
        Self {
            inner: Arc::new(EngineInner {
                config: Mutex::new(config),
                provider,
                focus_monitor,
                sink: Mutex::new(None),
                last_inspect: Mutex::new(None),
                last_crash_summary: Mutex::new(None),
                emitted_issue_codes: Mutex::new(HashSet::new()),
                emitted_crash_keys: Mutex::new(HashSet::new()),
            }),
        }
    }

    pub fn config(&self) -> PluginConfig {
        self.inner
            .config
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn update_config(&self, cfg: PluginConfig) {
        self.inner
            .focus_monitor
            .store()
            .set_enabled(cfg.enable_focus_monitor);
        *self.inner.config.lock().unwrap_or_else(|p| p.into_inner()) = cfg;
    }

    pub fn focus_store(&self) -> Arc<FocusStore> {
        self.inner.focus_monitor.store()
    }

    pub fn set_sink(&self, sink: Arc<dyn BridgeSink>) {
        *self.inner.sink.lock().unwrap_or_else(|p| p.into_inner()) = Some(sink);
    }

    pub fn clear_sink(&self) {
        *self.inner.sink.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn spawn_supervisor(&self) -> tokio::task::JoinHandle<()> {
        let (tx, mut rx) = mpsc::unbounded_channel::<FocusHijackItem>();
        self.inner.focus_monitor.store().set_hijack_sender(tx);
        let engine = self.clone();

        tokio::spawn(async move {
            while let Some(hijack) = rx.recv().await {
                engine.emit_event(
                    "rig-check.focus_hijacked",
                    json!({
                        "hijackerProcess": hijack.hijacker_process,
                        "hijackerTitle": hijack.hijacker_title,
                        "previousProcess": hijack.previous_process,
                        "timestamp": hijack.timestamp,
                    }),
                );
                engine.sync_state().await;
            }
        })
    }

    pub async fn shutdown(&self) {
        self.inner.focus_monitor.shutdown();
    }

    fn emit_event(&self, event: &str, data: Value) {
        if let Some(sink) = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            sink.emit_event(event, data);
        }
    }

    fn patch_state(&self, patch: Value) {
        if let Some(sink) = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            sink.patch_state(patch);
        }
    }

    pub async fn inspect(&self) -> RigInspectSnapshot {
        let cfg = self.config();
        let (dp_fut, in_fut, au_fut, nw_fut, proc_fut, gpu_fut) = (
            self.inner.provider.inspect_display_power(),
            self.inner.provider.inspect_input(),
            self.inner.provider.inspect_audio(),
            self.inner.provider.inspect_network(),
            self.inner.provider.collect_top_processes(8),
            self.inner.provider.query_gpu(cfg.enable_nvidia_smi),
        );

        let ((display, power), input, audio, network, top_processes, gpu) =
            tokio::join!(dp_fut, in_fut, au_fut, nw_fut, proc_fut, gpu_fut);

        let (issues, health_score) = evaluate_issues_and_score(
            &display,
            &power,
            &input,
            &audio,
            &network,
            cfg.gateway_ping_warn_ms,
        );

        let critical_count = issues
            .iter()
            .filter(|i| i.severity == crate::model::IssueSeverity::Critical)
            .count();

        let snap = RigInspectSnapshot {
            health_score,
            issue_count: issues.len(),
            critical_count,
            issues: issues.clone(),
            display,
            power,
            input,
            audio,
            network,
            top_processes,
            gpu,
            inspected_at: Utc::now().to_rfc3339(),
        };

        // 对新出现的问题发送 rig-check.issue_detected，并移除已解决的问题编码
        let current_codes: HashSet<String> = issues.iter().map(|i| i.code.clone()).collect();
        let newly_detected: Vec<_> = {
            let mut prev_codes = self
                .inner
                .emitted_issue_codes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            prev_codes.retain(|c| current_codes.contains(c));
            issues
                .iter()
                .filter(|i| prev_codes.insert(i.code.clone()))
                .cloned()
                .collect()
        };

        for issue in newly_detected {
            self.emit_event(
                "rig-check.issue_detected",
                json!({
                    "category": issue.category,
                    "severity": issue.severity,
                    "code": issue.code,
                    "summary": issue.summary,
                }),
            );
        }

        *self
            .inner
            .last_inspect
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(snap.clone());

        self.sync_state().await;
        snap
    }

    pub async fn set_app_volume(
        &self,
        process: &str,
        volume: Option<u8>,
        mute: Option<bool>,
    ) -> Result<VolumeSetResult, String> {
        let res = self
            .inner
            .provider
            .set_app_volume(process.to_string(), volume, mute)
            .await?;
        Ok(res)
    }

    pub async fn switch_audio_device(
        &self,
        device_id: Option<&str>,
        name: Option<&str>,
        flow: &str,
        role: &str,
    ) -> Result<AudioSwitchResult, String> {
        let res = self
            .inner
            .provider
            .switch_audio_device(
                device_id.map(str::to_string),
                name.map(str::to_string),
                flow.to_string(),
                role.to_string(),
            )
            .await?;
        let _ = self.inspect().await;
        Ok(res)
    }

    pub async fn restore_max_refresh(&self, dry_run: bool) -> Result<RestoreRefreshResult, String> {
        let res = self.inner.provider.restore_max_refresh(dry_run).await?;
        if !dry_run && res.changed {
            let _ = self.inspect().await;
        }
        Ok(res)
    }

    pub fn focus_history(&self, limit: usize) -> (bool, Vec<FocusEventItem>, Vec<FocusHijackItem>) {
        let enabled = self.inner.focus_monitor.store().is_enabled();
        let (events, hijacks) = self.inner.focus_monitor.store().snapshot(limit);
        (enabled, events, hijacks)
    }

    pub async fn crash_report(&self, hours: Option<u32>) -> (u32, Vec<CrashReportItem>) {
        let lookback = hours
            .unwrap_or_else(|| self.config().crash_lookback_hours)
            .clamp(1, 168);
        let events = self.inner.provider.query_crash_reports(lookback).await;

        if let Some(latest) = events.first() {
            *self
                .inner
                .last_crash_summary
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some(latest.summary.clone());

            let key = format!("{}:{}", latest.event_id, latest.timestamp);
            let should_emit = {
                let mut seen = self
                    .inner
                    .emitted_crash_keys
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                seen.insert(key)
            };
            if should_emit {
                self.emit_event(
                    "rig-check.crash_detected",
                    json!({
                        "eventId": latest.event_id,
                        "kind": latest.kind,
                        "processName": latest.process_name,
                        "moduleName": latest.module_name,
                        "summary": latest.summary,
                        "timestamp": latest.timestamp,
                    }),
                );
            }
            self.sync_state().await;
        }

        (lookback, events)
    }

    pub fn current_state_snapshot(&self) -> RigStateSnapshot {
        let last_inspect = self
            .inner
            .last_inspect
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let last_focus_hijack = self.inner.focus_monitor.store().latest_hijack();
        let last_crash_summary = self
            .inner
            .last_crash_summary
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        match last_inspect {
            Some(s) => RigStateSnapshot {
                health_score: s.health_score,
                issue_count: s.issue_count,
                critical_count: s.critical_count,
                current_refresh_hz: s.display.current_refresh_hz,
                max_refresh_hz: s.display.max_refresh_hz,
                on_ac_power: s.power.on_ac_power,
                battery_percent: s.power.battery_percent,
                proxy_enabled: s.network.proxy_enabled,
                hfp_audio_active: s.audio.hfp_audio_active,
                gateway_ping_ms: s.network.gateway_ping_ms,
                last_inspect_at: Some(s.inspected_at),
                last_focus_hijack,
                last_crash_summary,
            },
            None => RigStateSnapshot {
                health_score: 100,
                issue_count: 0,
                critical_count: 0,
                current_refresh_hz: None,
                max_refresh_hz: None,
                on_ac_power: true,
                battery_percent: None,
                proxy_enabled: false,
                hfp_audio_active: false,
                gateway_ping_ms: None,
                last_inspect_at: None,
                last_focus_hijack,
                last_crash_summary,
            },
        }
    }

    pub async fn sync_state(&self) {
        let state = self.current_state_snapshot();
        if let Ok(val) = serde_json::to_value(state) {
            self.patch_state(val);
        }
    }
}
