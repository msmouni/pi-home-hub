//! State of the Raspberry Pi itself

use crate::{
    config::SystemConfig,
    hub::Hub,
    protocol::{now_ms, SystemInfo, Wifi},
};
use nix::ifaddrs::getifaddrs;
use std::{fs, sync::Arc, time::Duration};
use tokio::{
    process::Command,
    time::{interval, timeout, MissedTickBehavior},
};

const IW_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn run(config: SystemConfig, hub: Arc<Hub>) {
    let mut tick = interval(Duration::from_secs(config.period_s));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut previous_cpu = None;

    loop {
        tick.tick().await;

        let cpu = parse_cpu_times(&read("/proc/stat"));
        let load = match (previous_cpu, cpu) {
            (Some(before), Some(now)) => cpu_load(before, now),
            _ => None,
        };
        previous_cpu = cpu;

        let (ram_total_mb, ram_used_percent) = match parse_ram(&read("/proc/meminfo")) {
            Some((total, available)) => {
                let used = 100.0 * (1.0 - available as f64 / total as f64);
                (Some(total / 1024), Some(used))
            }
            None => (None, None),
        };

        hub.update_system(SystemInfo {
            ts: now_ms(),
            ip: ip_address(),
            wifi: wifi(&config.wifi_interface).await,
            cpu_temp: parse_temperature(&read("/sys/class/thermal/thermal_zone0/temp")),
            cpu_load: load,
            ram_total_mb,
            ram_used_percent,
            uptime_s: parse_uptime(&read("/proc/uptime")),
        });
    }
}

/// Content of a file, empty if it can't be read: nothing will be found in it.
fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// From m°C to °C
fn parse_temperature(text: &str) -> Option<f64> {
    let temp: f64 = text.trim().parse().ok()?;
    Some(temp / 1000.0)
}

/// Seconds, without the decimals
fn parse_uptime(text: &str) -> Option<u64> {
    let (seconds, _) = text.split_once('.')?;
    seconds.parse().ok()
}

/// (idle, total) times of all the CPUs, since the startup
fn parse_cpu_times(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().next()?.strip_prefix("cpu ")?;

    let mut times: Vec<u64> = Vec::new();
    // Only 8, as guest times are already included in user times
    for value in line.split_whitespace().take(8) {
        times.push(value.parse().ok()?);
    }

    let idle = times.get(3)?;
    let iowait = times.get(4)?;
    Some((idle + iowait, times.iter().sum()))
}

fn cpu_load(before: (u64, u64), now: (u64, u64)) -> Option<f64> {
    let idle = now.0.saturating_sub(before.0) as f64;
    let total = now.1.saturating_sub(before.1) as f64;
    if total == 0.0 {
        return None;
    }

    Some((100.0 * (1.0 - idle / total)).clamp(0.0, 100.0))
}

/// (total, available) in kB
fn parse_ram(meminfo: &str) -> Option<(u64, u64)> {
    let total = parse_ram_value(meminfo, "MemTotal:")?;
    let available = parse_ram_value(meminfo, "MemAvailable:")?;
    if total == 0 {
        return None;
    }

    Some((total, available))
}

fn parse_ram_value(meminfo: &str, name: &str) -> Option<u64> {
    for line in meminfo.lines() {
        if let Some(value) = line.strip_prefix(name) {
            return value.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

/// Address of the interface used to reach the network, or else of any interface.
fn ip_address() -> Option<String> {
    let default_interface = parse_default_route(&read("/proc/net/route"));
    let mut other = None;

    for interface in getifaddrs().ok()? {
        // Interfaces also have addresses of other types, such as IPv6
        let Some(address) = interface.address else {
            continue;
        };
        let Some(ipv4) = address.as_sockaddr_in() else {
            continue;
        };
        if ipv4.ip().is_loopback() {
            continue;
        }

        let ip = ipv4.ip().to_string();
        if Some(interface.interface_name) == default_interface {
            return Some(ip);
        }
        if other.is_none() {
            other = Some(ip);
        }
    }

    other
}

fn parse_default_route(routes: &str) -> Option<String> {
    for line in routes.lines().skip(1) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.len() > 1 && columns[1] == "00000000" {
            return Some(columns[0].to_string());
        }
    }
    None
}

async fn wifi(interface: &str) -> Wifi {
    let state = read(&format!("/sys/class/net/{interface}/operstate"));
    if state.trim() != "up" {
        return Wifi::default();
    }

    let output = Command::new("iw")
        .args(["dev", interface, "link"])
        .kill_on_drop(true)
        .output();
    let ssid = match timeout(IW_TIMEOUT, output).await {
        Ok(Ok(output)) => parse_ssid(&String::from_utf8_lossy(&output.stdout)),
        _ => None,
    };

    Wifi {
        connected: true,
        ssid,
    }
}

fn parse_ssid(link: &str) -> Option<String> {
    for line in link.lines() {
        if let Some(ssid) = line.trim_start().strip_prefix("SSID: ") {
            return Some(ssid.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_cpu_load() {
        let before = parse_cpu_times("cpu  100 0 100 700 100 0 0 0 50 0\ncpu0 1").unwrap();
        assert_eq!(before, (800, 1000));

        assert_eq!(cpu_load(before, (875, 1100)), Some(25.0));
        assert_eq!(cpu_load(before, before), None);
    }

    #[test]
    fn parses_system_files() {
        assert_eq!(parse_temperature("52100\n"), Some(52.1));
        assert_eq!(parse_uptime("4233.51 16000.12\n"), Some(4233));
        // Files that can't be read
        assert_eq!(parse_temperature(""), None);
        assert_eq!(parse_uptime(""), None);
        assert_eq!(parse_cpu_times(""), None);
        assert_eq!(parse_ram(""), None);

        let meminfo = "MemTotal:  4000 kB\nMemFree: 10 kB\nMemAvailable:  1000 kB\n";
        assert_eq!(parse_ram(meminfo), Some((4000, 1000)));

        let routes = "Iface\tDestination\tGateway\neth0\t0032A8C0\t0\nwlan0\t00000000\t0101A8C0\n";
        assert_eq!(parse_default_route(routes), Some("wlan0".into()));

        let link = "Connected to 00:11 (on wlan0)\n\tSSID: My \"Box\"\n\tfreq: 2412\n";
        assert_eq!(parse_ssid(link), Some("My \"Box\"".into()));
        assert_eq!(parse_ssid("Not connected."), None);
    }
}
