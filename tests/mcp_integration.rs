//! MCP 端到端集成测试：
//! 验证完整 MCP 2025-11-25 握手、kotone/settings.get、6 个工具、kotone/state.patch、
//! rig-check.issue_detected / rig-check.focus_hijacked / rig-check.crash_detected 事件及 ui://rig-check/home。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use kotone_plugin_rig_check::bridge;
use kotone_plugin_rig_check::engine::{BoxFuture, RigCheckEngine, RigProvider};
use kotone_plugin_rig_check::manifest;
use kotone_plugin_rig_check::model::{
    AppAudioSession, AudioEndpoint, AudioSnapshot, AudioSwitchResult, CrashKind, CrashReportItem,
    DisplayInfo, FocusEventItem, GpuInfo, InputInfo, NetworkInfo, PluginConfig, PowerInfo,
    ProcessTopItem, RestoreRefreshResult, VolumeSetResult,
};

struct MockRigProvider {
    refresh_hz: Mutex<u32>,
    hfp_active: Mutex<bool>,
    discord_volume: Mutex<u8>,
    discord_muted: Mutex<bool>,
}

impl MockRigProvider {
    fn new() -> Self {
        Self {
            refresh_hz: Mutex::new(60),
            hfp_active: Mutex::new(true),
            discord_volume: Mutex::new(80),
            discord_muted: Mutex::new(false),
        }
    }
}

