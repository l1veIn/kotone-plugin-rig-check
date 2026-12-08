//! 显示刷新率检测/恢复（EnumDisplaySettingsW / ChangeDisplaySettingsW）与电源/电池/电源计划检查。

use std::collections::BTreeSet;

use crate::model::{DisplayInfo, PowerInfo, RestoreRefreshResult};

/// 纯函数：判断电源方案名称或 GUID 是否属于节能模式。
pub fn is_power_saver_scheme(guid_str: Option<&str>, friendly_name: &str) -> bool {
    if let Some(g) = guid_str {
        if g.eq_ignore_ascii_case("a1841308-3541-4fab-bc81-f71556f20b4a") {
            return true;
        }
    }
    let lower = friendly_name.to_ascii_lowercase();
    friendly_name.contains("节能")
        || friendly_name.contains("省电")
        || lower.contains("power saver")
        || lower.contains("battery saver")
        || lower.contains("best power efficiency")
}

#[cfg(windows)]
pub fn inspect_display_and_power() -> (DisplayInfo, PowerInfo) {
    (inspect_display_win(), inspect_power_win())
}

#[cfg(not(windows))]
pub fn inspect_display_and_power() -> (DisplayInfo, PowerInfo) {
    (DisplayInfo::default(), PowerInfo::default())
}

#[cfg(windows)]
fn inspect_display_win() -> DisplayInfo {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
    };

    let mut cur = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut cur) };
    if !ok.as_bool() || cur.dmPelsWidth == 0 || cur.dmPelsHeight == 0 {
        return DisplayInfo::default();
    }

    let width = cur.dmPelsWidth;
    let height = cur.dmPelsHeight;
    let bpp = cur.dmBitsPerPel;
    let cur_hz = cur.dmDisplayFrequency;

    let mut rates = BTreeSet::new();
    if cur_hz > 0 {
        rates.insert(cur_hz);
    }

    let mut mode_idx: u32 = 0;
    loop {
        let mut mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let has_mode = unsafe {
            EnumDisplaySettingsW(
                PCWSTR::null(),
                ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                &mut mode,
            )
        };
        if !has_mode.as_bool() {
            break;
        }
        if mode.dmPelsWidth == width
            && mode.dmPelsHeight == height
            && (bpp == 0 || mode.dmBitsPerPel == bpp)
            && mode.dmDisplayFrequency > 1
        {
            rates.insert(mode.dmDisplayFrequency);
        }
        mode_idx = mode_idx.saturating_add(1);
        if mode_idx > 4096 {
            break;
        }
    }

    let max_hz = rates.iter().copied().max().unwrap_or(cur_hz);
    let supported_rates_hz: Vec<u32> = rates.into_iter().rev().collect();
    let refresh_dropped = cur_hz > 0 && max_hz > cur_hz;

    DisplayInfo {
        width,
        height,
        current_refresh_hz: if cur_hz > 0 { Some(cur_hz) } else { None },
        max_refresh_hz: if max_hz > 0 { Some(max_hz) } else { None },
        supported_rates_hz,
        refresh_dropped,
    }
}

#[cfg(windows)]
pub fn restore_max_refresh(dry_run: bool) -> Result<RestoreRefreshResult, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsW, EnumDisplaySettingsW, CDS_TEST, CDS_UPDATEREGISTRY, DEVMODEW,
        DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS,
        ENUM_DISPLAY_SETTINGS_MODE,
    };

    let mut cur = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if !unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut cur) }.as_bool() {
        return Err("无法读取当前显示器设置（可能是无头或远程会话环境）".to_string());
    }

    let width = cur.dmPelsWidth;
    let height = cur.dmPelsHeight;
    let bpp = cur.dmBitsPerPel;
    let from_hz = cur.dmDisplayFrequency;

    let mut best_mode: Option<DEVMODEW> = None;
    let mut best_hz = from_hz;

    let mut idx: u32 = 0;
    loop {
        let mut mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplaySettingsW(PCWSTR::null(), ENUM_DISPLAY_SETTINGS_MODE(idx), &mut mode)
        }
        .as_bool()
        {
            break;
        }
        if mode.dmPelsWidth == width
            && mode.dmPelsHeight == height
            && (bpp == 0 || mode.dmBitsPerPel == bpp)
            && mode.dmDisplayFrequency > best_hz
        {
            best_hz = mode.dmDisplayFrequency;
            best_mode = Some(mode);
        }
        idx = idx.saturating_add(1);
        if idx > 4096 {
            break;
        }
    }

    if best_hz <= from_hz || best_mode.is_none() {
        return Ok(RestoreRefreshResult {
            dry_run,
            changed: false,
            from_hz,
            to_hz: from_hz,
            width,
            height,
            message: format!("当前 {width}x{height} 已处于最高刷新率 {from_hz} Hz，无需切换"),
        });
    }

    let mut target = cur;
    target.dmDisplayFrequency = best_hz;
    target.dmFields = DM_DISPLAYFREQUENCY;

    let test_rc = unsafe { ChangeDisplaySettingsW(Some(&target), CDS_TEST) };
    if test_rc != DISP_CHANGE_SUCCESSFUL {
        return Err(format!(
            "CDS_TEST 预校验未通过（错误码 {}），已安全中止未改动显示设置",
            test_rc.0
        ));
    }

    if dry_run {
        return Ok(RestoreRefreshResult {
            dry_run: true,
            changed: false,
            from_hz,
            to_hz: best_hz,
            width,
            height,
            message: format!(
                "预演校验通过：{width}x{height} 可安全从 {from_hz} Hz 恢复至 {best_hz} Hz（dryRun 未实际应用）"
            ),
        });
    }

    let apply_rc = unsafe { ChangeDisplaySettingsW(Some(&target), CDS_UPDATEREGISTRY) };
    if apply_rc != DISP_CHANGE_SUCCESSFUL {
        return Err(format!(
            "应用最高刷新率 {best_hz} Hz 失败（错误码 {}）",
            apply_rc.0
        ));
    }

    Ok(RestoreRefreshResult {
        dry_run: false,
        changed: true,
        from_hz,
        to_hz: best_hz,
        width,
        height,
        message: format!("已安全将 {width}x{height} 刷新率从 {from_hz} Hz 恢复至 {best_hz} Hz"),
    })
}

