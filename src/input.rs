//! 输入隐患排查：鼠标加速、粘滞键连按提示、XInput 手柄连接与静置摇杆漂移检测。

use crate::model::{GamepadDrift, InputInfo};

const STICK_DEADZONE_THRESHOLD: f64 = 8000.0;

/// 纯函数：根据 XInput 左右摇杆坐标判定是否超过静置死区阈值。
pub fn classify_xinput_drift(
    slot: u32,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
) -> GamepadDrift {
    let l_mag = ((left_x as f64).powi(2) + (left_y as f64).powi(2)).sqrt();
    let r_mag = ((right_x as f64).powi(2) + (right_y as f64).powi(2)).sqrt();
    let left_pct = ((l_mag / 32768.0) * 100.0).round().clamp(0.0, 100.0) as u8;
    let right_pct = ((r_mag / 32768.0) * 100.0).round().clamp(0.0, 100.0) as u8;
    let drift_detected = l_mag > STICK_DEADZONE_THRESHOLD || r_mag > STICK_DEADZONE_THRESHOLD;

    GamepadDrift {
        slot,
        left_magnitude_pct: left_pct,
        right_magnitude_pct: right_pct,
        left_x,
        left_y,
        right_x,
        right_y,
        drift_detected,
    }
}

#[cfg(windows)]
pub fn inspect_input() -> InputInfo {
    use windows::core::{s, w};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::Accessibility::{SKF_HOTKEYACTIVE, STICKYKEYS, STICKYKEYS_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETMOUSE, SPI_GETSTICKYKEYS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    // 1. 鼠标加速 (mouseParams[2] != 0)
    let mut mouse_params = [0i32; 3];
    let mouse_ok = unsafe {
        SystemParametersInfoW(
            SPI_GETMOUSE,
            0,
            Some(mouse_params.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let mouse_accel_enabled = mouse_ok.is_ok() && mouse_params[2] != 0;

    // 2. 粘滞键连按五次 Shift 触发开关
    let mut sk = STICKYKEYS {
        cbSize: std::mem::size_of::<STICKYKEYS>() as u32,
        dwFlags: STICKYKEYS_FLAGS(0),
    };
    let sk_ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSTICKYKEYS,
            sk.cbSize,
            Some(&mut sk as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let sticky_keys_enabled = sk_ok.is_ok() && sk.dwFlags.contains(SKF_HOTKEYACTIVE);

    // 3. 动态加载 XInput 检查连接的手柄与摇杆漂移
    #[repr(C)]
    #[derive(Default)]
    struct XInputGamepad {
        w_buttons: u16,
        b_left_trigger: u8,
        b_right_trigger: u8,
        s_thumb_lx: i16,
        s_thumb_ly: i16,
        s_thumb_rx: i16,
        s_thumb_ry: i16,
    }
    #[repr(C)]
    #[derive(Default)]
    struct XInputState {
        dw_packet_number: u32,
        gamepad: XInputGamepad,
    }

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

    let mut connected_gamepads = Vec::new();
    let module = unsafe { LoadLibraryW(w!("xinput1_4.dll")) }
        .or_else(|_| unsafe { LoadLibraryW(w!("xinput9_1_0.dll")) });
    if let Ok(hmod) = module {
        if let Some(addr) = unsafe { GetProcAddress(hmod, s!("XInputGetState")) } {
            let func: XInputGetStateFn = unsafe { std::mem::transmute(addr) };
            for slot in 0..4u32 {
                let mut state = XInputState::default();
                let rc = unsafe { func(slot, &mut state) };
                if rc == 0 {
                    connected_gamepads.push(classify_xinput_drift(
                        slot,
                        state.gamepad.s_thumb_lx,
                        state.gamepad.s_thumb_ly,
                        state.gamepad.s_thumb_rx,
                        state.gamepad.s_thumb_ry,
                    ));
                }
            }
        }
        let _ = unsafe { FreeLibrary(hmod) };
    }

    let stick_drift_detected = connected_gamepads.iter().any(|g| g.drift_detected);

    InputInfo {
        mouse_accel_enabled,
        sticky_keys_enabled,
        connected_gamepads,
        stick_drift_detected,
    }
}

#[cfg(not(windows))]
pub fn inspect_input() -> InputInfo {
    InputInfo::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_xinput_deadzone_and_drift() {
        let centered = classify_xinput_drift(0, 120, -240, 0, 50);
        assert!(!centered.drift_detected);
        assert!(centered.left_magnitude_pct <= 2);

        let drifted = classify_xinput_drift(1, 12000, 0, -500, 200);
        assert!(drifted.drift_detected);
        assert!(drifted.left_magnitude_pct >= 35);
    }
}