impl RigProvider for MockRigProvider {
    fn inspect_display_power(&self) -> BoxFuture<'_, (DisplayInfo, PowerInfo)> {
        let hz = *self.refresh_hz.lock().unwrap();
        Box::pin(async move {
            (
                DisplayInfo {
                    width: 2560,
                    height: 1440,
                    current_refresh_hz: Some(hz),
                    max_refresh_hz: Some(240),
                    supported_rates_hz: vec![240, 144, 60],
                    refresh_dropped: hz < 240,
                },
                PowerInfo {
                    on_ac_power: false,
                    battery_percent: Some(68),
                    power_plan_name: "平衡".to_string(),
                    power_plan_guid: None,
                    is_power_saver: false,
                },
            )
        })
    }

    fn inspect_input(&self) -> BoxFuture<'_, InputInfo> {
        Box::pin(async move {
            InputInfo {
                mouse_accel_enabled: true,
                sticky_keys_enabled: false,
                connected_gamepads: Vec::new(),
                stick_drift_detected: false,
            }
        })
    }

    fn inspect_audio(&self) -> BoxFuture<'_, AudioSnapshot> {
        let hfp = *self.hfp_active.lock().unwrap();
        let vol = *self.discord_volume.lock().unwrap();
        let muted = *self.discord_muted.lock().unwrap();
        Box::pin(async move {
            AudioSnapshot {
                render_devices: vec![
                    AudioEndpoint {
                        id: "ep-hfp".to_string(),
                        name: "Headset (XM5 Hands-Free AG Audio)".to_string(),
                        flow: "render".to_string(),
                        is_default_console: hfp,
                        is_default_comms: hfp,
                        is_hfp: true,
                    },
                    AudioEndpoint {
                        id: "ep-stereo".to_string(),
                        name: "Headphones (XM5 Stereo)".to_string(),
                        flow: "render".to_string(),
                        is_default_console: !hfp,
                        is_default_comms: !hfp,
                        is_hfp: false,
                    },
                ],
                capture_devices: Vec::new(),
                default_render_name: Some(if hfp {
                    "Headset (XM5 Hands-Free AG Audio)".to_string()
                } else {
                    "Headphones (XM5 Stereo)".to_string()
                }),
                default_capture_name: None,
                hfp_audio_active: hfp,
                app_sessions: vec![AppAudioSession {
                    pid: 4242,
                    process_name: "Discord.exe".to_string(),
                    display_name: "Discord".to_string(),
                    volume_percent: vol,
                    muted,
                }],
            }
        })
    }

    fn inspect_network(&self) -> BoxFuture<'_, NetworkInfo> {
        Box::pin(async move {
            NetworkInfo {
                proxy_enabled: true,
                proxy_server: Some("127.0.0.1:7890".to_string()),
                gateway_ipv4: Some("192.168.1.1".to_string()),
                gateway_ping_ms: Some(4),
                packet_loss_percent: 0,
                adapters: Vec::new(),
                virtual_adapters: Vec::new(),
                virtual_adapter_conflict: false,
            }
        })
    }

    fn collect_top_processes(&self, _limit: usize) -> BoxFuture<'_, Vec<ProcessTopItem>> {
        Box::pin(async move {
            vec![ProcessTopItem {
                pid: 4242,
                name: "Discord.exe".to_string(),
                cpu_percent: 3.4,
                memory_mb: 310,
            }]
        })
    }

    fn query_gpu(&self, enabled: bool) -> BoxFuture<'_, Option<GpuInfo>> {
        Box::pin(async move {
            if !enabled {
                return None;
            }
            Some(GpuInfo {
                name: "NVIDIA GeForce RTX 4080".to_string(),
                temp_c: Some(46),
                utilization_percent: Some(12),
                memory_used_mb: Some(1200),
                memory_total_mb: Some(16376),
            })
        })
    }

    fn restore_max_refresh(
        &self,
        dry_run: bool,
    ) -> BoxFuture<'_, Result<RestoreRefreshResult, String>> {
        Box::pin(async move {
            let from_hz = *self.refresh_hz.lock().unwrap();
            if !dry_run {
                *self.refresh_hz.lock().unwrap() = 240;
            }
            Ok(RestoreRefreshResult {
                dry_run,
                changed: !dry_run && from_hz < 240,
                from_hz,
                to_hz: 240,
                width: 2560,
                height: 1440,
                message: if dry_run {
                    "预演校验通过：2560x1440 可从 60 Hz 恢复至 240 Hz".to_string()
                } else {
                    "已安全将 2560x1440 刷新率恢复至 240 Hz".to_string()
                },
            })
        })
    }

    fn set_app_volume(
        &self,
        process: String,
        volume: Option<u8>,
        mute: Option<bool>,
    ) -> BoxFuture<'_, Result<VolumeSetResult, String>> {
        Box::pin(async move {
            if !process.to_ascii_lowercase().contains("discord") && process != "4242" {
                return Err(format!("未找到进程 {process}"));
            }
            if let Some(v) = volume {
                *self.discord_volume.lock().unwrap() = v;
            }
            if let Some(m) = mute {
                *self.discord_muted.lock().unwrap() = m;
            }
            Ok(VolumeSetResult {
                matched_count: 1,
                process_names: vec!["Discord.exe".to_string()],
                volume_percent: volume,
                muted: mute,
            })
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
            let match_stereo = device_id.as_deref() == Some("ep-stereo")
                || name
                    .as_deref()
                    .is_some_and(|n| n.to_ascii_lowercase().contains("stereo"));
            if !match_stereo {
                return Err("未找到匹配设备".to_string());
            }
            *self.hfp_active.lock().unwrap() = false;
            Ok(AudioSwitchResult {
                device_id: "ep-stereo".to_string(),
                device_name: "Headphones (XM5 Stereo)".to_string(),
                flow,
                role,
                is_hfp: false,
            })
        })
    }

    fn query_crash_reports(&self, _hours: u32) -> BoxFuture<'_, Vec<CrashReportItem>> {
        Box::pin(async move {
            vec![CrashReportItem {
                event_id: 4101,
                kind: CrashKind::GpuTdr,
                provider: "Display".to_string(),
                process_name: "nvlddmkm".to_string(),
                module_name: "nvlddmkm".to_string(),
                exception_code: None,
                summary: "显卡驱动超时重置 TDR（EventID 4101）：nvlddmkm 已恢复".to_string(),
                timestamp: "2026-12-08T08:15:00Z".to_string(),
            }]
        })
    }
}

async fn recv_rpc(rx: &mut mpsc::UnboundedReceiver<Value>, expected_id: i64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!rem.is_zero(), "timed out waiting for rpc id {expected_id}");
        let msg = tokio::time::timeout(rem, rx.recv()).await.unwrap().unwrap();
        if msg["id"] == expected_id {
            return msg;
        }
    }
}

