//! 只读 Windows 事件日志崩溃取证（EventID 1000 AppCrash / 4101 显卡驱动 TDR / 2004 内存耗尽）。

use chrono::{DateTime, Duration, Utc};

use crate::model::{CrashKind, CrashReportItem};

fn extract_tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let rest = &xml[start..];
    let end = rest.find(&close)?;
    Some(rest[..end].trim())
}

fn extract_attr<'a>(fragment: &'a str, attr: &str) -> Option<&'a str> {
    for quote in ['\'', '"'] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = fragment.find(&needle) {
            let after = &fragment[pos + needle.len()..];
            if let Some(end) = after.find(quote) {
                return Some(&after[..end]);
            }
        }
    }
    None
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[derive(Debug)]
struct EventDataEntry {
    name: Option<String>,
    value: String,
}

fn parse_event_data(xml: &str) -> Vec<EventDataEntry> {
    let mut entries = Vec::new();
    let Some(start) = xml.find("<EventData") else {
        return entries;
    };
    let slice = &xml[start..];
    let end = slice.find("</EventData>").unwrap_or(slice.len());
    let body = &slice[..end];

    let mut pos = 0;
    while let Some(rel) = body[pos..].find("<Data") {
        let tag_start = pos + rel;
        let Some(gt_rel) = body[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + gt_rel;
        let open_tag = &body[tag_start..=tag_end];
        let name = extract_attr(open_tag, "Name").map(|s| s.to_string());

        if open_tag.ends_with("/>") {
            entries.push(EventDataEntry {
                name,
                value: String::new(),
            });
            pos = tag_end + 1;
            continue;
        }

        let val_start = tag_end + 1;
        let Some(close_rel) = body[val_start..].find("</Data>") else {
            break;
        };
        let raw_val = &body[val_start..val_start + close_rel];
        entries.push(EventDataEntry {
            name,
            value: unescape_xml(raw_val.trim()),
        });
        pos = val_start + close_rel + "</Data>".len();
    }
    entries
}

fn find_data<'a>(entries: &'a [EventDataEntry], names: &[&str], index: usize) -> Option<&'a str> {
    for &n in names {
        if let Some(e) = entries
            .iter()
            .find(|e| e.name.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(n)))
        {
            if !e.value.is_empty() {
                return Some(e.value.as_str());
            }
        }
    }
    entries
        .get(index)
        .map(|e| e.value.as_str())
        .filter(|s| !s.is_empty())
}

/// 纯 Rust 解析 Windows Event Log XML 文本，提取 1000（AppCrash）、4101（显卡 TDR）、2004（OOM）。
pub fn parse_event_xml(xml: &str) -> Option<CrashReportItem> {
    let event_id: u32 = extract_tag_text(xml, "EventID")?.parse().ok()?;
    let kind = match event_id {
        1000 => CrashKind::AppCrash,
        4101 => CrashKind::GpuTdr,
        2004 => CrashKind::Oom,
        _ => return None,
    };

    let provider = xml
        .find("<Provider")
        .and_then(|p| {
            let sub = &xml[p..];
            let end = sub.find('>')?;
            extract_attr(&sub[..end], "Name")
        })
        .unwrap_or("Windows")
        .to_string();

    let timestamp = xml
        .find("<TimeCreated")
        .and_then(|p| {
            let sub = &xml[p..];
            let end = sub.find('>')?;
            extract_attr(&sub[..end], "SystemTime")
        })
        .unwrap_or("")
        .to_string();

    let data = parse_event_data(xml);

    match kind {
        CrashKind::AppCrash => {
            let process_name = find_data(&data, &["AppName", "FaultingApplicationName"], 0)
                .unwrap_or("未知程序")
                .to_string();
            let module_name = find_data(&data, &["ModuleName", "FaultingModuleName"], 3)
                .unwrap_or("未知模块")
                .to_string();
            let exc = find_data(&data, &["ExceptionCode"], 6).map(|s| s.to_string());
            let exc_str = exc.as_deref().unwrap_or("未知异常码");
            let summary = format!(
                "应用程序崩溃（EventID 1000）：{process_name} 在模块 {module_name} 处异常退出（{exc_str}）"
            );
            Some(CrashReportItem {
                event_id,
                kind,
                provider,
                process_name,
                module_name,
                exception_code: exc,
                summary,
                timestamp,
            })
        }
        CrashKind::GpuTdr => {
            let driver = find_data(&data, &["DisplayDriver", "DriverName"], 0)
                .unwrap_or("显示驱动程序")
                .to_string();
            let summary = format!(
                "显卡驱动超时重置 TDR（EventID 4101）：显示器驱动程序「{driver}」已停止响应并成功恢复"
            );
            Some(CrashReportItem {
                event_id,
                kind,
                provider,
                process_name: driver.clone(),
                module_name: driver,
                exception_code: None,
                summary,
                timestamp,
            })
        }
        CrashKind::Oom => {
            let top_proc = find_data(&data, &["Process1Name", "ResourceExhaustionDescription"], 2)
                .unwrap_or("系统虚拟内存")
                .to_string();
            let summary = format!(
                "系统内存资源耗尽告警（EventID 2004）：Windows 检测到虚拟内存不足（高占用组件：{top_proc}）"
            );
            Some(CrashReportItem {
                event_id,
                kind,
                provider,
                process_name: top_proc,
                module_name: "VirtualMemory".to_string(),
                exception_code: None,
                summary,
                timestamp,
            })
        }
    }
}

