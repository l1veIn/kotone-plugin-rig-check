//! MCP 工具分发：`rig-check.inspect`、`rig-check.set_app_volume`、`rig-check.switch_audio_device`、`rig-check.restore_max_refresh`、`rig-check.focus_history`、`rig-check.crash_report`。

use serde_json::{json, Map, Value};

use crate::engine::RigCheckEngine;

pub struct ToolOutcome {
    pub text: String,
    pub structured_content: Value,
    pub is_error: bool,
}

pub fn result_to_mcp_json(outcome: ToolOutcome) -> Value {
    json!({
        "content": [{ "type": "text", "text": outcome.text }],
        "structuredContent": outcome.structured_content,
        "isError": outcome.is_error
    })
}

fn ok_outcome(text: impl Into<String>, structured: Value) -> ToolOutcome {
    ToolOutcome {
        text: text.into(),
        structured_content: structured,
        is_error: false,
    }
}

fn err_outcome(msg: impl Into<String>) -> ToolOutcome {
    let message = msg.into();
    ToolOutcome {
        text: message.clone(),
        structured_content: json!({ "error": message }),
        is_error: true,
    }
}

pub async fn call(
    engine: &RigCheckEngine,
    name: &str,
    args: &Map<String, Value>,
) -> Option<ToolOutcome> {
    match name {
        "rig-check.inspect" => Some(handle_inspect(engine).await),
        "rig-check.set_app_volume" => Some(handle_set_app_volume(engine, args).await),
        "rig-check.switch_audio_device" => Some(handle_switch_audio_device(engine, args).await),
        "rig-check.restore_max_refresh" => Some(handle_restore_max_refresh(engine, args).await),
        "rig-check.focus_history" => Some(handle_focus_history(engine, args)),
        "rig-check.crash_report" => Some(handle_crash_report(engine, args).await),
        _ => None,
    }
}

async fn handle_inspect(engine: &RigCheckEngine) -> ToolOutcome {
    let snap = engine.inspect().await;
    let text = if snap.issue_count == 0 {
        format!(
            "整备体检完成：健康评分 {} 分，未发现硬件或系统隐患",
            snap.health_score
        )
    } else {
        format!(
            "整备体检完成：健康评分 {} 分，共发现 {} 项问题（{} 项严重）",
            snap.health_score, snap.issue_count, snap.critical_count
        )
    };
    ok_outcome(
        text,
        serde_json::to_value(&snap).unwrap_or_else(|_| json!({})),
    )
}

async fn handle_set_app_volume(engine: &RigCheckEngine, args: &Map<String, Value>) -> ToolOutcome {
    let Some(process) = args.get("process").and_then(Value::as_str) else {
        return err_outcome("缺少必填参数 process");
    };
    let volume = args
        .get("volume")
        .and_then(Value::as_u64)
        .map(|v| v.min(100) as u8);
    let mute = args.get("mute").and_then(Value::as_bool);

    match engine.set_app_volume(process, volume, mute).await {
        Ok(res) => {
            let vol_txt = res
                .volume_percent
                .map(|v| format!("音量 {v}%"))
                .unwrap_or_default();
            let mute_txt = res
                .muted
                .map(|m| if m { "已静音" } else { "已取消静音" })
                .unwrap_or_default()
                .to_string();
            let detail = [vol_txt, mute_txt]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("，");
            let text = format!(
                "已调节应用音频通道 [{}]：{}",
                res.process_names.join("、"),
                detail
            );
            ok_outcome(
                text,
                serde_json::to_value(&res).unwrap_or_else(|_| json!({})),
            )
        }
        Err(err) => err_outcome(err),
    }
}

async fn handle_switch_audio_device(
    engine: &RigCheckEngine,
    args: &Map<String, Value>,
) -> ToolOutcome {
    let device_id = args.get("deviceId").and_then(Value::as_str);
    let name = args.get("name").and_then(Value::as_str);
    let flow = args.get("flow").and_then(Value::as_str).unwrap_or("render");
    let role = args.get("role").and_then(Value::as_str).unwrap_or("all");

    match engine
        .switch_audio_device(device_id, name, flow, role)
        .await
    {
        Ok(res) => {
            let text = format!(
                "已切换默认{}设备至「{}」（角色：{}）",
                if res.flow == "capture" {
                    "录音"
                } else {
                    "播放"
                },
                res.device_name,
                res.role
            );
            ok_outcome(
                text,
                serde_json::to_value(&res).unwrap_or_else(|_| json!({})),
            )
        }
        Err(err) => err_outcome(err),
    }
}

async fn handle_restore_max_refresh(
    engine: &RigCheckEngine,
    args: &Map<String, Value>,
) -> ToolOutcome {
    let dry_run = args.get("dryRun").and_then(Value::as_bool).unwrap_or(false);

    match engine.restore_max_refresh(dry_run).await {
        Ok(res) => ok_outcome(
            res.message.clone(),
            serde_json::to_value(&res).unwrap_or_else(|_| json!({})),
        ),
        Err(err) => err_outcome(err),
    }
}

fn handle_focus_history(engine: &RigCheckEngine, args: &Map<String, Value>) -> ToolOutcome {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(20);
    let (enabled, events, hijacks) = engine.focus_history(limit);
    let text = if hijacks.is_empty() {
        format!(
            "焦点监控{}：最近记录 {} 条窗口切换，暂未发现全屏焦点抢占",
            if enabled { "运行中" } else { "已暂停" },
            events.len()
        )
    } else {
        format!(
            "检测到 {} 次疑似焦点劫持（最近一次：{} 抢占了 {}）",
            hijacks.len(),
            hijacks[0].hijacker_process,
            hijacks[0].previous_process
        )
    };
    ok_outcome(
        text,
        json!({
            "enabled": enabled,
            "events": events,
            "hijacks": hijacks,
        }),
    )
}

async fn handle_crash_report(engine: &RigCheckEngine, args: &Map<String, Value>) -> ToolOutcome {
    let hours = args.get("hours").and_then(Value::as_u64).map(|n| n as u32);
    let (lookback, events) = engine.crash_report(hours).await;
    let text = if events.is_empty() {
        format!("最近 {lookback} 小时内未在 Windows 事件日志中发现 1000/4101/2004 崩溃记录")
    } else {
        format!(
            "最近 {lookback} 小时共检索到 {} 条崩溃/掉驱动/内存告警记录（最新：{}）",
            events.len(),
            events[0].summary
        )
    };
    ok_outcome(
        text,
        json!({
            "hours": lookback,
            "count": events.len(),
            "events": events,
        }),
    )
}
