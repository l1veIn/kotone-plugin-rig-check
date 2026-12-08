---
name: rig-check
description: 玩家要检查电脑是不是降频掉刷新率了、电源是不是省电模式、游戏是不是突然切出弹回桌面、蓝牙耳机音质变糊（HFP）、调某个软件音量、切换默认耳机/音响，或游戏闪退掉驱动想查崩溃原因时先读这个技能。
---

# 游戏整备体检（rig-check）

纯用户态 Windows 开局整备体检、应用音频通道混音与系统崩溃/焦点取证插件。严禁使用任何内核驱动、游戏内存读取或进程注入。

## 工具清单

- `rig-check.inspect`（只读）：执行全量整备体检，返回健康评分（0-100）、阻塞与告警问题列表，以及显示器刷新率、电源方案与电池、鼠标加速/粘滞键连按提示/手柄摇杆漂移、音频设备与蓝牙 HFP 检测、应用音频通道音量列表、网关 ICMP 延时/代理/虚拟网卡、高占用进程和可选 NVIDIA GPU 信息。
- `rig-check.restore_max_refresh`（本地修改）：检测当前分辨率支持的最高刷新率，先经过 `CDS_TEST` 安全校验，再恢复最高刷新率；支持 `dryRun = true` 仅预览不改动。
- `rig-check.set_app_volume`（本地修改）：按进程名（如 `discord.exe`）、显示名或 PID 调节应用音频通道音量（`0-100`）与静音状态（`mute`）。
- `rig-check.switch_audio_device`（本地修改）：切换 Windows 默认播放（`render`）或录音（`capture`）设备，支持按 `deviceId` 或名称关键词 `name` 匹配，可选 `role`（`all` / `console` / `communications`）。
- `rig-check.focus_history`（只读）：查看最近前台窗口切换记录与疑似焦点劫持（弹回桌面）追踪结果。
- `rig-check.crash_report`（只读）：只读检索 Windows 事件日志中的 AppCrash（1000）、显卡驱动重置 TDR（4101）和内存耗尽（2004）事件并给出诊断摘要。

## 共享状态字段（`state("rig-check.*")`）

- `healthScore` / `issueCount` / `criticalCount`：健康评分与问题计数；
- `currentRefreshHz` / `maxRefreshHz`：当前与最高刷新率；
- `onAcPower` / `batteryPercent`：交流电源状态与电池电量；
- `proxyEnabled` / `hfpAudioActive` / `gatewayPingMs`：代理开关、蓝牙 HFP 降级与网关延时；
- `lastInspectAt` / `lastFocusHijack` / `lastCrashSummary`：最近体检时间、焦点劫持与崩溃取证摘要。

## 交互原则

1. 开局前或玩家反馈卡顿/掉帧时，先调用 `rig-check.inspect` 诊断，再对明确可修复项（如高刷屏掉到 60Hz、误切到蓝牙 Hands-Free 设备）给出可执行建议或征求同意后调用工具修复。
2. 当玩家遇到游戏突然弹回桌面时，调用 `rig-check.focus_history` 找出抢占焦点的外部程序并提醒关闭其弹窗。
3. 当游戏闪退或黑屏后，调用 `rig-check.crash_report` 排查是应用自身崩溃（1000）、显卡驱动重置（4101）还是内存不足（2004）。