#[cfg(windows)]
struct EvtHandleGuard(windows::Win32::System::EventLog::EVT_HANDLE);

#[cfg(windows)]
impl Drop for EvtHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::System::EventLog::EvtClose(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn query_channel_events(
    channel: &str,
    xpath: &str,
    cutoff: DateTime<Utc>,
    max_items: usize,
) -> Vec<CrashReportItem> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows::Win32::System::EventLog::{
        EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender,
        EvtRenderEventXml, EVT_HANDLE,
    };

    let ch_wide: Vec<u16> = channel.encode_utf16().chain(std::iter::once(0)).collect();
    let xp_wide: Vec<u16> = xpath.encode_utf16().chain(std::iter::once(0)).collect();

    let Ok(q_handle) = (unsafe {
        EvtQuery(
            None,
            PCWSTR(ch_wide.as_ptr()),
            PCWSTR(xp_wide.as_ptr()),
            EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
        )
    }) else {
        return Vec::new();
    };
    let _q_guard = EvtHandleGuard(q_handle);

    let mut out = Vec::new();
    let mut handles = [0isize; 16];
    let mut scanned = 0usize;

    loop {
        let mut returned: u32 = 0;
        let ok = unsafe { EvtNext(q_handle, &mut handles, 1000, 0, &mut returned) };
        if ok.is_err() || returned == 0 {
            break;
        }

        let mut stop_older = false;
        for &raw in handles.iter().take(returned as usize) {
            let ev_handle = EVT_HANDLE(raw);
            let _ev_guard = EvtHandleGuard(ev_handle);
            scanned += 1;

            let mut used: u32 = 0;
            let mut prop_count: u32 = 0;
            let _ = unsafe {
                EvtRender(
                    None,
                    ev_handle,
                    EvtRenderEventXml.0,
                    0,
                    None,
                    &mut used,
                    &mut prop_count,
                )
            };
            if !(4..=256 * 1024).contains(&used) {
                continue;
            }
            let mut buf = vec![0u8; used as usize];
            let render_res = unsafe {
                EvtRender(
                    None,
                    ev_handle,
                    EvtRenderEventXml.0,
                    used,
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut used,
                    &mut prop_count,
                )
            };
            if render_res.is_err() {
                if unsafe { windows::Win32::Foundation::GetLastError() }
                    == ERROR_INSUFFICIENT_BUFFER
                {
                    continue;
                }
                continue;
            }

            let xml = crate::model::utf16_le_bytes_to_string(&buf[..used as usize]);

            if let Some(item) = parse_event_xml(&xml) {
                if let Ok(ts) = DateTime::parse_from_rfc3339(&item.timestamp) {
                    if ts.with_timezone(&Utc) < cutoff {
                        stop_older = true;
                        break;
                    }
                }
                out.push(item);
                if out.len() >= max_items {
                    stop_older = true;
                    break;
                }
            }
        }

        if stop_older || scanned >= 120 {
            break;
        }
    }

    out
}

