// Windows backend of the IP Changer: PowerShell to read, netsh to change.
//
// Changing the IP needs administrator rights. So that Windows asks only once, `setup` puts a copy
// of this program in Program Files and registers a scheduled task that runs it as SYSTEM. The task
// can do one thing: apply an IPv4 plan that `run_helper` has checked. The window itself always
// runs without administrator rights.

use super::{valid_mask, Adapter, IpConfig, Plan};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SETUP_ARG: &str = "--setup-ip-helper";
const APPLY_ARG: &str = "--apply-ip";
/// One task per Windows user; the user's SID follows. The helper is not replaced when the program
/// updates itself, so raise the number (which asks for permission again) if `Request` changes.
const TASK: &str = "ANYSUPPLY Tool IP Helper v1 ";
const HELPER_DIR: &str = "ANYSUPPLY Tool";
const HELPER_EXE: &str = "anysupply-ip-helper-v1.exe";
const RESULT_FILE: &str = "ip-helper-result.json";
const CANCELLED: &str = "administrator permission was cancelled";

/// Full path of a Windows program. The helper runs as SYSTEM and must not search the PATH.
fn system32(program: &str) -> PathBuf {
    extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buf = [0u16; 260];
    // SAFETY: the buffer is valid for the length that is passed.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let dir = if n == 0 || n > buf.len() { r"C:\Windows\System32".into() } else { String::from_utf16_lossy(&buf[..n]) };
    Path::new(&dir).join(program)
}

