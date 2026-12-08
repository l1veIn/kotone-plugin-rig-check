# kotone-plugin-rig-check

[Kotone](https://github.com/l1veIn/kotone) 的纯用户态「游戏整备体检」插件，遵循 **Kotone 插件标准 0.2**（MCP `2025-11-25` + MCP Apps `2026-01-26`）。

- **100% 纯用户态与反作弊友好**：零内核驱动（不含 `WinRing0`、`InpOut32` 等）、不读取任何游戏内存、不注入进程、不做破坏性系统精简或底层注册表篡改；所有调节均完全可逆；
- **显示刷新率检测与安全恢复**：通过 `EnumDisplaySettingsW` 检测当前分辨率支持的最大刷新率（如 240Hz/144Hz 掉回 60Hz），`rig-check.restore_max_refresh` 先执行 `CDS_TEST` 预演校验再应用恢复；
- **电源与输入隐患排查**：读取 `GetSystemPowerStatus` 与活跃电源计划识别电池供电/节能模式；检测鼠标加速（`SPI_GETMOUSE`）、粘滞键连按提示（`SPI_GETSTICKYKEYS`）及 XInput 手柄静置摇杆漂移；
- **WASAPI 音频通道与蓝牙 HFP 诊断**：识别默认音频端点是否误落入蓝牙 HFP 16kHz 免提低音质模式；支持按进程名/PID 调节应用音频通道音量与静音（`rig-check.set_app_volume`），以及用户态 `IPolicyConfig` 切换默认播放/录音设备（`rig-check.switch_audio_device`）；
- **网络与资源探测**：读取 WinINET 代理、识别多个启用的 TUN/VPN/加速虚拟网卡冲突、原生 `IcmpSendEcho` 测试默认网关延时与丢包率（不闪黑框）、统计高占用进程，并支持可选 `nvidia-smi.exe`（`CREATE_NO_WINDOW`、3 秒超时）；
- **焦点劫持与崩溃取证**：纯用户态只读 `SetWinEventHook` 追踪抢占全屏游戏焦点的后台窗口（`rig-check.focus_history`），以及只读检索 Windows 事件日志中的 AppCrash（`1000`）、显卡驱动重置 TDR（`4101`）与内存耗尽（`2004`）记录（`rig-check.crash_report`）；
- **零闪烁控制面板**：`ui://rig-check/home` 支持就地数值刷新、滑块拖拽隔离防打断、可折叠使用引导与中英双语切换。

## 工具清单（`[[tools]]`）

| 工具 | 影响分级 | 说明 | 参数 |
| --- | --- | --- | --- |
| `rig-check.inspect` | `read` | 执行全量整备体检并返回健康评分与子系统快照 | 无 |
| `rig-check.set_app_volume` | `local` | 调节指定应用音频通道的音量（0-100）或静音状态 | `process`, `volume?`, `mute?` |
| `rig-check.switch_audio_device` | `local` | 切换 Windows 默认播放或录音硬件端点 | `deviceId?`, `name?`, `flow?`, `role?` |
| `rig-check.restore_max_refresh` | `local` | 先经 `CDS_TEST` 校验再恢复当前分辨率最高刷新率 | `dryRun?` |
| `rig-check.focus_history` | `read` | 查看最近前台切换与全屏焦点抢占记录 | `limit?` |
| `rig-check.crash_report` | `read` | 只读查询 EventID 1000 / 4101 / 2004 崩溃日志 | `hours?` |

## 编译与测试

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test -j 4
cargo build --release -j 4
```

---

## English

Pure user-mode pre-game diagnostics, WASAPI per-app audio mixer, focus hijack tracker, and Event Log crash forensics plugin for [Kotone](https://github.com/l1veIn/kotone).

- **100% Pure User-Mode & Anti-Cheat Safe**: Zero kernel drivers, zero game memory reads, zero process injection, and reversible user-mode actions only;
- **Display & Power**: Detects refresh-rate drops (e.g., 240Hz down to 60Hz) with `CDS_TEST`-validated restore (`rig-check.restore_max_refresh`), AC vs battery status, and Power Saver plan detection;
- **Input & Audio**: Checks mouse acceleration, Sticky Keys prompt, XInput stick drift, Bluetooth HFP 16kHz profile degradation, per-app WASAPI volume/mute (`rig-check.set_app_volume`), and default endpoint switching (`rig-check.switch_audio_device`);
- **Network & GPU**: Checks system proxy, conflicting TUN/VPN adapters, native `IcmpSendEcho` gateway latency, top processes, and optional `nvidia-smi.exe` (3s timeout, graceful skip when absent);
- **Focus & Crash Forensics**: Read-only `SetWinEventHook` fullscreen focus hijack history (`rig-check.focus_history`) and Windows Event Log queries for EventID 1000 / 4101 / 2004 (`rig-check.crash_report`).