#[cfg(windows)]
pub fn query_crash_reports(hours: u32) -> Vec<CrashReportItem> {
    let clamped = hours.clamp(1, 168);
    let cutoff = Utc::now() - Duration::hours(clamped as i64);

    let mut items = Vec::new();
    items.extend(query_channel_events(
        "Application",
        "*[System[(EventID=1000)]]",
        cutoff,
        30,
    ));
    items.extend(query_channel_events(
        "System",
        "*[System[(EventID=4101 or EventID=2004)]]",
        cutoff,
        30,
    ));

    items.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    items.truncate(50);
    items
}

#[cfg(not(windows))]
pub fn query_crash_reports(_hours: u32) -> Vec<CrashReportItem> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_event_1000_app_crash_xml() {
        let xml = r#"<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>
  <System>
    <Provider Name='Application Error' Guid='{a0e9b465-b939-57d7-b27d-95d8e925ff57}'/>
    <EventID>1000</EventID>
    <TimeCreated SystemTime='2026-12-08T08:12:34.5678901Z'/>
  </System>
  <EventData>
    <Data Name='AppName'>ELDENRING.exe</Data>
    <Data Name='AppVersion'>2.6.0.0</Data>
    <Data Name='AppTimeStamp'>66000000</Data>
    <Data Name='ModuleName'>nvwgf2umx.dll</Data>
    <Data Name='ModuleVersion'>32.0.15.6614</Data>
    <Data Name='ModuleTimeStamp'>66000001</Data>
    <Data Name='ExceptionCode'>c0000005</Data>
  </EventData>
</Event>"#;
        let item = parse_event_xml(xml).expect("should parse EventID 1000");
        assert_eq!(item.event_id, 1000);
        assert_eq!(item.kind, CrashKind::AppCrash);
        assert_eq!(item.process_name, "ELDENRING.exe");
        assert_eq!(item.module_name, "nvwgf2umx.dll");
        assert_eq!(item.exception_code.as_deref(), Some("c0000005"));
        assert!(item.summary.contains("ELDENRING.exe"));
        assert!(item.summary.contains("c0000005"));
    }

    #[test]
    fn parses_event_4101_tdr_and_2004_oom_xml() {
        let tdr_xml = r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
  <System>
    <Provider Name="Display"/>
    <EventID>4101</EventID>
    <TimeCreated SystemTime="2026-12-08T07:50:11.0000000Z"/>
  </System>
  <EventData>
    <Data>nvlddmkm</Data>
  </EventData>
</Event>"#;
        let tdr = parse_event_xml(tdr_xml).expect("should parse EventID 4101");
        assert_eq!(tdr.event_id, 4101);
        assert_eq!(tdr.kind, CrashKind::GpuTdr);
        assert_eq!(tdr.process_name, "nvlddmkm");
        assert!(tdr.summary.contains("TDR"));

        let oom_xml = r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
  <System>
    <Provider Name="Microsoft-Windows-Resource-Exhaustion-Detector"/>
    <EventID>2004</EventID>
    <TimeCreated SystemTime="2026-12-08T06:10:00.0000000Z"/>
  </System>
  <EventData>
    <Data Name="ResourceExhaustionDescription">Windows 成功诊断出虚拟内存不足的情况。</Data>
    <Data Name="Process1Name">chrome.exe</Data>
  </EventData>
</Event>"#;
        let oom = parse_event_xml(oom_xml).expect("should parse EventID 2004");
        assert_eq!(oom.event_id, 2004);
        assert_eq!(oom.kind, CrashKind::Oom);
        assert_eq!(oom.process_name, "chrome.exe");
        assert!(oom.summary.contains("chrome.exe"));
    }
}
