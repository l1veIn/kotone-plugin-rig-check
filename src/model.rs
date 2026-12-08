//! 核心数据模型、配置结构与纯函数健康评分/问题诊断分类器。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfig {
    pub gateway_ping_warn_ms: u32,
    pub enable_focus_monitor: bool,
    pub enable_nvidia_smi: bool,
    pub crash_lookback_hours: u32,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            gateway_ping_warn_ms: 15,
            enable_focus_monitor: true,
            enable_nvidia_smi: true,
            crash_lookback_hours: 24,
        }
    }
}

impl PluginConfig {
    pub fn apply_kotone_settings(&mut self, values: Option<&Map<String, Value>>) {
        let Some(map) = values else {
            return;
        };
        if let Some(v) = map.get("gateway_ping_warn_ms").and_then(Value::as_u64) {
            self.gateway_ping_warn_ms = (v as u32).clamp(1, 500);
        }
        if let Some(v) = map.get("enable_focus_monitor").and_then(Value::as_bool) {
            self.enable_focus_monitor = v;
        }
        if let Some(v) = map.get("enable_nvidia_smi").and_then(Value::as_bool) {
            self.enable_nvidia_smi = v;
        }
        if let Some(v) = map.get("crash_lookback_hours").and_then(Value::as_u64) {
            self.crash_lookback_hours = (v as u32).clamp(1, 168);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IssueSeverity {
    Critical,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigIssue {
    pub category: String,
    pub severity: IssueSeverity,
    pub code: String,
    pub summary: String,
    pub fixable: bool,
    pub action_hint: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    pub current_refresh_hz: Option<u32>,
    pub max_refresh_hz: Option<u32>,
    pub supported_rates_hz: Vec<u32>,
    pub refresh_dropped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerInfo {
    pub on_ac_power: bool,
    pub battery_percent: Option<u8>,
    pub power_plan_name: String,
    pub power_plan_guid: Option<String>,
    pub is_power_saver: bool,
}

impl Default for PowerInfo {
    fn default() -> Self {
        Self {
            on_ac_power: true,
            battery_percent: None,
            power_plan_name: "Unknown".to_string(),
            power_plan_guid: None,
            is_power_saver: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadDrift {
    pub slot: u32,
    pub left_magnitude_pct: u8,
    pub right_magnitude_pct: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
    pub drift_detected: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputInfo {
    pub mouse_accel_enabled: bool,
    pub sticky_keys_enabled: bool,
    pub connected_gamepads: Vec<GamepadDrift>,
    pub stick_drift_detected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub flow: String,
    pub is_default_console: bool,
    pub is_default_comms: bool,
    pub is_hfp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAudioSession {
    pub pid: u32,
    pub process_name: String,
    pub display_name: String,
    pub volume_percent: u8,
    pub muted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSnapshot {
    pub render_devices: Vec<AudioEndpoint>,
    pub capture_devices: Vec<AudioEndpoint>,
    pub default_render_name: Option<String>,
    pub default_capture_name: Option<String>,
    pub hfp_audio_active: bool,
    pub app_sessions: Vec<AppAudioSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInfo {
    pub name: String,
    pub description: String,
    pub is_virtual: bool,
    pub gateway_ipv4: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkInfo {
    pub proxy_enabled: bool,
    pub proxy_server: Option<String>,
    pub gateway_ipv4: Option<String>,
    pub gateway_ping_ms: Option<u32>,
    pub packet_loss_percent: u8,
    pub adapters: Vec<AdapterInfo>,
    pub virtual_adapters: Vec<String>,
    pub virtual_adapter_conflict: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessTopItem {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub temp_c: Option<u32>,
    pub utilization_percent: Option<u32>,
    pub memory_used_mb: Option<u64>,
    pub memory_total_mb: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigInspectSnapshot {
    pub health_score: u8,
    pub issue_count: usize,
    pub critical_count: usize,
    pub issues: Vec<RigIssue>,
    pub display: DisplayInfo,
    pub power: PowerInfo,
    pub input: InputInfo,
    pub audio: AudioSnapshot,
    pub network: NetworkInfo,
    pub top_processes: Vec<ProcessTopItem>,
    pub gpu: Option<GpuInfo>,
    pub inspected_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreRefreshResult {
    pub dry_run: bool,
    pub changed: bool,
    pub from_hz: u32,
    pub to_hz: u32,
    pub width: u32,
    pub height: u32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeSetResult {
    pub matched_count: usize,
    pub process_names: Vec<String>,
    pub volume_percent: Option<u8>,
    pub muted: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSwitchResult {
    pub device_id: String,
    pub device_name: String,
    pub flow: String,
    pub role: String,
    pub is_hfp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusEventItem {
    pub timestamp: String,
    pub pid: u32,
    pub process_name: String,
    pub window_title: String,
    pub rect: [i32; 4],
    pub is_fullscreen: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusHijackItem {
    pub hijacker_process: String,
    pub hijacker_title: String,
    pub previous_process: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashKind {
    AppCrash,
    GpuTdr,
    Oom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportItem {
    pub event_id: u32,
    pub kind: CrashKind,
    pub provider: String,
    pub process_name: String,
    pub module_name: String,
    pub exception_code: Option<String>,
    pub summary: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RigStateSnapshot {
    pub health_score: u8,
    pub issue_count: usize,
    pub critical_count: usize,
    pub current_refresh_hz: Option<u32>,
    pub max_refresh_hz: Option<u32>,
    pub on_ac_power: bool,
    pub battery_percent: Option<u8>,
    pub proxy_enabled: bool,
    pub hfp_audio_active: bool,
    pub gateway_ping_ms: Option<u32>,
    pub last_inspect_at: Option<String>,
    pub last_focus_hijack: Option<FocusHijackItem>,
    pub last_crash_summary: Option<String>,
}

/// 将小端 UTF-16 字节切片解码为去尾空字符的字符串。
pub fn utf16_le_bytes_to_string(bytes: &[u8]) -> String {
    let u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    String::from_utf16_lossy(&u16s)
        .trim_end_matches('\0')
        .trim()
        .to_string()
}

/// 根据采集的各子系统快照计算问题清单与健康评分（0-100）。
pub fn evaluate_issues_and_score(
    display: &DisplayInfo,
    power: &PowerInfo,
    input: &InputInfo,
    audio: &AudioSnapshot,
    network: &NetworkInfo,
    gateway_ping_warn_ms: u32,
) -> (Vec<RigIssue>, u8) {
    let mut issues = Vec::new();
    let mut seen_codes = HashSet::new();

    let mut push_issue = |issue: RigIssue| {
        if seen_codes.insert(issue.code.clone()) {
            issues.push(issue);
        }
    };

    // 1. 显示器高刷降频
    if let (Some(cur), Some(max)) = (display.current_refresh_hz, display.max_refresh_hz) {
        if cur < max {
            let severe = max >= 120 && cur <= 60;
            push_issue(RigIssue {
                category: "display".to_string(),
                severity: if severe {
                    IssueSeverity::Critical
                } else {
                    IssueSeverity::Warning
                },
                code: "DISPLAY_REFRESH_DROPPED".to_string(),
                summary: format!("主显示器当前仅运行在 {cur} Hz，低于该分辨率支持的最高 {max} Hz"),
                fixable: true,
                action_hint: Some("rig-check.restore_max_refresh".to_string()),
            });
        }
    }

    // 2. 电源与电池省电
    if !power.on_ac_power {
        let low_bat = power.battery_percent.is_some_and(|p| p <= 20);
        let pct_txt = power
            .battery_percent
            .map(|p| format!("（剩余电量 {p}%）"))
            .unwrap_or_default();
        push_issue(RigIssue {
            category: "power".to_string(),
            severity: if low_bat {
                IssueSeverity::Critical
            } else {
                IssueSeverity::Warning
            },
            code: "POWER_ON_BATTERY".to_string(),
            summary: format!("当前未接通交流电源，使用电池运行游戏可能触发降频{pct_txt}"),
            fixable: false,
            action_hint: Some("建议接通电源适配器".to_string()),
        });
    }

    if power.is_power_saver {
        push_issue(RigIssue {
            category: "power".to_string(),
            severity: IssueSeverity::Warning,
            code: "POWER_PLAN_SAVER".to_string(),
            summary: format!(
                "当前电源方案为「{}」（节能模式），可能限制处理器睿频",
                power.power_plan_name
            ),
            fixable: false,
            action_hint: Some("建议在 Windows 电源选项切回平衡或高性能".to_string()),
        });
    }

    // 3. 输入隐患：鼠标加速 / 粘滞键连按提示 / 手柄漂移
    if input.mouse_accel_enabled {
        push_issue(RigIssue {
            category: "input".to_string(),
            severity: IssueSeverity::Info,
            code: "INPUT_MOUSE_ACCEL".to_string(),
            summary: "Windows「提高指针精确度」（鼠标加速）已开启，可能影响 FPS 定位一致性"
                .to_string(),
            fixable: false,
            action_hint: Some("可在鼠标属性中关闭提高指针精确度".to_string()),
        });
    }

    if input.sticky_keys_enabled {
        push_issue(RigIssue {
            category: "input".to_string(),
            severity: IssueSeverity::Info,
            code: "INPUT_STICKY_KEYS".to_string(),
            summary: "粘滞键连按提示已启用（连续按五次 Shift 可能弹出系统提示导致切出游戏）"
                .to_string(),
            fixable: false,
            action_hint: Some("可在辅助功能键盘设置中关闭粘滞键触发开关".to_string()),
        });
    }

    if input.stick_drift_detected {
        let slots: Vec<String> = input
            .connected_gamepads
            .iter()
            .filter(|g| g.drift_detected)
            .map(|g| {
                format!(
                    "#{}（左 {}% / 右 {}%）",
                    g.slot + 1,
                    g.left_magnitude_pct,
                    g.right_magnitude_pct
                )
            })
            .collect();
        push_issue(RigIssue {
            category: "input".to_string(),
            severity: IssueSeverity::Warning,
            code: "INPUT_STICK_DRIFT".to_string(),
            summary: format!(
                "检测到手柄静置摇杆偏移超过死区：{}，游戏内可能出现视角/镜头漂移",
                slots.join("、")
            ),
            fixable: false,
            action_hint: Some("建议检查手柄死区或重新插拔校准".to_string()),
        });
    }

    // 4. 蓝牙 HFP 16kHz 免提降级
    if audio.hfp_audio_active {
        let name = audio
            .default_render_name
            .as_deref()
            .or(audio.default_capture_name.as_deref())
            .unwrap_or("蓝牙免提设备");
        push_issue(RigIssue {
            category: "audio".to_string(),
            severity: IssueSeverity::Critical,
            code: "AUDIO_HFP_ACTIVE".to_string(),
            summary: format!(
                "默认音频端点「{name}」处于蓝牙 HFP 免提通话模式（16kHz 单声道低音质），游戏声音会明显变糊"
            ),
            fixable: true,
            action_hint: Some("rig-check.switch_audio_device".to_string()),
        });
    }

    // 5. 网络代理 / 虚拟网卡冲突 / 网关高延时
    if network.proxy_enabled {
        let srv = network
            .proxy_server
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("已配置");
        push_issue(RigIssue {
            category: "network".to_string(),
            severity: IssueSeverity::Warning,
            code: "NET_PROXY_ENABLED".to_string(),
            summary: format!("系统 HTTP 代理处于开启状态（{srv}），部分游戏登录或联机可能受影响"),
            fixable: false,
            action_hint: Some("不需要代理时建议关闭系统代理".to_string()),
        });
    }

    if network.virtual_adapter_conflict {
        push_issue(RigIssue {
            category: "network".to_string(),
            severity: IssueSeverity::Warning,
            code: "NET_VPN_CONFLICT".to_string(),
            summary: format!(
                "检测到多个同时启用的虚拟或加速网卡（{}），可能引发路由冲突或丢包",
                network.virtual_adapters.join("、")
            ),
            fixable: false,
            action_hint: Some("建议仅保留当前使用的单个虚拟网卡".to_string()),
        });
    }

    if let Some(ping_ms) = network.gateway_ping_ms {
        if ping_ms > gateway_ping_warn_ms || network.packet_loss_percent > 0 {
            push_issue(RigIssue {
                category: "network".to_string(),
                severity: if network.packet_loss_percent >= 25 || ping_ms > gateway_ping_warn_ms * 3
                {
                    IssueSeverity::Critical
                } else {
                    IssueSeverity::Warning
                },
                code: "NET_GATEWAY_LATENCY".to_string(),
                summary: format!(
                    "默认网关平均延时 {ping_ms} ms（丢包 {}%，告警阈值 {gateway_ping_warn_ms} ms），请排查 Wi-Fi 信号或网线连接",
                    network.packet_loss_percent
                ),
                fixable: false,
                action_hint: Some("建议优先使用有线千兆连接或靠近路由器".to_string()),
            });
        }
    }

    // 评分扣分逻辑
    let mut score: i32 = 100;
    for issue in &issues {
        match issue.severity {
            IssueSeverity::Critical => score -= 25,
            IssueSeverity::Warning => score -= 12,
            IssueSeverity::Info => score -= 4,
        }
    }
    let clamped = score.clamp(0, 100) as u8;
    (issues, clamped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_healthy_rig_as_100() {
        let display = DisplayInfo {
            width: 2560,
            height: 1440,
            current_refresh_hz: Some(240),
            max_refresh_hz: Some(240),
            supported_rates_hz: vec![240, 144, 60],
            refresh_dropped: false,
        };
        let power = PowerInfo {
            on_ac_power: true,
            battery_percent: None,
            power_plan_name: "高性能".to_string(),
            power_plan_guid: None,
            is_power_saver: false,
        };
        let input = InputInfo::default();
        let audio = AudioSnapshot::default();
        let network = NetworkInfo {
            gateway_ping_ms: Some(2),
            ..NetworkInfo::default()
        };

        let (issues, score) =
            evaluate_issues_and_score(&display, &power, &input, &audio, &network, 15);
        assert!(issues.is_empty());
        assert_eq!(score, 100);
    }

    #[test]
    fn flags_60hz_drop_battery_hfp_mouse_accel_and_proxy() {
        let display = DisplayInfo {
            width: 2560,
            height: 1440,
            current_refresh_hz: Some(60),
            max_refresh_hz: Some(240),
            supported_rates_hz: vec![240, 144, 60],
            refresh_dropped: true,
        };
        let power = PowerInfo {
            on_ac_power: false,
            battery_percent: Some(45),
            power_plan_name: "节能".to_string(),
            power_plan_guid: None,
            is_power_saver: true,
        };
        let input = InputInfo {
            mouse_accel_enabled: true,
            sticky_keys_enabled: true,
            connected_gamepads: Vec::new(),
            stick_drift_detected: false,
        };
        let audio = AudioSnapshot {
            default_render_name: Some("Headphones (WH-1000XM5 Hands-Free AG Audio)".to_string()),
            hfp_audio_active: true,
            ..AudioSnapshot::default()
        };
        let network = NetworkInfo {
            proxy_enabled: true,
            proxy_server: Some("127.0.0.1:7890".to_string()),
            virtual_adapters: vec!["Clash".to_string(), "Wintun".to_string()],
            virtual_adapter_conflict: true,
            gateway_ping_ms: Some(30),
            packet_loss_percent: 0,
            ..NetworkInfo::default()
        };

        let (issues, score) =
            evaluate_issues_and_score(&display, &power, &input, &audio, &network, 15);
        let codes: Vec<&str> = issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"DISPLAY_REFRESH_DROPPED"));
        assert!(codes.contains(&"POWER_ON_BATTERY"));
        assert!(codes.contains(&"POWER_PLAN_SAVER"));
        assert!(codes.contains(&"INPUT_MOUSE_ACCEL"));
        assert!(codes.contains(&"INPUT_STICKY_KEYS"));
        assert!(codes.contains(&"AUDIO_HFP_ACTIVE"));
        assert!(codes.contains(&"NET_PROXY_ENABLED"));
        assert!(codes.contains(&"NET_VPN_CONFLICT"));
        assert!(codes.contains(&"NET_GATEWAY_LATENCY"));
        assert!(score < 20);
    }
}
