#requires -Version 5.1
<#
.SYNOPSIS
    Local state helper for the RustShell continuous improvement loop.

.DESCRIPTION
    Keeps .agent-loop/state.json and .agent-loop/activity.json in sync for the
    Loop Director, its subagents and the loop dashboard. Only touches files
    inside .agent-loop/. Never commits, pushes or modifies the working tree.

.EXAMPLES
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 status
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 stop -Detail "user request"
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 resume
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 lock-acquire -Iteration 2 -Task T-002
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 agent-start -Agent Tester -Task T-002 -Phase test-first -Detail "writing regression tests"
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 agent-progress -Agent Tester -Detail "running cargo test"
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 agent-end -Agent Tester -Status done -Summary "6 new tests"
    powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 phase -Phase verify -Detail "full gate"
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet(
        'status', 'stop', 'resume',
        'lock-acquire', 'lock-release',
        'agent-start', 'agent-progress', 'progress', 'agent-end',
        'phase', 'event', 'heartbeat'
    )]
    [string]$Command = 'status',

    [string]$Agent = '',
    [string]$Task = '',
    [string]$Phase = '',
    [string]$Detail = '',
    [string]$Status = '',
    [string]$Summary = '',
    [string]$Kind = '',
    [string]$Message = '',
    [int]$Iteration = 0,
    [int]$StaleMinutes = 10,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$loopDir = Join-Path $repoRoot '.agent-loop'
$statePath = Join-Path $loopDir 'state.json'
$activityPath = Join-Path $loopDir 'activity.json'
$backlogPath = Join-Path $loopDir 'backlog.md'
$journalPath = Join-Path $loopDir 'journal.md'
$stopPath = Join-Path $loopDir 'STOP'
$lockPath = Join-Path $loopDir 'lock'
$utf8 = New-Object System.Text.UTF8Encoding($false)

if (-not (Test-Path -LiteralPath $loopDir)) {
    New-Item -ItemType Directory -Path $loopDir -Force | Out-Null
}

function Now-Iso {
    return [DateTimeOffset]::Now.ToString('yyyy-MM-ddTHH:mm:sszzz')
}

function Parse-Iso([string]$Text) {
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    try {
        return [DateTimeOffset]::Parse($Text, [System.Globalization.CultureInfo]::InvariantCulture)
    } catch {
        return $null
    }
}

function ConvertTo-Hashtable($Value) {
    if ($null -eq $Value) { return $null }
    if ($Value -is [System.Management.Automation.PSCustomObject]) {
        $table = @{}
        foreach ($prop in $Value.PSObject.Properties) {
            $table[$prop.Name] = ConvertTo-Hashtable $prop.Value
        }
        return $table
    }
    if ($Value -is [System.Collections.IDictionary]) {
        $table = @{}
        foreach ($key in $Value.Keys) {
            $table[$key] = ConvertTo-Hashtable $Value[$key]
        }
        return $table
    }
    if ($Value -is [System.Collections.IEnumerable] -and -not ($Value -is [string])) {
        $items = @()
        foreach ($item in $Value) {
            $items += ,(ConvertTo-Hashtable $item)
        }
        return ,$items
    }
    return $Value
}

