--[[kotone
id = "pre-game-rig-check"
name = "开局前自动整备体检"
description = "检测到游戏启动时，自动执行一次纯用户态硬件与系统整备体检，若发现降刷新率、电池省电、蓝牙 HFP 降级或代理开启等隐患立即提醒。"
on = { event = ["game-library.started"] }
default_enabled = true

[[params]]
id = "notify_mode"
type = "enum"
label = "发现问题时的提醒方式"
description = "检测到隐患时如何提醒：say 用语音提醒，line 仅在悬浮窗展示提示行。"
options = ["say", "line"]
default = "say"
tags = ["体检", "提醒", "开局"]

[[params]]
id = "warn_min_severity"
type = "enum"
label = "触发提醒的最低等级"
description = "critical 仅严重问题（如高刷掉回 60Hz、蓝牙 HFP）才提醒；warning 包含电池模式、代理开启等常规警告。"
options = ["warning", "critical"]
default = "warning"
tags = ["等级", "阈值"]
]]
local ok, res = pcall(function()
  return tool("rig-check.inspect", {})
end)

if not ok or type(res) ~= "table" then
  return
end

local issues = res.issues
if type(issues) ~= "table" or #issues == 0 then
  return
end

local min_sev = args.warn_min_severity or "warning"
local picked = {}
for _, item in ipairs(issues) do
  if type(item) == "table" then
    local sev = item.severity
    if sev == "critical" or (min_sev == "warning" and sev == "warning") then
      table.insert(picked, item.summary or item.code or "未知异常")
    end
  end
end

if #picked == 0 then
  return
end

local top_msg = picked[1]
local extra = #picked > 1 and string.format("（共 %d 项隐患）", #picked) or ""
local msg = string.format("整备体检提醒：%s%s", top_msg, extra)
local summary = "整备体检 · " .. top_msg .. extra

card{
  summary = summary,
  key = "rig-check:pre-game",
  ui = { uri = "ui://rig-check/cards/report", data = res },
}

if args.notify_mode == "line" then
  line(summary, { tone = "bad" })
else
  say(msg, { urgency = 1, expires = 20 })
  line(summary, { tone = "bad" })
end
