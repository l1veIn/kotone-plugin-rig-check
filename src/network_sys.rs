//! 网络代理、虚拟/VPN 网卡冲突、网关 ICMP 探测（IcmpSendEcho）、高占用进程与可选 nvidia-smi（3 秒超时）。

use std::time::Duration;

use crate::model::{AdapterInfo, GpuInfo, NetworkInfo, ProcessTopItem};

/// 纯函数：识别常见的虚拟网卡 / VPN / 加速器适配器名称。
pub fn is_virtual_adapter(name: &str, description: &str) -> bool {
    let combined = format!("{name} {description}").to_ascii_lowercase();
    let needles = [
        "wintun",
        "wireguard",
        "tap-windows",
        "tap-win32",
        "clash",
        "mihomo",
        "sing-box",
        "nekoray",
        "v2ray",
        "openvpn",
        "tailscale",
        "zerotier",
        "hamachi",
        "radmin",
        "uu",
        "leigod",
        "netgear vpn",
        "cisco anyconnect",
        "fortinet",
        "tun ",
        " tun",
    ];
    needles.iter().any(|k| combined.contains(k))
}

/// 纯函数：解析 `nvidia-smi --query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total --format=csv,noheader,nounits` 输出。
pub fn parse_nvidia_smi_csv(raw: &str) -> Option<GpuInfo> {
    let line = raw.lines().find(|l| !l.trim().is_empty())?;
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.len() < 5 {
        return None;
    }
    let name = parts[0];
    if name.is_empty() {
        return None;
    }
    Some(GpuInfo {
        name: name.to_string(),
        temp_c: parts[1].parse::<u32>().ok(),
        utilization_percent: parts[2].parse::<u32>().ok(),
        memory_used_mb: parts[3].parse::<u64>().ok(),
        memory_total_mb: parts[4].parse::<u64>().ok(),
    })
}

#[cfg(windows)]
fn read_proxy_settings() -> (bool, Option<String>) {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_SZ, REG_VALUE_TYPE,
    };

    let mut hkey = HKEY::default();
    let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let open_rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) };
    if open_rc.is_err() {
        return (false, None);
    }

    let mut proxy_enabled = false;
    let mut val_type = REG_VALUE_TYPE(0);
    let mut dword_val: u32 = 0;
    let mut dword_size = std::mem::size_of::<u32>() as u32;
    let rc_en = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ProxyEnable"),
            None,
            Some(&mut val_type),
            Some(&mut dword_val as *mut u32 as *mut u8),
            Some(&mut dword_size),
        )
    };
    if rc_en.is_ok() && val_type == REG_DWORD {
        proxy_enabled = dword_val != 0;
    }

    let mut proxy_server = None;
    let mut str_type = REG_VALUE_TYPE(0);
    let mut str_bytes: u32 = 0;
    let rc_sz = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ProxyServer"),
            None,
            Some(&mut str_type),
            None,
            Some(&mut str_bytes),
        )
    };
    if rc_sz.is_ok() && str_type == REG_SZ && (2..=2048).contains(&str_bytes) {
        let mut buf = vec![0u8; str_bytes as usize];
        let rc_read = unsafe {
            RegQueryValueExW(
                hkey,
                w!("ProxyServer"),
                None,
                Some(&mut str_type),
                Some(buf.as_mut_ptr()),
                Some(&mut str_bytes),
            )
        };
        if rc_read.is_ok() {
            let srv = crate::model::utf16_le_bytes_to_string(&buf[..str_bytes as usize]);
            if !srv.is_empty() {
                proxy_server = Some(srv);
            }
        }
    }

    let _ = unsafe { RegCloseKey(hkey) };
    (proxy_enabled, proxy_server)
}

#[cfg(windows)]
fn inspect_adapters_and_gateway() -> (Vec<AdapterInfo>, Option<(String, u32)>) {
    use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
        MIB_IF_TYPE_LOOPBACK,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};

    let flags = GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 16 * 1024;
    let mut buf = vec![0u8; size as usize];

    for _ in 0..3 {
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            )
        };
        if rc == 0 {
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize(size as usize, 0);
            continue;
        }
        return (Vec::new(), None);
    }

    let mut adapters = Vec::new();
    let mut primary_gw: Option<(String, u32)> = None;
    let mut fallback_gw: Option<(String, u32)> = None;

    let mut ptr = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !ptr.is_null() {
        let item = unsafe { &*ptr };
        if item.OperStatus == IfOperStatusUp && item.IfType != MIB_IF_TYPE_LOOPBACK {
            let name = unsafe { item.FriendlyName.to_string().unwrap_or_default() };
            let desc = unsafe { item.Description.to_string().unwrap_or_default() };
            let is_virt = is_virtual_adapter(&name, &desc);

            let mut gw_str: Option<String> = None;
            let mut gw_raw_be: Option<u32> = None;

            let mut gw_ptr = item.FirstGatewayAddress;
            while !gw_ptr.is_null() {
                let gw = unsafe { &*gw_ptr };
                if !gw.Address.lpSockaddr.is_null() {
                    let sa = unsafe { &*(gw.Address.lpSockaddr) };
                    if sa.sa_family == AF_INET {
                        let sin = unsafe { &*(gw.Address.lpSockaddr as *const SOCKADDR_IN) };
                        let raw_u32 = unsafe { sin.sin_addr.S_un.S_addr };
                        let octets = raw_u32.to_ne_bytes();
                        let ip = format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]);
                        gw_str = Some(ip);
                        gw_raw_be = Some(raw_u32);
                        break;
                    }
                }
                gw_ptr = gw.Next;
            }

            if let (Some(ref ip), Some(raw)) = (&gw_str, gw_raw_be) {
                if !is_virt && primary_gw.is_none() {
                    primary_gw = Some((ip.clone(), raw));
                } else if fallback_gw.is_none() {
                    fallback_gw = Some((ip.clone(), raw));
                }
            }

            adapters.push(AdapterInfo {
                name,
                description: desc,
                is_virtual: is_virt,
                gateway_ipv4: gw_str,
            });
        }
        ptr = item.Next;
    }

    (adapters, primary_gw.or(fallback_gw))
}

