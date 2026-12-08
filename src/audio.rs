//! WASAPI 音频端点扫描、蓝牙 HFP 16kHz 降级检测、应用音频通道音量控制与用户态 IPolicyConfig 设备切换。

use std::collections::HashSet;

use crate::model::{
    AppAudioSession, AudioEndpoint, AudioSnapshot, AudioSwitchResult, VolumeSetResult,
};

/// 纯函数：判断音频设备名称是否属于蓝牙 HFP / Hands-Free 低音质通话通道。
pub fn is_hfp_device_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("hands-free")
        || lower.contains("hf audio")
        || lower.contains("ag audio")
        || lower.contains("hfp")
        || name.contains("免提")
}

#[cfg(windows)]
struct ComScope {
    should_uninit: bool,
}

#[cfg(windows)]
impl ComScope {
    fn init() -> Self {
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let should_uninit = hr == S_OK || hr == S_FALSE;
        let _ = hr == RPC_E_CHANGED_MODE;
        Self { should_uninit }
    }
}

#[cfg(windows)]
impl Drop for ComScope {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

#[cfg(windows)]
fn resolve_process_name(pid: u32, sys_map: &sysinfo::System) -> String {
    if pid == 0 {
        return "System Sounds".to_string();
    }
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if let Ok(handle) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        let _ = unsafe { CloseHandle(handle) };
        if ok.is_ok() && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            if let Some(file) = std::path::Path::new(&full)
                .file_name()
                .and_then(|s| s.to_str())
            {
                if !file.is_empty() {
                    return file.to_string();
                }
            }
        }
    }

    if let Some(proc_info) = sys_map.process(sysinfo::Pid::from_u32(pid)) {
        let name = proc_info.name().to_string();
        if !name.is_empty() {
            return name;
        }
    }
    format!("pid-{pid}")
}

#[cfg(windows)]
fn read_session_display_name(
    ctrl2: &windows::Win32::Media::Audio::IAudioSessionControl2,
) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;

    let p = unsafe { ctrl2.GetDisplayName().ok()? };
    if p.is_null() {
        return None;
    }
    let s = unsafe { p.to_string().ok() };
    unsafe { CoTaskMemFree(Some(p.as_ptr() as _)) };
    s
}

#[cfg(windows)]
fn read_device_id(dev: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;

    let pwstr = unsafe { dev.GetId().ok()? };
    if pwstr.is_null() {
        return None;
    }
    let s = unsafe { pwstr.to_string().ok() };
    unsafe { CoTaskMemFree(Some(pwstr.as_ptr() as _)) };
    s
}

#[cfg(windows)]
fn read_device_friendly_name(dev: &windows::Win32::Media::Audio::IMMDevice) -> String {
    use windows::core::GUID;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::STGM_READ;

    // PKEY_Device_FriendlyName: {a45c254e-df1c-4efd-8020-67d146a850e0}, pid 14
    const PKEY_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };

    let Ok(store) = (unsafe { dev.OpenPropertyStore(STGM_READ) }) else {
        return "Audio Device".to_string();
    };
    let Ok(mut pv) = (unsafe { store.GetValue(&PKEY_FRIENDLY_NAME) }) else {
        return "Audio Device".to_string();
    };
    let s = pv.to_string();
    let _ = unsafe { PropVariantClear(&mut pv) };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        "Audio Device".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(windows)]