/// Run a PowerShell script (passed as -EncodedCommand so quoting is never an issue).
fn run_ps(script: &str) -> Result<String, String> {
    let full = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8\n{script}");
    let bytes: Vec<u8> = full.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let encoded = STANDARD.encode(bytes);
    let out = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"))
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
    let out = Command::new(system32("netsh.exe"))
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

fn is_admin() -> bool {
    Command::new(system32("net.exe"))
        .arg("session")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Text as a PowerShell literal.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn exe_path() -> Result<String, String> {
    std::env::current_exe().map(|p| p.display().to_string()).map_err(|e| e.to_string())
}

/// Start of a script: `$sid`, `$helper` and `$task` (null when it is not set up for this user).
fn find_task() -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$helper = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) '{HELPER_DIR}\{HELPER_EXE}'
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$task = $null
if (Test-Path -LiteralPath $helper) {{ try {{ $task = $service.GetFolder('\').GetTask('{TASK}' + $sid) }} catch {{ }} }}
"#
    )
}

/// The one-time permission has not been given yet.
pub fn needs_setup() -> bool {
    !is_admin() && run_ps(&format!("{}[bool]$task", find_task())).is_ok_and(|s| s == "False")
}

/// Asks for administrator permission and installs the helper.
pub fn setup() -> Result<(), String> {
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$info = New-Object Diagnostics.ProcessStartInfo
$info.FileName = {}
$info.Arguments = '{SETUP_ARG} ' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$info.Verb = 'runas'
$info.UseShellExecute = $true
try {{ $p = [Diagnostics.Process]::Start($info) }}
catch {{ if ($_.Exception.InnerException.NativeErrorCode -eq 1223) {{ 'cancelled'; exit 0 }}; throw }}
$p.WaitForExit()
$p.ExitCode"#,
        ps_quote(&exe_path()?)
    );
    match run_ps(&script)?.as_str() {
        "0" => Ok(()),
        "cancelled" => Err(CANCELLED.into()),
        code => Err(format!("Cannot set up administrator permission (code {code})")),
    }
}

fn valid_sid(s: &str) -> bool {
    s.starts_with("S-1-") && s.len() < 190 && s[4..].chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// Runs with administrator rights. Only `sid` (and administrators) may start the task, and only
/// administrators can change the helper in Program Files.
fn install_helper(sid: &str) -> Result<(), String> {
    if !valid_sid(sid) {
        return Err("bad user".into());
    }
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) '{HELPER_DIR}'
$null = New-Item -ItemType Directory -Force -Path $dir
$helper = Join-Path $dir '{HELPER_EXE}'
Copy-Item -LiteralPath {} -Destination $helper -Force
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$d = $service.NewTask(0)
$d.RegistrationInfo.Description = 'Lets ANYSUPPLY Tool change IPv4 settings without asking for administrator permission each time.'
$d.Settings.DisallowStartIfOnBatteries = $false
$d.Settings.StopIfGoingOnBatteries = $false
$d.Settings.ExecutionTimeLimit = 'PT1M'
$d.Settings.MultipleInstances = 1
$a = $d.Actions.Create(0)
$a.Path = '"' + $helper + '"'
$a.Arguments = '{APPLY_ARG} $(Arg0)'
$d.Principal.UserId = 'SYSTEM'
$d.Principal.LogonType = 5
$d.Principal.RunLevel = 1
$null = $service.GetFolder('\').RegisterTaskDefinition('{TASK}{sid}', $d, 6, 'SYSTEM', $null, 5, 'D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;{sid})')"#,
        ps_quote(&exe_path()?)
    );
    run_ps(&script).map(|_| ())
}

/// What the window sends to the helper.
#[derive(Serialize, Deserialize)]
struct Request {
    id: String,
    name: String,
    ip: Option<(Ipv4Addr, Ipv4Addr, Option<Ipv4Addr>)>,
    dns: Option<Vec<Ipv4Addr>>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    id: String,
    error: Option<String>,
}

/// The name is put between quotes on the netsh command line, so it must not be able to end them.
fn valid_name(n: &str) -> bool {
    !n.trim().is_empty() && n.chars().count() <= 256 && !n.ends_with('\\') && !n.chars().any(|c| c == '"' || c.is_control())
}

fn parse_request(arg: &str) -> Result<Request, String> {
    let bytes = STANDARD.decode(arg).map_err(|e| e.to_string())?;
    let r: Request = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if !valid_name(&r.name) {
        return Err("The network adapter's name cannot be used".into());
    }
    if r.ip.is_some_and(|(_, mask, _)| !valid_mask(mask)) {
        return Err("bad subnet mask".into());
    }
    Ok(r)
}

/// Handles the helper's command lines. `None`: this is a normal start of the program.
pub fn run_helper(args: &[String]) -> Option<i32> {
    let result = match args {
        [cmd, sid] if cmd == SETUP_ARG => install_helper(sid),
        [cmd, request] if cmd == APPLY_ARG => parse_request(request).and_then(|r| {
            let plan = Plan { ip: r.ip, dns: r.dns, dns_unchanged: false, dns_other: vec![] };
            let reply = Reply { id: r.id, error: run_commands(&r.name, &plan).err() };
            // Next to the helper: users can read this folder but not write to it.
            let file = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(RESULT_FILE);
            std::fs::write(file, serde_json::to_vec(&reply).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
        }),
        [cmd, ..] if cmd == SETUP_ARG || cmd == APPLY_ARG => Err("bad arguments".into()),
        _ => return None,
    };
    Some(if result.is_ok() { 0 } else { 1 })
}

/// Has the helper apply the plan and waits for its answer.
fn apply_with_helper(name: &str, plan: &Plan) -> Result<(), String> {
    let id = format!("{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
    let request = Request { id: id.clone(), name: name.into(), ip: plan.ip, dns: plan.dns.clone() };
    let arg = STANDARD.encode(serde_json::to_vec(&request).map_err(|e| e.to_string())?);
    parse_request(&arg)?;
    let script = format!("{}if ($task) {{ $null = $task.Run('{arg}'); Split-Path $helper }}", find_task());
    let mut dir = run_ps(&script)?;
    if dir.is_empty() {
        setup()?;
        dir = run_ps(&script)?;
    }
    if dir.is_empty() {
        return Err("Cannot set up administrator permission (code 0)".into());
    }
    let file = Path::new(&dir).join(RESULT_FILE);
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        let reply = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Reply>(&b).ok());
        if let Some(r) = reply.filter(|r| r.id == id) {
            return r.error.map_or(Ok(()), Err);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("Windows did not finish changing the settings in time".into())
}

pub fn list_adapters() -> Result<Vec<Adapter>, String> {
    let json = run_ps(
        "Get-NetAdapter | Sort-Object Name | Select-Object \
         @{n='Name';e={$_.Name}}, @{n='Desc';e={$_.InterfaceDescription}}, \
         @{n='Status';e={\"$($_.Status)\"}}, @{n='Index';e={[int]$_.ifIndex}}, @{n='Physical';e={[bool]$_.HardwareInterface}} | ConvertTo-Json -Compress",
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

fn run_commands(name: &str, plan: &Plan) -> Result<(), String> {
    commands(name, plan).iter().try_for_each(|c| netsh(c))
}

pub fn apply_plan(name: &str, plan: &Plan) -> Result<(), String> {
    if is_admin() { run_commands(name, plan) } else { apply_with_helper(name, plan) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(name: &str, mask: &str) -> String {
        STANDARD.encode(format!(r#"{{"id":"1","name":{},"ip":["10.0.0.5","{mask}",null],"dns":["8.8.8.8"]}}"#, serde_json::json!(name)))
    }

    #[test]
    fn helper_accepts_only_safe_requests() {
        let r = parse_request(&encoded("Wi-Fi 2 (บ้าน)", "255.255.255.0")).unwrap();
        let plan = Plan { ip: r.ip, dns: r.dns, dns_unchanged: false, dns_other: vec![] };
        assert_eq!(
            commands(&r.name, &plan),
            [
                "interface ipv4 set address name=\"Wi-Fi 2 (บ้าน)\" source=static address=10.0.0.5 mask=255.255.255.0 gateway=none",
                "interface ipv4 set dnsservers name=\"Wi-Fi 2 (บ้าน)\" source=static address=8.8.8.8 register=primary validate=no",
            ]
        );
        for name in ["", " ", "a\" source=dhcp", "a\\", "a\nb"] {
            assert!(parse_request(&encoded(name, "255.255.255.0")).is_err(), "{name:?}");
        }
        assert!(parse_request(&encoded("Ethernet", "255.0.255.0")).is_err());
        assert!(parse_request("not base64!").is_err());
    }

    #[test]
    fn helper_command_lines() {
        let run = |a: &[&str]| run_helper(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(run(&[]), None);
        assert_eq!(run(&["file.txt"]), None);
        assert_eq!(run(&[APPLY_ARG]), Some(1));
        assert_eq!(run(&[APPLY_ARG, "x"]), Some(1));
        assert_eq!(run(&[APPLY_ARG, "x", "y"]), Some(1));
        assert_eq!(run(&[SETUP_ARG, "S-1-5'; calc"]), Some(1));
        assert!(valid_sid("S-1-5-21-1-2-3-1001"));
    }
}
