use crate::{
    model::{Schedule, ScheduleMode, cmd},
    process,
    state::{Store, hash},
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{env, path::Path, sync::atomic::AtomicBool, time::Duration};

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ScheduleAction {
    Check,
    Update,
    Status,
    Remove,
}

pub fn schedule_payload(
    config: &Path,
    store: &Store,
    schedule: &Schedule,
    group: Option<&str>,
) -> Result<Value> {
    let project = env::current_dir()?;
    let id = hash(project.to_string_lossy().to_lowercase());
    let mut arguments = cmd(&[
        "--no-tui",
        "--notify",
        "--config",
        &config.to_string_lossy(),
        "--data-dir",
        &store.data.to_string_lossy(),
        "--log-dir",
        &store.logs.to_string_lossy(),
    ]);
    match schedule.mode {
        ScheduleMode::Check => arguments.push("--check".into()),
        ScheduleMode::Update => arguments.push("--yes".into()),
    }
    if let Some(group) = group {
        arguments.extend(cmd(&["--group", group]));
    }
    Ok(json!({
        "name": format!("DeguEnv-{}", &id[..12]),
        "project": project,
        "executable": env::current_exe()?,
        "arguments": arguments,
        "enabled": schedule.enabled,
        "time": schedule.time,
        "mode": schedule.mode,
    }))
}

pub fn schedule(action: ScheduleAction, payload: &Value, cancel: &AtomicBool) -> Result<Value> {
    let action = match action {
        ScheduleAction::Check | ScheduleAction::Update => "install",
        ScheduleAction::Status => "status",
        ScheduleAction::Remove => "remove",
    };
    let script = format!("$action = '{action}'\n{SCHEDULER}");
    let output = powershell(payload, &script, cancel)?;
    Ok(serde_json::from_str(
        output.trim().trim_start_matches('\u{feff}'),
    )?)
}

pub fn notify(message: &str, cancel: &AtomicBool) -> Result<()> {
    powershell(
        &json!({ "message": process::redact(message) }),
        NOTIFY,
        cancel,
    )?;
    Ok(())
}

fn powershell(payload: &Value, script: &str, cancel: &AtomicBool) -> Result<String> {
    ensure!(
        cfg!(windows),
        "Tác vụ này dùng Windows Task Scheduler hoặc Windows NotifyIcon"
    );
    let payload = STANDARD.encode(serde_json::to_vec(payload)?);
    let prefix = format!(
        "$ErrorActionPreference = 'Stop'\n\
         [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\n\
         $payloadBase64 = '{payload}'\n\
         $data = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($payloadBase64)) | ConvertFrom-Json\n"
    );
    let encoded = STANDARD.encode(
        format!("{prefix}\n{script}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let powershell =
        std::path::PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let output = process::run(
        &cmd(&[
            &powershell.to_string_lossy(),
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &encoded,
        ]),
        Duration::from_secs(30),
        cancel,
        None,
        |_, _| {},
    )?;
    Ok(output.checked()?.into())
}

const SCHEDULER: &str = r#"
if ($data.name -notmatch '^DeguEnv-[0-9a-f]{12}$') { throw 'Invalid task name' }
$existing = Get-ScheduledTask -TaskName $data.name -ErrorAction SilentlyContinue
if ($action -eq 'remove') {
    if ($existing) { Unregister-ScheduledTask -TaskName $data.name -Confirm:$false }
    @{ name = $data.name; enabled = $false; state = 'Removed' } | ConvertTo-Json -Compress
    return
}
if ($action -eq 'install') {
    if (-not (Test-Path -LiteralPath $data.executable -PathType Leaf)) { throw 'Missing deguenv executable' }
    $wrapper = @'
param($payload)
$data = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($payload)) | ConvertFrom-Json
$arguments = @($data.arguments | ForEach-Object { [string]$_ })
& $data.executable @arguments
exit $LASTEXITCODE
'@
    $runner = "& { $wrapper } '$payloadBase64'"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($runner))
    $powershell = Join-Path $PSHOME 'powershell.exe'
    $arguments = '-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand ' + $encoded
    $taskAction = New-ScheduledTaskAction -Execute $powershell -Argument $arguments -WorkingDirectory $data.project
    $time = [DateTime]::ParseExact($data.time, 'HH:mm', [Globalization.CultureInfo]::InvariantCulture)
    $trigger = New-ScheduledTaskTrigger -Daily -At $time
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $principal = New-ScheduledTaskPrincipal -UserId $sid -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Hours 4)
    Register-ScheduledTask -TaskName $data.name -Action $taskAction -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
    $existing = Get-ScheduledTask -TaskName $data.name
}
if (-not $existing) {
    @{ name = $data.name; enabled = $false; state = 'Not registered' } | ConvertTo-Json -Compress
} else {
    $info = Get-ScheduledTaskInfo -TaskName $data.name
    @{ name = $data.name; enabled = [bool]$existing.Settings.Enabled; state = [string]$existing.State;
       nextRun = $info.NextRunTime.ToString('o'); lastRun = $info.LastRunTime.ToString('o'); lastResult = $info.LastTaskResult } | ConvertTo-Json -Compress
}
"#;

const NOTIFY: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
    $icon.Icon = [System.Drawing.SystemIcons]::Information
    $icon.Text = 'DeguEnv'
    $icon.Visible = $true
    $icon.BalloonTipTitle = 'DeguEnv'
    $icon.BalloonTipText = [string]$data.message
    $icon.ShowBalloonTip(4000)
    Start-Sleep -Seconds 5
} finally {
    $icon.Visible = $false
    $icon.Dispose()
}
"#;