fn enum_flow_endpoints(
    enumerator: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
    flow: windows::Win32::Media::Audio::EDataFlow,
    flow_label: &str,
) -> (Vec<AudioEndpoint>, Option<String>, bool) {
    use windows::Win32::Media::Audio::{eCommunications, eConsole, DEVICE_STATE_ACTIVE};

    let default_console_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }
        .ok()
        .and_then(|d| read_device_id(&d));
    let default_comms_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eCommunications) }
        .ok()
        .and_then(|d| read_device_id(&d));

    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) })
    else {
        return (Vec::new(), None, false);
    };
    let count = unsafe { collection.GetCount().unwrap_or(0) };

    let mut endpoints = Vec::new();
    let mut default_name = None;
    let mut hfp_active = false;

    for idx in 0..count {
        let Ok(dev) = (unsafe { collection.Item(idx) }) else {
            continue;
        };
        let Some(id) = read_device_id(&dev) else {
            continue;
        };
        let name = read_device_friendly_name(&dev);
        let is_def_console = default_console_id.as_deref() == Some(id.as_str());
        let is_def_comms = default_comms_id.as_deref() == Some(id.as_str());
        let is_hfp = is_hfp_device_name(&name);

        if is_def_console {
            default_name = Some(name.clone());
        }
        if (is_def_console || is_def_comms) && is_hfp {
            hfp_active = true;
        }

        endpoints.push(AudioEndpoint {
            id,
            name,
            flow: flow_label.to_string(),
            is_default_console: is_def_console,
            is_default_comms: is_def_comms,
            is_hfp,
        });
    }

    (endpoints, default_name, hfp_active)
}

#[cfg(windows)]
pub fn inspect_audio(sys_map: &sysinfo::System) -> AudioSnapshot {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eCapture, eMultimedia, eRender, IAudioSessionControl2, IAudioSessionManager2,
        IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let _com = ComScope::init();

    let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return AudioSnapshot::default();
    };

    let (render_devices, default_render_name, render_hfp) =
        enum_flow_endpoints(&enumerator, eRender, "render");
    let (capture_devices, default_capture_name, capture_hfp) =
        enum_flow_endpoints(&enumerator, eCapture, "capture");

    let mut app_sessions = Vec::new();
    let mut seen_pids = HashSet::new();

    if let Ok(def_render) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) } {
        if let Ok(mgr) = unsafe { def_render.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) } {
            if let Ok(session_enum) = unsafe { mgr.GetSessionEnumerator() } {
                let count = unsafe { session_enum.GetCount().unwrap_or(0) };
                for idx in 0..count {
                    let Ok(ctrl) = (unsafe { session_enum.GetSession(idx) }) else {
                        continue;
                    };
                    let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let Ok(vol_iface) = ctrl.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
                    if pid == 0 || !seen_pids.insert(pid) {
                        continue;
                    }

                    let proc_name = resolve_process_name(pid, sys_map);
                    let display_name = read_session_display_name(&ctrl2)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty() && !s.starts_with('@'))
                        .unwrap_or_else(|| proc_name.clone());

                    let vol = unsafe { vol_iface.GetMasterVolume().unwrap_or(1.0) };
                    let muted =
                        unsafe { vol_iface.GetMute().map(|b| b.as_bool()).unwrap_or(false) };

                    app_sessions.push(AppAudioSession {
                        pid,
                        process_name: proc_name,
                        display_name,
                        volume_percent: (vol.clamp(0.0, 1.0) * 100.0).round() as u8,
                        muted,
                    });
                }
            }
        }
    }

    app_sessions.sort_by(|a, b| {
        a.process_name
            .to_ascii_lowercase()
            .cmp(&b.process_name.to_ascii_lowercase())
    });

    AudioSnapshot {
        render_devices,
        capture_devices,
        default_render_name,
        default_capture_name,
        hfp_audio_active: render_hfp || capture_hfp,
        app_sessions,
    }
}

#[cfg(not(windows))]
pub fn inspect_audio(_sys_map: &sysinfo::System) -> AudioSnapshot {
    AudioSnapshot::default()
}