#[cfg(not(windows))]
pub fn restore_max_refresh(dry_run: bool) -> Result<RestoreRefreshResult, String> {
    Ok(RestoreRefreshResult {
        dry_run,
        changed: false,
        from_hz: 60,
        to_hz: 60,
        width: 1920,
        height: 1080,
        message: "非 Windows 环境不支持刷新率切换".to_string(),
    })
}

#[cfg(windows)]
fn inspect_power_win() -> PowerInfo {
    use windows::core::GUID;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::System::Power::{
        GetSystemPowerStatus, PowerGetActiveScheme, PowerReadFriendlyName, SYSTEM_POWER_STATUS,
    };

    let mut on_ac_power = true;
    let mut battery_percent = None;

    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
        on_ac_power = status.ACLineStatus != 0;
        if status.BatteryFlag != 128
            && status.BatteryFlag != 255
            && status.BatteryLifePercent <= 100
        {
            battery_percent = Some(status.BatteryLifePercent);
        }
    }

    let mut power_plan_name = "平衡".to_string();
    let mut power_plan_guid = None;

    let mut guid_ptr: *mut GUID = std::ptr::null_mut();
    let err = unsafe { PowerGetActiveScheme(None, &mut guid_ptr) };
    if err.is_ok() && !guid_ptr.is_null() {
        let guid = unsafe { *guid_ptr };
        let g_str = format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            guid.data1,
            guid.data2,
            guid.data3,
            guid.data4[0],
            guid.data4[1],
            guid.data4[2],
            guid.data4[3],
            guid.data4[4],
            guid.data4[5],
            guid.data4[6],
            guid.data4[7]
        );
        power_plan_guid = Some(g_str);

        let mut size: u32 = 0;
        let _ = unsafe { PowerReadFriendlyName(None, Some(guid_ptr), None, None, None, &mut size) };
        if (2..=4096).contains(&size) {
            let mut buf = vec![0u8; size as usize];
            let read_err = unsafe {
                PowerReadFriendlyName(
                    None,
                    Some(guid_ptr),
                    None,
                    None,
                    Some(buf.as_mut_ptr()),
                    &mut size,
                )
            };
            if read_err.is_ok() {
                let name = crate::model::utf16_le_bytes_to_string(&buf[..size as usize]);
                if !name.is_empty() {
                    power_plan_name = name;
                }
            }
        }
        unsafe {
            let _ = LocalFree(Some(HLOCAL(guid_ptr as _)));
        }
    }

    let is_power_saver = is_power_saver_scheme(power_plan_guid.as_deref(), &power_plan_name);

    PowerInfo {
        on_ac_power,
        battery_percent,
        power_plan_name,
        power_plan_guid,
        is_power_saver,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_power_saver_schemes() {
        assert!(is_power_saver_scheme(
            Some("a1841308-3541-4fab-bc81-f71556f20b4a"),
            "Power saver"
        ));
        assert!(is_power_saver_scheme(None, "节能模式"));
        assert!(!is_power_saver_scheme(
            Some("381b4222-f694-41f0-9685-ff5bb260df2e"),
            "平衡"
        ));
    }
}