function Read-Json([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $raw = [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
    if ([string]::IsNullOrWhiteSpace($raw)) { return $null }
    try {
        $parsed = ConvertFrom-Json -InputObject $raw
        return ConvertTo-Hashtable $parsed
    } catch {
        return $null
    }
}

function Write-TextAtomic([string]$Path, [string]$Text) {
    $dir = Split-Path -Parent $Path
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
    $tmp = Join-Path $dir ('.' + [System.IO.Path]::GetFileName($Path) + '.' + [Guid]::NewGuid().ToString('N') + '.tmp')
    [System.IO.File]::WriteAllText($tmp, $Text, $utf8)
    if (Test-Path -LiteralPath $Path) {
        try {
            [System.IO.File]::Replace($tmp, $Path, [System.Management.Automation.Language.NullString]::Value)
            return
        } catch {
            Move-Item -LiteralPath $tmp -Destination $Path -Force
            return
        }
    }
    [System.IO.File]::Move($tmp, $Path)
}

function Write-Json([string]$Path, $Value) {
    $json = ($Value | ConvertTo-Json -Depth 20) + "`n"
    Write-TextAtomic $Path $json
}

function Append-Journal([string]$Text) {
    $existing = ''
    if (Test-Path -LiteralPath $journalPath) {
        $existing = [System.IO.File]::ReadAllText($journalPath, [System.Text.Encoding]::UTF8)
    }
    if ($existing.Length -gt 0 -and -not $existing.EndsWith("`n")) {
        $existing += "`n"
    }
    Write-TextAtomic $journalPath ($existing + $Text)
}

function New-Activity {
    return @{
        version   = 1
        updatedAt = $null
        iteration = 0
        taskId    = $null
        phase     = 'idle'
        detail    = ''
        nextId    = 1
        agents    = @()
        events    = @()
    }
}

function Get-State {
    $state = Read-Json $statePath
    if ($null -eq $state) { return @{} }
    return $state
}

function Get-Activity {
    $activity = Read-Json $activityPath
    if ($null -eq $activity) { return New-Activity }
    if (-not $activity.ContainsKey('version')) { $activity['version'] = 1 }
    if (-not $activity.ContainsKey('updatedAt')) { $activity['updatedAt'] = $null }
    if (-not $activity.ContainsKey('iteration')) { $activity['iteration'] = 0 }
    if (-not $activity.ContainsKey('taskId')) { $activity['taskId'] = $null }
    if (-not $activity.ContainsKey('phase')) { $activity['phase'] = 'idle' }
    if (-not $activity.ContainsKey('detail')) { $activity['detail'] = '' }
    if (-not $activity.ContainsKey('nextId')) { $activity['nextId'] = 1 }
    if (-not $activity.ContainsKey('agents') -or $null -eq $activity['agents']) { $activity['agents'] = @() }
    if (-not $activity.ContainsKey('events') -or $null -eq $activity['events']) { $activity['events'] = @() }
    $activity['agents'] = @($activity['agents'] | Where-Object { $null -ne $_ })
    $activity['events'] = @($activity['events'] | Where-Object { $null -ne $_ })
    return $activity
}

function Add-ActivityEvent($Activity, [string]$EventKind, [string]$Text, [string]$AgentName) {
    $event = @{
        at        = (Now-Iso)
        iteration = $Activity['iteration']
        taskId    = $Activity['taskId']
        kind      = $EventKind
        agent     = $AgentName
        message   = $Text
    }
    $events = @($Activity['events']) + @($event)
    if ($events.Count -gt 200) {
        $events = @($events[($events.Count - 200)..($events.Count - 1)])
    }
    $Activity['events'] = $events
    $Activity['updatedAt'] = (Now-Iso)
}

function Read-Lock {
    $info = @{}
    if (-not (Test-Path -LiteralPath $lockPath)) { return $info }
    foreach ($line in [System.IO.File]::ReadAllLines($lockPath, [System.Text.Encoding]::UTF8)) {
        $idx = $line.IndexOf('=')
        if ($idx -gt 0) {
            $info[$line.Substring(0, $idx).Trim()] = $line.Substring($idx + 1).Trim()
        }
    }
    return $info
}

function Update-LockHeartbeat {
    if (-not (Test-Path -LiteralPath $lockPath)) { return }
    $lines = @()
    $found = $false
    foreach ($line in [System.IO.File]::ReadAllLines($lockPath, [System.Text.Encoding]::UTF8)) {
        if ($line -match '^updated=') {
            $lines += ('updated=' + (Now-Iso))
            $found = $true
        } else {
            $lines += $line
        }
    }
    if (-not $found) {
        $lines += ('updated=' + (Now-Iso))
    }
    Write-TextAtomic $lockPath (($lines -join "`n") + "`n")
}

function Touch-Heartbeat {
    $now = Now-Iso
    $state = Get-State
    if ($state.Count -gt 0) {
        $state['heartbeatAt'] = $now
        Write-Json $statePath $state
    }
    Update-LockHeartbeat
}

function Find-RunningAgent($Activity, [string]$AgentName, [string]$TaskId) {
    $agents = @($Activity['agents'])
    for ($i = $agents.Count - 1; $i -ge 0; $i--) {
        $entry = $agents[$i]
        if ($null -eq $entry) { continue }
        if ($entry['agent'] -ne $AgentName) { continue }
        if ($entry['status'] -ne 'running') { continue }
        if (-not [string]::IsNullOrWhiteSpace($TaskId) -and $entry['taskId'] -ne $TaskId) { continue }
        return $entry
    }
    return $null
}

$now = Now-Iso

switch ($Command) {
    'status' {
        $state = Get-State
        $activity = Get-Activity
        $lock = Read-Lock
        $stopExists = Test-Path -LiteralPath $stopPath
        $running = @($activity['agents'] | Where-Object { $_['status'] -eq 'running' })
        Write-Output ("STATUS: {0} | mode: {1} | iteration: {2} | activeTask: {3} | lastTask: {4}" -f $state['status'], $state['mode'], $state['iteration'], $state['activeTask'], $state['lastTask'])
        Write-Output ("HEARTBEAT: {0}" -f $state['heartbeatAt'])
        Write-Output ("STOP: {0} | LOCK: {1}" -f $stopExists, $(if ($lock.Count -gt 0) { "iteration=$($lock['iteration']) task=$($lock['task']) updated=$($lock['updated'])" } else { 'none' }))
        Write-Output ("PHASE: {0} | DETAIL: {1}" -f $activity['phase'], $activity['detail'])
        if ($running.Count -gt 0) {
            foreach ($entry in $running) {
                Write-Output ("ACTIVE: {0} | task={1} | phase={2} | detail={3}" -f $entry['agent'], $entry['taskId'], $entry['phase'], $entry['detail'])
            }
        } else {
            Write-Output 'ACTIVE: none'
        }
    }

    'stop' {
        $reason = if ([string]::IsNullOrWhiteSpace($Detail)) { 'Loop stopped by user' } else { $Detail }
        Write-TextAtomic $stopPath ("stoppedAt=$now`nreason=$reason`n")
        $state = Get-State
        $state['status'] = 'stopped'
        $state['stoppedAt'] = $now
        Write-Json $statePath $state

        $activity = Get-Activity
        $agents = @($activity['agents'])
        foreach ($entry in $agents) {
            if ($null -ne $entry -and $entry['status'] -eq 'running') {
                $entry['status'] = 'cancelled'
                $entry['updatedAt'] = $now
                $entry['finishedAt'] = $now
                $entry['summary'] = 'Przerwano przez STOP'
            }
        }
        $activity['agents'] = $agents
        $activity['phase'] = 'stopped'
        $activity['detail'] = $reason
        Add-ActivityEvent $activity 'stop' $reason 'User'
        Write-Json $activityPath $activity
        Write-Output "STOP: $reason"
    }

    'resume' {
        if (Test-Path -LiteralPath $stopPath) {
            Remove-Item -LiteralPath $stopPath -Force
        }
        if (Test-Path -LiteralPath $lockPath) {
            Remove-Item -LiteralPath $lockPath -Force
        }
        $state = Get-State
        $state['status'] = 'running'
        $state['mode'] = 'continuous'
        $state['stoppedAt'] = $null
        $state['lastRunAt'] = $now
        $state['heartbeatAt'] = $now
        $state['consecutiveFailures'] = 0
        Write-Json $statePath $state

        $activity = Get-Activity
        $activity['phase'] = 'resuming'
        $activity['detail'] = 'Pętla wznowiona — oczekiwanie na Loop Director'
        Add-ActivityEvent $activity 'resume' 'Loop resumed by user' 'User'
        Write-Json $activityPath $activity

        $stamp = [DateTimeOffset]::Now.ToString('yyyy-MM-dd HH:mm')
        Append-Journal ("`n## Wznowienie — $stamp`n- Pętla wznowiona przez użytkownika (dashboard/CLI).`n")
        Write-Output 'RESUMED: status=running mode=continuous'
    }

    'lock-acquire' {
        if (Test-Path -LiteralPath $lockPath) {
            $lock = Read-Lock
            $stampText = if ($lock['updated']) { $lock['updated'] } elseif ($lock['started']) { $lock['started'] } else { '' }
            $stamp = Parse-Iso $stampText
            $ageMinutes = if ($null -ne $stamp) { ([DateTimeOffset]::Now - $stamp).TotalMinutes } else { 9999 }
            if (-not $Force -and $ageMinutes -lt $StaleMinutes) {
                Write-Output ("LOCKED: iteration={0} task={1} started={2} age={3:N1}m" -f $lock['iteration'], $lock['task'], $lock['started'], $ageMinutes)
                exit 2
            }
            Write-Output ("Reclaiming stale lock (age {0:N1}m)." -f $ageMinutes)
        }
        $state = Get-State
        if ($Iteration -le 0) { $Iteration = [int]$state['iteration'] }
        if ([string]::IsNullOrWhiteSpace($Task)) { $Task = [string]$state['activeTask'] }
        $lockText = "iteration=$Iteration`ntask=$Task`nstarted=$now`nupdated=$now`n"
        Write-TextAtomic $lockPath $lockText
        $state['lastRunAt'] = $now
        $state['heartbeatAt'] = $now
        Write-Json $statePath $state
        Write-Output ("LOCK ACQUIRED: iteration={0} task={1}" -f $Iteration, $Task)
    }

    'lock-release' {
        if (Test-Path -LiteralPath $lockPath) {
            Remove-Item -LiteralPath $lockPath -Force
            Write-Output 'LOCK RELEASED'
        } else {
            Write-Output 'LOCK: none'
        }
    }

    'agent-start' {
        if ([string]::IsNullOrWhiteSpace($Agent)) {
            Write-Output 'ERROR: agent-start requires -Agent'
            exit 1
        }
        $state = Get-State
        $activity = Get-Activity
        $iter = if ($Iteration -gt 0) { $Iteration } else { [int]$activity['iteration'] }
        if ($iter -le 0) { $iter = [int]$state['iteration'] }
        $taskId = if (-not [string]::IsNullOrWhiteSpace($Task)) { $Task } else { [string]$activity['taskId'] }
        if ([string]::IsNullOrWhiteSpace($taskId)) { $taskId = [string]$state['activeTask'] }
        $nextId = 1
        if ($activity.ContainsKey('nextId')) { $nextId = [int]$activity['nextId'] }
        $entry = @{
            id         = ('a-' + $nextId)
            agent      = $Agent
            taskId     = $taskId
            iteration  = $iter
            phase      = $Phase
            status     = 'running'
            detail     = $Detail
            startedAt  = $now
            updatedAt  = $now
            finishedAt = $null
            durationMs = $null
            summary    = $null
        }
        $agents = @($activity['agents']) + @($entry)
        if ($agents.Count -gt 60) {
            $agents = @($agents[($agents.Count - 60)..($agents.Count - 1)])
        }
        $activity['agents'] = $agents
        $activity['nextId'] = $nextId + 1
        $activity['iteration'] = $iter
        $activity['taskId'] = $taskId
        if (-not [string]::IsNullOrWhiteSpace($Phase)) { $activity['phase'] = $Phase }
        $activity['detail'] = $Detail
        $eventText = if (-not [string]::IsNullOrWhiteSpace($Detail)) { $Detail } else { $Phase }
        Add-ActivityEvent $activity 'agent-start' $eventText $Agent
        Write-Json $activityPath $activity
        Touch-Heartbeat
        Write-Output ("AGENT START: {0} ({1}) task={2} id=a-{3}" -f $Agent, $Phase, $taskId, $nextId)
    }

    { $_ -in @('agent-progress', 'progress') } {
        if ([string]::IsNullOrWhiteSpace($Agent)) {
            Write-Output 'ERROR: agent-progress requires -Agent'
            exit 1
        }
        $activity = Get-Activity
        $entry = Find-RunningAgent $activity $Agent $Task
        if ($null -eq $entry) {
            Touch-Heartbeat
            Write-Output ("NO ACTIVE AGENT: {0}" -f $Agent)
            exit 0
        }
        $entry['detail'] = $Detail
        if (-not [string]::IsNullOrWhiteSpace($Phase)) { $entry['phase'] = $Phase }
        $entry['updatedAt'] = $now
        if (-not [string]::IsNullOrWhiteSpace($Detail)) { $activity['detail'] = $Detail }
        if (-not [string]::IsNullOrWhiteSpace($Phase)) { $activity['phase'] = $Phase }
        $activity['updatedAt'] = $now
        Write-Json $activityPath $activity
        Touch-Heartbeat
        Write-Output ("PROGRESS: {0} - {1}" -f $Agent, $Detail)
    }

    'agent-end' {
        if ([string]::IsNullOrWhiteSpace($Agent)) {
            Write-Output 'ERROR: agent-end requires -Agent'
            exit 1
        }
        $finalStatus = if ([string]::IsNullOrWhiteSpace($Status)) { 'done' } else { $Status.ToLowerInvariant() }
        if ($finalStatus -notin @('done', 'failed', 'cancelled')) {
            $finalStatus = 'done'
        }
        $activity = Get-Activity
        $entry = Find-RunningAgent $activity $Agent $Task
        if ($null -eq $entry) {
            Touch-Heartbeat
            Write-Output ("NO ACTIVE AGENT: {0}" -f $Agent)
            exit 0
        }
        $started = Parse-Iso ([string]$entry['startedAt'])
        $durationMs = $null
        if ($null -ne $started) {
            $durationMs = [int][Math]::Max(0, ([DateTimeOffset]::Now - $started).TotalMilliseconds)
        }
        $entry['status'] = $finalStatus
        $entry['summary'] = $Summary
        $entry['finishedAt'] = $now
        $entry['updatedAt'] = $now
        $entry['durationMs'] = $durationMs
        Add-ActivityEvent $activity ('agent-' + $finalStatus) $Summary $Agent
        Write-Json $activityPath $activity
        Touch-Heartbeat
        Write-Output ("AGENT END: {0} status={1} durationMs={2}" -f $Agent, $finalStatus, $durationMs)
    }

    'phase' {
        $state = Get-State
        $activity = Get-Activity
        $iter = if ($Iteration -gt 0) { $Iteration } else { [int]$state['iteration'] }
        $taskId = if (-not [string]::IsNullOrWhiteSpace($Task)) { $Task } else { [string]$activity['taskId'] }
        if ([string]::IsNullOrWhiteSpace($taskId)) { $taskId = [string]$state['activeTask'] }
        $activity['iteration'] = $iter
        if (-not [string]::IsNullOrWhiteSpace($taskId)) { $activity['taskId'] = $taskId }
        if (-not [string]::IsNullOrWhiteSpace($Phase)) { $activity['phase'] = $Phase }
        $activity['detail'] = $Detail
        $eventText = if (-not [string]::IsNullOrWhiteSpace($Phase)) {
            if (-not [string]::IsNullOrWhiteSpace($Detail)) { "$Phase — $Detail" } else { $Phase }
        } else { $Detail }
        Add-ActivityEvent $activity 'phase' $eventText 'Loop Director'
        Write-Json $activityPath $activity

        $state['heartbeatAt'] = $now
        if (-not [string]::IsNullOrWhiteSpace($Task)) { $state['activeTask'] = $Task }
        if ($Iteration -gt 0) { $state['iteration'] = $Iteration }
        Write-Json $statePath $state
        Update-LockHeartbeat
        Write-Output ("PHASE: {0} - {1}" -f $Phase, $Detail)
    }

    'event' {
        $activity = Get-Activity
        $eventKind = if ([string]::IsNullOrWhiteSpace($Kind)) { 'note' } else { $Kind }
        $text = if (-not [string]::IsNullOrWhiteSpace($Message)) { $Message } else { $Detail }
        $agentName = if ([string]::IsNullOrWhiteSpace($Agent)) { 'Loop Director' } else { $Agent }
        if ($Iteration -gt 0) { $activity['iteration'] = $Iteration }
        if (-not [string]::IsNullOrWhiteSpace($Task)) { $activity['taskId'] = $Task }
        Add-ActivityEvent $activity $eventKind $text $agentName
        Write-Json $activityPath $activity
        Touch-Heartbeat
        Write-Output ("EVENT [{0}]: {1}" -f $eventKind, $text)
    }

    'heartbeat' {
        Touch-Heartbeat
        Write-Output ("HEARTBEAT: {0}" -f $now)
    }
}