#[cfg(windows)]
pub fn set_app_volume(
    process_query: &str,
    volume: Option<u8>,
    mute: Option<bool>,
    sys_map: &sysinfo::System,
) -> Result<VolumeSetResult, String> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    if volume.is_none() && mute.is_none() {
        return Err("请至少提供 volume（0-100）或 mute（true/false）之一".to_string());
    }

    let query = process_query.trim();
    if query.is_empty() {
        return Err("process 参数不能为空".to_string());
    }
    let query_lower = query.to_ascii_lowercase();
    let query_pid = query.parse::<u32>().ok();

    let _com = ComScope::init();
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("初始化 WASAPI 设备枚举器失败：{e}"))?;

    let def_render = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
        .map_err(|e| format!("未找到可用的默认播放设备：{e}"))?;

    let mgr = unsafe { def_render.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }
        .map_err(|e| format!("无法激活音频通道管理器：{e}"))?;

    let session_enum =
        unsafe { mgr.GetSessionEnumerator() }.map_err(|e| format!("枚举应用音频通道失败：{e}"))?;

    let count = unsafe { session_enum.GetCount().unwrap_or(0) };
    let mut matched_names = Vec::new();

    for idx in 0..count {
        let Ok(ctrl) = (unsafe { session_enum.GetSession(idx) }) else {
            continue;
        };
        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
            continue;
        };
        let Ok(vol_iface) = ctrl.cast::<ISimpleAudioVolume>() else {
            continue;
        };
        let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
        if pid == 0 {
            continue;
        }
        let proc_name = resolve_process_name(pid, sys_map);
        let disp_name = read_session_display_name(&ctrl2).unwrap_or_default();

        let is_match = query_pid.is_some_and(|p| p == pid)
            || proc_name.to_ascii_lowercase().contains(&query_lower)
            || disp_name.to_ascii_lowercase().contains(&query_lower);

        if !is_match {
            continue;
        }

        if let Some(v) = volume {
            let level = (v.min(100) as f32) / 100.0;
            unsafe {
                vol_iface
                    .SetMasterVolume(level, std::ptr::null())
                    .map_err(|e| format!("设置 {proc_name} 音量失败：{e}"))?;
            }
        }
        if let Some(m) = mute {
            unsafe {
                vol_iface
                    .SetMute(m, std::ptr::null())
                    .map_err(|e| format!("设置 {proc_name} 静音失败：{e}"))?;
            }
        }
        if !matched_names.contains(&proc_name) {
            matched_names.push(proc_name);
        }
    }

    if matched_names.is_empty() {
        return Err(format!(
            "当前默认播放设备上没有匹配「{query}」的活跃应用音频通道"
        ));
    }

    Ok(VolumeSetResult {
        matched_count: matched_names.len(),
        process_names: matched_names,
        volume_percent: volume.map(|v| v.min(100)),
        muted: mute,
    })
}

#[cfg(not(windows))]
pub fn set_app_volume(
    _process_query: &str,
    _volume: Option<u8>,
    _mute: Option<bool>,
    _sys_map: &sysinfo::System,
) -> Result<VolumeSetResult, String> {
    Err("非 Windows 环境不支持 WASAPI 音量调节".to_string())
}

