[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet('Install','Start','Stop','Restart','Status','Remove')]
    [string]$Action,
    [string]$Origin,
    [ValidateRange(0,4095)][int]$Display = 0
)

$ErrorActionPreference = 'Stop'
if ($Action -ne 'Install' -and ($PSBoundParameters.ContainsKey('Origin') -or $PSBoundParameters.ContainsKey('Display'))) {
    throw '-Origin and -Display only apply to Install.'
}
$root = (Get-Item -LiteralPath (Split-Path $PSScriptRoot -Parent)).FullName
$agent = Join-Path $root 'target\debug\remotedesk-agent.exe'
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$name = "RemoteDesk Host $user"
$taskPath = '\'
$task = Get-ScheduledTask -TaskPath $taskPath -TaskName $name -ErrorAction SilentlyContinue
if ($task) {
    if (@($task.Actions).Count -ne 1 -or $task.Actions[0].Execute -ne $agent -or
        $task.Actions[0].WorkingDirectory -ne $root -or
        $task.Actions[0].Arguments -notmatch '^host --display [0-9]{1,4} --origin \S+ --background$') {
        throw 'This task name is already in use outside this checkout. No changes were made.'
    }
} elseif ($Action -ne 'Install') {
    if ($Action -eq 'Status') { 'RemoteDesk Host task is not installed.'; return }
    throw 'Install the RemoteDesk Host task first.'
}

$scheduler = New-Object -ComObject 'Schedule.Service'
$scheduler.Connect()
$folder = $scheduler.GetFolder($taskPath)

function Wait-HostState([bool]$Running) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $count = $folder.GetTask($name).GetInstances(0).Count
        if (($count -gt 0) -eq $Running) {
            if (!$Running) { return }
            # A rejected console, missing enrollment or duplicate tray exits at startup.
            Start-Sleep -Seconds 2
            if ($folder.GetTask($name).GetInstances(0).Count -gt 0) { return }
        }
        Start-Sleep -Milliseconds 250
    } while ($timer.Elapsed.TotalSeconds -lt 15)
    $info = Get-ScheduledTaskInfo -TaskPath $taskPath -TaskName $name
    if ($Running) { throw "RemoteDesk did not stay running. Task result: $($info.LastTaskResult). Check the local console, enrollment and any manually started tray." }
    throw 'RemoteDesk did not stop gracefully. Close it from the tray before trying again.'
}

function Get-HostTaskProcesses {
    # Task Scheduler can drop its instance record before the application exits.
    # Restrict the check to this checkout and the action in this Windows session.
    $sessionId = (Get-Process -Id $PID).SessionId
    $actionSuffix = ' ' + $task.Actions[0].Arguments
    Get-CimInstance Win32_Process -Filter "Name='remotedesk-agent.exe' AND SessionId=$sessionId" |
        Where-Object { $_.ExecutablePath -eq $agent -and $_.CommandLine -and
            $_.CommandLine.EndsWith($actionSuffix, [StringComparison]::OrdinalIgnoreCase) }
}

function Wait-HostTaskExit {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (@(Get-HostTaskProcesses).Count -eq 0) { return }
        Start-Sleep -Milliseconds 250
    } while ($timer.Elapsed.TotalSeconds -lt 15)
    throw 'The previous RemoteDesk process is still exiting. Close it from the tray before starting it again.'
}

function Start-HostTask {
    if (!(Test-Path -LiteralPath $agent -PathType Leaf)) { throw 'Build the Windows agent first.' }
    Enable-ScheduledTask -TaskPath $taskPath -TaskName $name | Out-Null
    Start-ScheduledTask -TaskPath $taskPath -TaskName $name
    Wait-HostState $true
    'RemoteDesk Host is running. Look for its tray icon.'
}

function Stop-HostTask {
    Disable-ScheduledTask -TaskPath $taskPath -TaskName $name | Out-Null
    $registered = $folder.GetTask($name)
    if ($registered.GetInstances(0).Count -gt 0) { $registered.Stop(0) }
    Wait-HostState $false
    Wait-HostTaskExit
    'RemoteDesk Host is stopped. Automatic start is paused.'
}

switch ($Action) {
    'Install' {
        if ($task) { throw 'Already installed. Use Start or Restart. To change the origin or display, Remove and Install again.' }
        if (!(Test-Path -LiteralPath $agent -PathType Leaf)) { throw 'Build the Windows agent first.' }
        $parsed = $null
        if ($Origin -ne 'http://127.0.0.1:8080' -and (
            !$Origin -or $Origin.Length -gt 240 -or $Origin -notmatch '^https://[a-z0-9.\[\]:-]+$' -or
            ![Uri]::TryCreate($Origin, [UriKind]::Absolute, [ref]$parsed) -or
            !$parsed.Host -or $parsed.Port -le 0
        )) { throw 'Set -Origin to the paired HTTPS address without a trailing slash, or http://127.0.0.1:8080.' }
        $exec = [Security.SecurityElement]::Escape($agent)
        $work = [Security.SecurityElement]::Escape($root)
        $url = [Security.SecurityElement]::Escape($Origin.ToLowerInvariant())
        $definition = $scheduler.NewTask(0)
        $definition.XmlText = @"
<Task xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task" version="1.3">
  <RegistrationInfo><Description>RemoteDesk Windows host for the current user's interactive desktop.</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><UserId>$user</UserId><Delay>PT5S</Delay></LogonTrigger>
    <SessionStateChangeTrigger><Delay>PT5S</Delay><UserId>$user</UserId><StateChange>SessionUnlock</StateChange></SessionStateChangeTrigger>
  </Triggers>
  <Principals>
    <Principal id="User"><UserId>$user</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate><ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure><Interval>PT1M</Interval><Count>2</Count></RestartOnFailure>
  </Settings>
  <Actions Context="User"><Exec><Command>$exec</Command><Arguments>host --display $Display --origin $url --background</Arguments><WorkingDirectory>$work</WorkingDirectory></Exec></Actions>
</Task>
"@
        if ($PSCmdlet.ShouldProcess($name, 'Register interactive Windows task and start RemoteDesk Host')) {
            Register-ScheduledTask -TaskPath $taskPath -TaskName $name -Xml $definition.XmlText | Out-Null
            Start-HostTask
        }
    }
    'Start' { if ($PSCmdlet.ShouldProcess($name, 'Enable and start')) { Start-HostTask } }
    'Stop' { if ($PSCmdlet.ShouldProcess($name, 'Pause automatic start and stop')) { Stop-HostTask } }
    'Restart' { if ($PSCmdlet.ShouldProcess($name, 'Restart')) { Stop-HostTask; Start-HostTask } }
    'Status' {
        $info = Get-ScheduledTaskInfo -TaskPath $taskPath -TaskName $name
        [pscustomobject]@{
            Task = $name; State = $task.State; Running = $folder.GetTask($name).GetInstances(0).Count -gt 0
            LastRun = $info.LastRunTime; LastResult = $info.LastTaskResult
            HostArguments = $task.Actions[0].Arguments
        }
    }
    'Remove' {
        if ($PSCmdlet.ShouldProcess($name, 'Stop and remove')) {
            Stop-HostTask
            Unregister-ScheduledTask -TaskPath $taskPath -TaskName $name -Confirm:$false
            'RemoteDesk Host task removed. Device pairing is unchanged.'
        }
    }
}
