// macOS backend of the IP Changer: networksetup / ifconfig / ipconfig.

use super::{Adapter, IpConfig, Plan};
use std::net::{IpAddr, Ipv4Addr};
use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd).args(args).output().map_err(|e| format!("Cannot start {cmd}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(match (stderr.is_empty(), stdout.is_empty()) {
        (false, _) => stderr,
        (true, false) => stdout,
        _ => format!("{cmd} failed ({})", out.status),
    })
}

const NETWORKSETUP: &str = "/usr/sbin/networksetup";

/// macOS asks for the administrator password on every Apply, so the app never needs a restart.
/// macOS asks for the password itself when the settings are applied.
pub fn needs_setup() -> bool {
    false
}

pub fn setup() -> Result<(), String> {
    Ok(())
}

/// Parses `networksetup -listnetworkserviceorder` into (service, device, enabled).
/// Services without a device (VPN) are skipped.
fn parse_services(text: &str) -> Vec<(String, String, bool)> {
    let mut list = Vec::new();
    let mut current: Option<(String, bool)> = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with("(Hardware Port:") {
            let device = line.rsplit_once("Device:").map(|x| x.1.trim_end_matches(')').trim()).unwrap_or("");
            if let Some((name, enabled)) = current.take().filter(|_| !device.is_empty()) {
                list.push((name, device.to_string(), enabled));
            }
        } else if let Some((n, name)) = line.strip_prefix('(').and_then(|l| l.split_once(") ")) {
            current = Some((name.to_string(), n != "*"));
        }
    }
    list
}

pub fn list_adapters() -> Result<Vec<Adapter>, String> {
    let text = run(NETWORKSETUP, &["-listnetworkserviceorder"])?;
    let list = parse_services(&text).into_iter().enumerate().map(|(i, (name, device, enabled))| {
        let up = run("/sbin/ifconfig", &[&device]).is_ok_and(|t| t.contains("status: active"));
        let status = match (enabled, up) {
            (false, _) => "Disabled",
            (true, true) => "Up",
            (true, false) => "Disconnected",
        };
        Adapter { name, desc: device, status: status.into(), index: i as u32, physical: true }
    });
    Ok(list.collect())
}

/// Parses `networksetup -getinfo <service>` (DNS is filled in separately).
fn parse_info(text: &str) -> IpConfig {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().parse::<Ipv4Addr>().ok())
    };
    let show = |ip: Option<Ipv4Addr>| ip.map(|i| i.to_string()).unwrap_or_default();
    IpConfig {
        dhcp: if text.starts_with("DHCP Configuration") { "Enabled" } else { "Disabled" }.into(),
        ip: show(field("IP address:")),
        prefix: field("Subnet mask:").map_or(0, |m| u32::from(m).count_ones() as u8),
        gateway: show(field("Router:")),
        ..Default::default()
    }
}