#[cfg(windows)]
fn icmp_ping_gateway(ipv4_addr_ne: u32) -> (Option<u32>, u8) {
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::NetworkManagement::IpHelper::{
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY,
    };

    let Ok(handle) = (unsafe { IcmpCreateFile() }) else {
        return (None, 0);
    };
    if handle == INVALID_HANDLE_VALUE {
        return (None, 0);
    }

    let payload = b"kotone-rig-check";
    let reply_size = std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 16;
    let mut reply_buf = vec![0u8; reply_size];

    let mut ok_count = 0u32;
    let mut rtt_sum = 0u64;
    let probes = 4u32;

    for _ in 0..probes {
        let count = unsafe {
            IcmpSendEcho(
                handle,
                ipv4_addr_ne,
                payload.as_ptr() as *const _,
                payload.len() as u16,
                None,
                reply_buf.as_mut_ptr() as *mut _,
                reply_buf.len() as u32,
                800,
            )
        };
        if count > 0 {
            let reply = unsafe { &*(reply_buf.as_ptr() as *const ICMP_ECHO_REPLY) };
            if reply.Status == 0 {
                ok_count += 1;
                rtt_sum += reply.RoundTripTime as u64;
            }
        }
    }

    let _ = unsafe { IcmpCloseHandle(handle) };

    let loss = (((probes - ok_count) * 100) / probes) as u8;
    let avg = if ok_count > 0 {
        Some((rtt_sum / ok_count as u64) as u32)
    } else {
        None
    };
    (avg, loss)
}

#[cfg(windows)]
pub fn inspect_network() -> NetworkInfo {
    let (proxy_enabled, proxy_server) = read_proxy_settings();
    let (adapters, gw) = inspect_adapters_and_gateway();

    let virtual_adapters: Vec<String> = adapters
        .iter()
        .filter(|a| a.is_virtual)
        .map(|a| a.name.clone())
        .collect();
    let virtual_adapter_conflict = virtual_adapters.len() >= 2;

    let (gateway_ipv4, gateway_ping_ms, packet_loss_percent) = if let Some((ip, raw)) = gw {
        let (avg, loss) = icmp_ping_gateway(raw);
        (Some(ip), avg, loss)
    } else {
        (None, None, 0)
    };

    NetworkInfo {
        proxy_enabled,
        proxy_server,
        gateway_ipv4,
        gateway_ping_ms,
        packet_loss_percent,
        adapters,
        virtual_adapters,
        virtual_adapter_conflict,
    }
}

#[cfg(not(windows))]
pub fn inspect_network() -> NetworkInfo {
    NetworkInfo::default()
}

pub fn collect_top_processes(sys: &mut sysinfo::System, limit: usize) -> Vec<ProcessTopItem> {
    sys.refresh_processes();
    let mut items: Vec<ProcessTopItem> = sys
        .processes()
        .iter()
        .map(|(pid, p)| ProcessTopItem {
            pid: pid.as_u32(),
            name: p.name().to_string(),
            cpu_percent: (p.cpu_usage() * 10.0).round() / 10.0,
            memory_mb: p.memory() / (1024 * 1024),
        })
        .collect();

    items.sort_by(|a, b| {
        b.cpu_percent
            .partial_cmp(&a.cpu_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.memory_mb.cmp(&a.memory_mb))
    });
    items.truncate(limit);
    items
}

pub async fn query_nvidia_smi() -> Option<GpuInfo> {
    let mut cmd = tokio::process::Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(3), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_nvidia_smi_csv(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_csv_output() {
        let sample = "NVIDIA GeForce RTX 4070 Ti SUPER, 52, 18, 2140, 16376\n";
        let gpu = parse_nvidia_smi_csv(sample).expect("should parse valid nvidia-smi csv");
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 4070 Ti SUPER");
        assert_eq!(gpu.temp_c, Some(52));
        assert_eq!(gpu.utilization_percent, Some(18));
        assert_eq!(gpu.memory_used_mb, Some(2140));
        assert_eq!(gpu.memory_total_mb, Some(16376));
    }

    #[test]
    fn identifies_virtual_and_vpn_adapters() {
        assert!(is_virtual_adapter("Clash", "Clash Tunnel"));
        assert!(is_virtual_adapter("wg0", "WireGuard Tunnel"));
        assert!(!is_virtual_adapter(
            "以太网",
            "Realtek PCIe 2.5GbE Family Controller"
        ));
    }
}
