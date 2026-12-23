// Windows backend of the IP Changer: PowerShell to read, netsh to change.

use super::{Adapter, IpConfig, Plan};
use base64::Engine;
use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Run a PowerShell script (passed as -EncodedCommand so quoting is never an issue).
fn run_ps(script: &str) -> Result<String, String> {
    let full = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8\n{script}");
    let bytes: Vec<u8> = full.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Cannot start PowerShell: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Run netsh with a raw (already quoted) argument string.
fn netsh(args: &str) -> Result<(), String> {
    let out = Command::new("netsh")
        .raw_arg(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Cannot start netsh: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();
    if out.status.success() {
        Ok(())
    } else {
        Err(if text.is_empty() { format!("netsh {args} failed") } else { text })
    }
}

pub fn is_admin() -> bool {
    Command::new("net")
        .arg("session")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let path = exe.display().to_string().replace('\'', "''");
    run_ps(&format!("Start-Process -FilePath '{path}' -Verb RunAs")).is_ok()
}

pub fn list_adapters() -> Result<Vec<Adapter>, String> {
    let json = run_ps(
        "Get-NetAdapter | Sort-Object Name | Select-Object \
         @{n='Name';e={$_.Name}}, @{n='Desc';e={$_.InterfaceDescription}}, \
         @{n='Status';e={\"$($_.Status)\"}}, @{n='Index';e={[int]$_.ifIndex}} | ConvertTo-Json -Compress",
    )?;
    if json.is_empty() {
        return Ok(vec![]);
    }
    let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let list = match v {
        serde_json::Value::Array(_) => serde_json::from_value(v),
        other => serde_json::from_value(other).map(|a: Adapter| vec![a]),
    };
    list.map_err(|e| e.to_string())
}

pub fn read_config(a: &Adapter) -> Result<IpConfig, String> {
    let index = a.index;
    let script = format!(
        r#"$i = {index}
$ipif = Get-NetIPInterface -InterfaceIndex $i -AddressFamily IPv4 -ErrorAction SilentlyContinue
$ip = Get-NetIPAddress -InterfaceIndex $i -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object {{ $_.PrefixOrigin -ne 'WellKnown' }} | Select-Object -First 1
$gw = Get-NetRoute -InterfaceIndex $i -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Select-Object -First 1
$dns = (Get-DnsClientServerAddress -InterfaceIndex $i -AddressFamily IPv4 -ErrorAction SilentlyContinue).ServerAddresses
$guid = (Get-NetAdapter -InterfaceIndex $i).InterfaceGuid
$ns = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\$guid" -Name NameServer -ErrorAction SilentlyContinue).NameServer
[pscustomobject]@{{
  Dhcp = "$($ipif.Dhcp)"
  IP = "$($ip.IPAddress)"
  Prefix = [int]$ip.PrefixLength
  Gateway = "$($gw.NextHop)"
  Dns = @($dns | Where-Object {{ $_ }})
  DnsStatic = [bool]$ns
}} | ConvertTo-Json -Compress"#
    );
    let json = run_ps(&script)?;
    serde_json::from_str(&json).map_err(|e| format!("{e}: {json}"))
}

/// Local IPv4 addresses as (address, prefix length, interface name).
pub fn local_ipv4() -> Vec<(String, String, String)> {
    // 169.254.x.x (WellKnown) counts only while it is in use; unplugged adapters keep one too.
    let script = "Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.IPAddress -notlike '127.*' -and ($_.PrefixOrigin -ne 'WellKnown' -or $_.AddressState -eq 'Preferred') } | ForEach-Object { \"$($_.IPAddress)|$($_.PrefixLength)|$($_.InterfaceAlias)\" }";
    let Ok(out) = run_ps(script) else { return Vec::new() };
    out.lines()
        .filter_map(|line| {
            let mut parts = line.trim().splitn(3, '|').map(str::to_string);
            Some((parts.next()?, parts.next()?, parts.next()?))
        })
        .collect()
}

fn commands(name: &str, plan: &Plan) -> Vec<String> {
    let n = format!("name=\"{name}\"");
    let mut cmds = Vec::new();
    match plan.ip {
        None => cmds.push(format!("interface ipv4 set address {n} source=dhcp")),
        Some((ip, mask, gw)) => {
            let gw = gw.map(|g| g.to_string()).unwrap_or_else(|| "none".into());
            cmds.push(format!("interface ipv4 set address {n} source=static address={ip} mask={mask} gateway={gw}"));
        }
    }
    match plan.dns.as_deref() {
        None => cmds.push(format!("interface ipv4 set dnsservers {n} source=dhcp")),
        Some([]) => cmds.push(format!("interface ipv4 set dnsservers {n} source=static address=none")),
        Some([first, rest @ ..]) => {
            cmds.push(format!(
                "interface ipv4 set dnsservers {n} source=static address={first} register=primary validate=no"
            ));
            if let Some(second) = rest.first() {
                cmds.push(format!("interface ipv4 add dnsservers {n} address={second} index=2 validate=no"));
            }
        }
    }
    cmds
}

pub fn apply_plan(name: &str, plan: &Plan) -> Result<(), String> {
    commands(name, plan).iter().try_for_each(|c| netsh(c))
}