/// DNS servers of a DHCP lease, from `ipconfig getpacket <device>`.
fn parse_lease_dns(text: &str) -> Vec<String> {
    text.lines()
        .find(|l| l.starts_with("domain_name_server "))
        .and_then(|l| l.split_once('{'))
        .map(|(_, v)| v.trim_end_matches('}').split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

pub fn read_config(a: &Adapter) -> Result<IpConfig, String> {
    let mut cfg = parse_info(&run(NETWORKSETUP, &["-getinfo", &a.name])?);
    // Prints one address per line, or a sentence when no server is set.
    let dns = run(NETWORKSETUP, &["-getdnsservers", &a.name])?;
    let servers: Vec<IpAddr> = dns.lines().filter_map(|l| l.trim().parse().ok()).collect();
    cfg.dns_static = !servers.is_empty();
    cfg.dns = if cfg.dns_static {
        servers.iter().filter(|s| s.is_ipv4()).map(|s| s.to_string()).collect()
    } else {
        // Servers of the DHCP lease; they are not part of the settings.
        run("/usr/sbin/ipconfig", &["getpacket", &a.desc]).map(|t| parse_lease_dns(&t)).unwrap_or_default()
    };
    cfg.dns_other = other_dns(&servers);
    Ok(cfg)
}

/// Static servers that the form cannot show: IPv6 and everything after the second IPv4 one.
fn other_dns(servers: &[IpAddr]) -> Vec<IpAddr> {
    let mut shown = 0;
    servers.iter().copied().filter(|s| {
        shown += s.is_ipv4() as u32;
        s.is_ipv6() || shown > 2
    }).collect()
}

/// Parses `ifconfig` into (address, prefix length, interface name), without loopback.
/// Interfaces that cannot broadcast (VPN, point-to-point) get prefix 32: they have no subnet.
fn parse_ifconfig(text: &str) -> Vec<(String, String, String)> {
    let mut list = Vec::new();
    let mut name = "";
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            name = line.split(':').next().unwrap_or("");
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        if w.first() != Some(&"inet") || name.starts_with("lo") {
            continue;
        }
        let mask = w.iter().position(|x| *x == "netmask").and_then(|i| w.get(i + 1));
        let mask = mask.and_then(|m| u32::from_str_radix(m.trim_start_matches("0x"), 16).ok());
        let mask = if w.contains(&"broadcast") { mask } else { mask.map(|_| u32::MAX) };
        if let (Some(ip), Some(mask)) = (w.get(1), mask) {
            list.push((ip.to_string(), mask.count_ones().to_string(), name.to_string()));
        }
    }
    list
}

/// Local IPv4 addresses as (address, prefix length, interface name).
pub fn local_ipv4() -> Vec<(String, String, String)> {
    run("/sbin/ifconfig", &[]).map(|t| parse_ifconfig(&t)).unwrap_or_default()
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Shell command line that applies `plan`; stops at the first failure.
fn command_line(name: &str, plan: &Plan) -> String {
    let n = quote(name);
    let ip = match plan.ip {
        None => format!("-setdhcp {n}"),
        Some((ip, mask, gw)) => {
            match gw {
                Some(gw) => format!("-setmanual {n} {ip} {mask} {gw}"),
                // With an empty router -setmanual keeps the old one; -setmanualwithdhcprouter removes it.
                None => format!("-setmanualwithdhcprouter {n} {ip} && {NETWORKSETUP} -setmanual {n} {ip} {mask} ''"),
            }
        }
    };
    if plan.dns_unchanged {
        return format!("{NETWORKSETUP} {ip}");
    }
    // "Empty" removes the static servers, so the ones from DHCP (if any) are used.
    let dns = match plan.dns.as_deref() {
        None | Some([]) => "Empty".to_string(),
        Some(list) => {
            let form = list.iter().map(|d| d.to_string());
            form.chain(plan.dns_other.iter().map(|d| d.to_string())).collect::<Vec<_>>().join(" ")
        }
    };
    format!("{NETWORKSETUP} {ip} && {NETWORKSETUP} -setdnsservers {n} {dns}")
}

pub fn apply_plan(name: &str, plan: &Plan) -> Result<(), String> {
    // One system password dialog for both commands. The command is passed as an argument,
    // so nothing has to be escaped for AppleScript.
    let out = run(
        "/usr/bin/osascript",
        &[
            "-e", "on run argv",
            "-e", "do shell script (item 1 of argv) with administrator privileges",
            "-e", "end run",
            &command_line(name, plan),
        ],
    )
    .map_err(|e| if e.contains("(-128)") { "administrator permission was cancelled".to_string() } else { e })?;
    // networksetup can report an error and still exit with 0.
    if out.contains("Error") {
        return Err(out);
    }
    // Give DHCP a moment to hand out an address before the settings are read back.
    std::thread::sleep(std::time::Duration::from_secs(2));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services() {
        let t = "An asterisk (*) denotes that a network service is disabled.\n(1) Ethernet\n(Hardware Port: Ethernet, Device: en0)\n\n(*) USB (2) LAN\n(Hardware Port: USB (2) LAN, Device: en9)\n\n(3) VPN\n(Hardware Port: L2TP, Device: )\n";
        assert_eq!(
            parse_services(t),
            vec![("Ethernet".into(), "en0".into(), true), ("USB (2) LAN".into(), "en9".into(), false)]
        );
    }

    #[test]
    fn info() {
        let c = parse_info("DHCP Configuration\nIP address: 192.168.0.50\nSubnet mask: 255.255.255.0\nRouter: 192.168.0.1\nIPv6 IP address: none");
        assert_eq!((c.dhcp.as_str(), c.ip.as_str(), c.prefix, c.gateway.as_str()), ("Enabled", "192.168.0.50", 24, "192.168.0.1"));
        let c = parse_info("Manual Configuration\nIP address: 10.0.0.5\nSubnet mask: 255.0.0.0\nRouter: (null)");
        assert_eq!((c.dhcp.as_str(), c.prefix, c.gateway.as_str()), ("Disabled", 8, ""));
    }

    #[test]
    fn lease_and_ifconfig() {
        assert_eq!(parse_lease_dns("router (ip_mult): {10.0.0.1}\ndomain_name_server (ip_mult): {1.1.1.1, 8.8.8.8}"), ["1.1.1.1", "8.8.8.8"]);
        let t = "lo0: flags=1\n\tinet 127.0.0.1 netmask 0xff000000\nen1: flags=2\n\tinet6 fe80::1%en1 prefixlen 64\n\tinet 192.168.0.50 netmask 0xffffff00 broadcast 192.168.0.255\nutun4: flags=3\n\tinet 10.8.0.2 --> 10.8.0.1 netmask 0xffffff00\n";
        assert_eq!(
            parse_ifconfig(t),
            vec![("192.168.0.50".into(), "24".into(), "en1".into()), ("10.8.0.2".into(), "32".into(), "utun4".into())]
        );
    }

    #[test]
    fn commands() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let auto = Plan { ip: None, dns: None, dns_unchanged: false, dns_other: vec![] };
        assert_eq!(
            command_line("Bob's LAN", &auto),
            r"/usr/sbin/networksetup -setdhcp 'Bob'\''s LAN' && /usr/sbin/networksetup -setdnsservers 'Bob'\''s LAN' Empty"
        );
        let mut fixed = Plan {
            ip: Some((ip("10.0.0.5"), ip("255.255.255.0"), Some(ip("10.0.0.1")))),
            dns: Some(vec![ip("1.1.1.1"), ip("8.8.8.8")]),
            dns_unchanged: false,
            dns_other: vec![],
        };
        assert_eq!(
            command_line("Wi-Fi", &fixed),
            "/usr/sbin/networksetup -setmanual 'Wi-Fi' 10.0.0.5 255.255.255.0 10.0.0.1 && /usr/sbin/networksetup -setdnsservers 'Wi-Fi' 1.1.1.1 8.8.8.8"
        );
        fixed.dns_other = other_dns(&["1.1.1.1", "2001:db8::1", "8.8.8.8", "9.9.9.9"].map(|s| s.parse().unwrap()));
        assert!(command_line("Wi-Fi", &fixed).ends_with("-setdnsservers 'Wi-Fi' 1.1.1.1 8.8.8.8 2001:db8::1 9.9.9.9"));
        // Both fields cleared: remove all servers.
        fixed.dns = Some(vec![]);
        assert!(command_line("Wi-Fi", &fixed).ends_with("-setdnsservers 'Wi-Fi' Empty"));
        // DNS not edited, no gateway.
        fixed.dns_unchanged = true;
        fixed.ip = Some((ip("10.0.0.5"), ip("255.255.255.0"), None));
        assert_eq!(
            command_line("Wi-Fi", &fixed),
            "/usr/sbin/networksetup -setmanualwithdhcprouter 'Wi-Fi' 10.0.0.5 && /usr/sbin/networksetup -setmanual 'Wi-Fi' 10.0.0.5 255.255.255.0 ''"
        );
    }
}