async fn wait_for_bridge_event<F>(
    seen: &mut Vec<(String, Value)>,
    bridge_rx: &mut mpsc::UnboundedReceiver<(String, Value)>,
    timeout: Duration,
    mut predicate: F,
) -> Option<Value>
where
    F: FnMut(&str, &Value) -> bool,
{
    if let Some((_, p)) = seen.iter().find(|(m, p)| predicate(m, p)) {
        return Some(p.clone());
    }
    let dl = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < dl {
        let rem = dl.saturating_duration_since(tokio::time::Instant::now());
        if let Ok(Some((method, params))) =
            tokio::time::timeout(rem.min(Duration::from_millis(250)), bridge_rx.recv()).await
        {
            let matched = predicate(&method, &params);
            seen.push((method, params.clone()));
            if matched {
                return Some(params);
            }
        }
    }
    None
}

#[tokio::test]
async fn e2e_mcp_rig_check_workflow_and_ui() {
    let provider = Arc::new(MockRigProvider::new());
    let engine = RigCheckEngine::new(PluginConfig::default(), provider);

    let (client_to_srv_read, mut client_to_srv_write) = tokio::io::duplex(64 * 1024);
    let (srv_to_client_read, srv_to_client_write) = tokio::io::duplex(64 * 1024);
    let server_handle = tokio::spawn(bridge::serve_streams(
        client_to_srv_read,
        srv_to_client_write,
        engine.clone(),
    ));

    let (bridge_tx, mut bridge_rx) = mpsc::unbounded_channel::<(String, Value)>();
    let mut seen_bridge: Vec<(String, Value)> = Vec::new();
    let (rpc_tx, mut rpc_rx) = mpsc::unbounded_channel::<Value>();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();

    let writer_task = tokio::spawn(async move {
        while let Some(v) = out_rx.recv().await {
            let mut s = serde_json::to_string(&v).unwrap();
            s.push('\n');
            if client_to_srv_write.write_all(s.as_bytes()).await.is_err() {
                break;
            }
            let _ = client_to_srv_write.flush().await;
        }
    });

    let out_tx_c = out_tx.clone();
    let reader_task = tokio::spawn(async move {
        let mut lines = BufReader::new(srv_to_client_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let msg: Value = serde_json::from_str(&line).unwrap();
            if let Some(method) = msg.get("method").and_then(Value::as_str) {
                let id = msg["id"].clone();
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let _ = bridge_tx.send((method.to_string(), params));
                let result = match method {
                    "kotone/settings.get" => json!({
                        "version": 1,
                        "values": {
                            "gateway_ping_warn_ms": 15,
                            "enable_focus_monitor": true,
                            "enable_nvidia_smi": true,
                            "crash_lookback_hours": 24
                        }
                    }),
                    "kotone/state.patch" => json!({}),
                    "kotone/event.emit" => json!({ "id": "evt_1", "seq": 1 }),
                    _ => json!({}),
                };
                let _ = out_tx_c.send(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result,
                }));
            } else {
                let _ = rpc_tx.send(msg);
            }
        }
    });

    // 1. initialize
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {
                    "experimental": {
                        "kotone": {
                            "bridgeApi": 1,
                            "kotone": "0.2.0",
                            "plugin": "rig-check",
                            "dirs": { "data": "d", "cache": "c", "logs": "l" }
                        }
                    }
                },
                "clientInfo": { "name": "Kotone", "version": "0.2.0" }
            }
        }))
        .unwrap();
    let init_resp = recv_rpc(&mut rpc_rx, 1).await;
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(
        init_resp["result"]["serverInfo"]["name"],
        "kotone-plugin-rig-check"
    );

    // 2. notifications/initialized -> settings.get + initial inspect state.patch + issue_detected
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }))
        .unwrap();

    assert!(
        wait_for_bridge_event(
            &mut seen_bridge,
            &mut bridge_rx,
            Duration::from_secs(3),
            |m, _| m == "kotone/settings.get"
        )
        .await
        .is_some(),
        "expected kotone/settings.get"
    );

    assert!(
        wait_for_bridge_event(
            &mut seen_bridge,
            &mut bridge_rx,
            Duration::from_secs(3),
            |m, p| {
                m == "kotone/state.patch"
                    && p.pointer("/patch/currentRefreshHz") == Some(&json!(60))
            }
        )
        .await
        .is_some(),
        "expected initial state.patch with 60Hz"
    );

    assert!(
        wait_for_bridge_event(
            &mut seen_bridge,
            &mut bridge_rx,
            Duration::from_secs(3),
            |m, p| {
                m == "kotone/event.emit"
                    && p["event"] == "rig-check.issue_detected"
                    && p["data"]["code"] == "DISPLAY_REFRESH_DROPPED"
            }
        )
        .await
        .is_some(),
        "expected rig-check.issue_detected for DISPLAY_REFRESH_DROPPED"
    );

    // 3. tools/list & resources/read ui://rig-check/home + report/crash cards
    out_tx
        .send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
        .unwrap();
    let tools_resp = recv_rpc(&mut rpc_rx, 2).await;
    let listed_tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(listed_tools.len(), 6);
    let inspect_tool = listed_tools
        .iter()
        .find(|t| t["name"] == "rig-check.inspect")
        .unwrap();
    assert_eq!(
        inspect_tool["_meta"]["ui"]["resourceUri"],
        manifest::REPORT_CARD_URI
    );
    let crash_tool = listed_tools
        .iter()
        .find(|t| t["name"] == "rig-check.crash_report")
        .unwrap();
    assert_eq!(
        crash_tool["_meta"]["ui"]["resourceUri"],
        manifest::CRASH_CARD_URI
    );

    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "resources/read",
            "params": { "uri": manifest::HOME_URI }
        }))
        .unwrap();
    let ui_resp = recv_rpc(&mut rpc_rx, 3).await;
    let html = ui_resp["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(html.contains("rig-check.inspect"));
    assert!(html.contains("ui/open-link"));
    assert!(html.contains("Rig Check"));

    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "resources/read",
            "params": { "uri": manifest::REPORT_CARD_URI }
        }))
        .unwrap();
    let report_card_resp = recv_rpc(&mut rpc_rx, 31).await;
    let report_html = report_card_resp["result"]["contents"][0]["text"]
        .as_str()
        .unwrap();
    assert!(report_html.contains("ui/notifications/tool-result"));
    assert!(report_html.contains("rig-check.restore_max_refresh"));

    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "resources/read",
            "params": { "uri": manifest::CRASH_CARD_URI }
        }))
        .unwrap();
    let crash_card_resp = recv_rpc(&mut rpc_rx, 32).await;
    let crash_html = crash_card_resp["result"]["contents"][0]["text"]
        .as_str()
        .unwrap();
    assert!(crash_html.contains("ui/notifications/tool-result"));
    assert!(crash_html.contains("rig-check.crash_report"));

    // 4. rig-check.inspect
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "rig-check.inspect", "arguments": {} }
        }))
        .unwrap();
    let insp_resp = recv_rpc(&mut rpc_rx, 4).await;
    assert_eq!(insp_resp["result"]["isError"], false);
    assert_eq!(
        insp_resp["result"]["structuredContent"]["display"]["currentRefreshHz"],
        60
    );
    assert_eq!(
        insp_resp["result"]["structuredContent"]["audio"]["hfpAudioActive"],
        true
    );

    // 5. rig-check.set_app_volume
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "rig-check.set_app_volume",
                "arguments": { "process": "Discord.exe", "volume": 35, "mute": false }
            }
        }))
        .unwrap();
    let vol_resp = recv_rpc(&mut rpc_rx, 5).await;
    assert_eq!(vol_resp["result"]["isError"], false);
    assert_eq!(vol_resp["result"]["structuredContent"]["volumePercent"], 35);

    // 6. rig-check.switch_audio_device
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "rig-check.switch_audio_device",
                "arguments": { "name": "Stereo", "flow": "render", "role": "all" }
            }
        }))
        .unwrap();
    let sw_resp = recv_rpc(&mut rpc_rx, 6).await;
    assert_eq!(sw_resp["result"]["isError"], false);
    assert_eq!(
        sw_resp["result"]["structuredContent"]["deviceId"],
        "ep-stereo"
    );

    // 7. rig-check.restore_max_refresh (dryRun then apply)
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "rig-check.restore_max_refresh",
                "arguments": { "dryRun": true }
            }
        }))
        .unwrap();
    let dry_resp = recv_rpc(&mut rpc_rx, 7).await;
    assert_eq!(dry_resp["result"]["isError"], false);
    assert_eq!(dry_resp["result"]["structuredContent"]["dryRun"], true);
    assert_eq!(dry_resp["result"]["structuredContent"]["changed"], false);

    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "rig-check.restore_max_refresh",
                "arguments": { "dryRun": false }
            }
        }))
        .unwrap();
    let apply_resp = recv_rpc(&mut rpc_rx, 8).await;
    assert_eq!(apply_resp["result"]["isError"], false);
    assert_eq!(apply_resp["result"]["structuredContent"]["changed"], true);
    assert_eq!(apply_resp["result"]["structuredContent"]["toHz"], 240);

    // 8. 模拟焦点劫持事件并验证 rig-check.focus_hijacked 与 rig-check.focus_history
    engine.focus_store().record_event(FocusEventItem {
        timestamp: "2026-12-08T08:10:00Z".to_string(),
        pid: 1001,
        process_name: "cs2.exe".to_string(),
        window_title: "Counter-Strike 2".to_string(),
        rect: [0, 0, 2560, 1440],
        is_fullscreen: true,
    });
    engine.focus_store().record_event(FocusEventItem {
        timestamp: "2026-12-08T08:10:03Z".to_string(),
        pid: 2002,
        process_name: "Updater.exe".to_string(),
        window_title: "Software Update".to_string(),
        rect: [500, 300, 1100, 700],
        is_fullscreen: false,
    });

    assert!(
        wait_for_bridge_event(
            &mut seen_bridge,
            &mut bridge_rx,
            Duration::from_secs(3),
            |m, p| {
                m == "kotone/event.emit"
                    && p["event"] == "rig-check.focus_hijacked"
                    && p["data"]["hijackerProcess"] == "Updater.exe"
            }
        )
        .await
        .is_some(),
        "expected rig-check.focus_hijacked event"
    );

    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "rig-check.focus_history", "arguments": { "limit": 10 } }
        }))
        .unwrap();
    let focus_resp = recv_rpc(&mut rpc_rx, 9).await;
    assert_eq!(focus_resp["result"]["isError"], false);
    assert_eq!(
        focus_resp["result"]["structuredContent"]["hijacks"][0]["hijackerProcess"],
        "Updater.exe"
    );

    // 9. rig-check.crash_report -> triggers rig-check.crash_detected & state patch
    out_tx
        .send(json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "rig-check.crash_report", "arguments": { "hours": 24 } }
        }))
        .unwrap();
    let crash_resp = recv_rpc(&mut rpc_rx, 10).await;
    assert_eq!(crash_resp["result"]["isError"], false);
    assert_eq!(crash_resp["result"]["structuredContent"]["count"], 1);
    assert_eq!(
        crash_resp["result"]["structuredContent"]["events"][0]["eventId"],
        4101
    );

    assert!(
        wait_for_bridge_event(
            &mut seen_bridge,
            &mut bridge_rx,
            Duration::from_secs(3),
            |m, p| {
                m == "kotone/event.emit"
                    && p["event"] == "rig-check.crash_detected"
                    && p["data"]["eventId"] == 4101
            }
        )
        .await
        .is_some(),
        "expected rig-check.crash_detected event"
    );

    reader_task.abort();
    let _ = reader_task.await;
    drop(out_tx);
    let _ = writer_task.await;
    tokio::time::timeout(Duration::from_secs(3), server_handle)
        .await
        .expect("server should shut down cleanly")
        .unwrap()
        .unwrap();
}