#[cfg(windows)]
pub fn switch_audio_device(
    device_id: Option<&str>,
    name: Option<&str>,
    flow: &str,
    role: &str,
) -> Result<AudioSwitchResult, String> {
    use std::ffi::c_void;
    use windows::core::{GUID, HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::{
        eCapture, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let flow_norm = match flow.trim().to_ascii_lowercase().as_str() {
        "" | "render" => "render",
        "capture" => "capture",
        other => {
            return Err(format!(
                "不支持的音频方向 flow：{other}（请用 render 或 capture）"
            ))
        }
    };
    let role_norm = match role.trim().to_ascii_lowercase().as_str() {
        "" | "all" => "all",
        "console" => "console",
        "communications" => "communications",
        other => {
            return Err(format!(
                "不支持的角色 role：{other}（请用 all / console / communications）"
            ))
        }
    };

    let id_q = device_id.map(str::trim).filter(|s| !s.is_empty());
    let name_q = name.map(str::trim).filter(|s| !s.is_empty());
    if id_q.is_none() && name_q.is_none() {
        return Err("请至少提供 deviceId 或 name 其中之一".to_string());
    }

    let _com = ComScope::init();
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("初始化 WASAPI 设备枚举器失败：{e}"))?;

    let eflow = if flow_norm == "capture" {
        eCapture
    } else {
        eRender
    };
    let (endpoints, _, _) = enum_flow_endpoints(&enumerator, eflow, flow_norm);

    let target = endpoints
        .into_iter()
        .find(|ep| {
            if let Some(id) = id_q {
                if ep.id == id {
                    return true;
                }
            }
            if let Some(nq) = name_q {
                if ep
                    .name
                    .to_ascii_lowercase()
                    .contains(&nq.to_ascii_lowercase())
                {
                    return true;
                }
            }
            false
        })
        .ok_or_else(|| "未找到匹配的活跃音频设备".to_string())?;

    // Windows 10/11 标准用户态未公开但通行的 PolicyConfigClient COM 接口
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

    #[repr(C)]
    struct PolicyConfigVtbl {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        _get_mix_format: *const c_void,
        _get_device_format: *const c_void,
        _reset_device_format: *const c_void,
        _set_device_format: *const c_void,
        _get_processing_period: *const c_void,
        _set_processing_period: *const c_void,
        _get_share_mode: *const c_void,
        _set_share_mode: *const c_void,
        _get_property_value: *const c_void,
        _set_property_value: *const c_void,
        set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
        _set_endpoint_visibility: *const c_void,
    }

    struct PolicyGuard(*mut c_void);
    impl Drop for PolicyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = *(self.0 as *const *const PolicyConfigVtbl);
                    ((*vtbl).release)(self.0);
                }
            }
        }
    }

    let unk: windows::core::IUnknown =
        unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) }
            .map_err(|e| format!("无法创建 PolicyConfigClient：{e}"))?;

    let mut raw_policy: *mut c_void = std::ptr::null_mut();
    let qi_hr = unsafe {
        (windows::core::Interface::vtable(&unk).QueryInterface)(
            windows::core::Interface::as_raw(&unk),
            &IID_IPOLICY_CONFIG,
            &mut raw_policy,
        )
    };
    if qi_hr.is_err() || raw_policy.is_null() {
        return Err(format!("查询 IPolicyConfig 接口失败：{qi_hr:?}"));
    }
    let guard = PolicyGuard(raw_policy);

    let wide_id: Vec<u16> = target.id.encode_utf16().chain(std::iter::once(0)).collect();
    let roles: &[u32] = match role_norm {
        "console" => &[0, 1],     // eConsole + eMultimedia
        "communications" => &[2], // eCommunications
        _ => &[0, 1, 2],          // all roles
    };

    for &r in roles {
        let hr = unsafe {
            let vtbl = *(guard.0 as *const *const PolicyConfigVtbl);
            ((*vtbl).set_default_endpoint)(guard.0, PCWSTR(wide_id.as_ptr()), r)
        };
        if hr.is_err() {
            return Err(format!("切换默认音频设备失败（role={r}）：{hr:?}"));
        }
    }

    Ok(AudioSwitchResult {
        device_id: target.id,
        device_name: target.name,
        flow: flow_norm.to_string(),
        role: role_norm.to_string(),
        is_hfp: target.is_hfp,
    })
}

#[cfg(not(windows))]
pub fn switch_audio_device(
    _device_id: Option<&str>,
    _name: Option<&str>,
    _flow: &str,
    _role: &str,
) -> Result<AudioSwitchResult, String> {
    Err("非 Windows 环境不支持音频设备切换".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bluetooth_hfp_profiles() {
        assert!(is_hfp_device_name(
            "Headset (WH-1000XM5 Hands-Free AG Audio)"
        ));
        assert!(is_hfp_device_name("AirPods Pro Hands-Free"));
        assert!(is_hfp_device_name("蓝牙耳机 (免提音频)"));
        assert!(!is_hfp_device_name("Headphones (WH-1000XM5 Stereo)"));
        assert!(!is_hfp_device_name("扬声器 (Realtek(R) Audio)"));
    }
}
