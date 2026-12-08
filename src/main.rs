//! `kotone-plugin-rig-check.exe`：基于 MCP 2025-11-25 的纯用户态游戏整备体检插件。

use std::sync::Arc;

use kotone_plugin_rig_check::bridge;
use kotone_plugin_rig_check::engine::{RigCheckEngine, WinRigProvider};
use kotone_plugin_rig_check::model::PluginConfig;

const HELP: &str = "kotone-plugin-rig-check：游戏整备体检插件（MCP 2025-11-25）。
由 MCP 宿主（如 Kotone）经标准输入输出启动。
纯用户态提供高刷屏降频检查与恢复、电源与输入隐患排查、WASAPI 音频通道音量与设备切换、网关 ICMP 探测、焦点劫持追踪与事件日志崩溃取证。";

#[tokio::main]
async fn main() {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("--version" | "-V") => {
            println!("{} {}", bridge::NAME, bridge::VERSION);
            return;
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            return;
        }
        Some(other) => {
            eprintln!("不认识的参数：{other}\n\n{HELP}");
            std::process::exit(2);
        }
        None => {}
    }

    let provider = Arc::new(WinRigProvider::new());
    let engine = RigCheckEngine::new(PluginConfig::default(), provider);
    if let Err(err) = bridge::serve_stdio(engine).await {
        eprintln!("MCP 服务运行失败：{err}");
        std::process::exit(1);
    }
}
