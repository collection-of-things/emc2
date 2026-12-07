param(
    [Parameter(Mandatory)][ValidateSet('sample', 'key', 'close')][string]$Action,
    [Parameter(Mandatory)][int]$Client,
    [int]$Service,
    [ValidateSet('Enter', 'Down', 'Up', 'Escape')][string]$Key = 'Enter',
    [int]$Samples = 5
)
$ErrorActionPreference = 'Stop'

# Sum private resident memory and commit for the owned process trees.
function Read-Memory {
    $processes = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId
    $counters = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Property IDProcess,WorkingSetPrivate,PrivateBytes
    foreach ($root in @($Client, $Service)) {
        $ids = [System.Collections.Generic.HashSet[int]]::new()
        [void]$ids.Add($root)
        do {
            $changed = $false
            foreach ($process in $processes) {
                if ($ids.Contains($process.ParentProcessId) -and $ids.Add($process.ProcessId)) {
                    $changed = $true
                }
            }
        } while ($changed)
        $matches = @($counters | Where-Object { $ids.Contains($_.IDProcess) })
        if ($matches.Count -ne $ids.Count -or $matches.Count -eq 0) {
            throw "Process tree changed while sampling PID $root."
        }
        [pscustomobject]@{
            privateResident = ($matches | Measure-Object WorkingSetPrivate -Sum).Sum
            privateCommit = ($matches | Measure-Object PrivateBytes -Sum).Sum
            processes = $matches.Count
        }
    }
}

if ($Action -eq 'sample') {
    $readings = @(for ($index = 0; $index -lt $Samples; $index++) {
        $reading = @(Read-Memory)
        [pscustomobject]@{ client = $reading[0]; service = $reading[1] }
        if ($index + 1 -lt $Samples) { Start-Sleep -Milliseconds 650 }
    })
    ConvertTo-Json -InputObject $readings -Depth 4 -Compress
    exit
}

$process = Get-Process -Id $Client
if ($process.MainWindowHandle -eq 0) { throw "No visible window for PID $Client." }
if ($Action -eq 'close') {
    if (!$process.CloseMainWindow()) { throw "The test window did not accept close." }
    exit
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class InboxInput {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
}
'@
$null = (New-Object -ComObject WScript.Shell).AppActivate($Client)
for ($attempt = 0; $attempt -lt 10 -and [InboxInput]::GetForegroundWindow() -ne $process.MainWindowHandle; $attempt++) {
    Start-Sleep -Milliseconds 100
}
if ([InboxInput]::GetForegroundWindow() -ne $process.MainWindowHandle) {
    throw "The benchmark window did not receive focus."
}
$keyCode = @{ Enter = 13; Down = 40; Up = 38; Escape = 27 }[$Key]
[InboxInput]::keybd_event($keyCode, 0, 0, [UIntPtr]::Zero)
[InboxInput]::keybd_event($keyCode, 0, 2, [UIntPtr]::Zero)
