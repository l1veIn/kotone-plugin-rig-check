--[[kotone
id = "post-crash-forensics"
name = "退出后自动崩溃取证摘要"
description = "检测到游戏退出后，自动只读检查最近 1 小时内是否存在应用崩溃（1000）、显卡驱动重置（4101）或内存耗尽（2004）记录并汇总提示。"
on = { event = ["game-library.stopped"] }
default_enabled = true

[[params]]
id = "lookback_hours"
type = "number"
label = "回溯排查时长（小时）"
description = "游戏退出后回溯检查多少小时内的 Windows 系统崩溃与掉驱动日志。"
default = 1
min = 1
max = 24
tags = ["崩溃", "日志", "取证"]

[[params]]
id = "notify_mode"
type = "enum"
label = "发现崩溃时的提醒方式"
description = "检测到近期崩溃或掉驱动事件时：say 语音播报摘要，line 在悬浮窗展示警示行。"
options = ["line", "say"]
default = "line"
tags = ["提醒", "崩溃"]
]]
local hrs = math.floor(tonumber(args.lookback_hours) or 1)
if hrs < 1 then hrs = 1 end

local ok, res = pcall(function()
  return tool("rig-check.crash_report", { hours = hrs })
end)

if not ok or type(res) ~= "table" then
  return
end

local events = res.events
if type(events) ~= "table" or #events == 0 then
  return
end

local latest = events[1]
if type(latest) ~= "table" then
  return
end

local summary = latest.summary or string.format("事件 %s：%s", tostring(latest.eventId or ""), tostring(latest.processName or "未知组件"))
local text = string.format("崩溃取证 · 最近 %d 小时发现 %d 条记录：%s", hrs, #events, summary)

card{
  summary = text,
  key = "rig-check:post-crash",
  ui = { uri = "ui://rig-check/cards/crash", data = res },
}

if args.notify_mode == "say" then
  say(text, { urgency = 1, expires = 25 })
end
line(text, { tone = "bad" })
