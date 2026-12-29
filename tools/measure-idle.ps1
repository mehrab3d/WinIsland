# Run with WinIsland closed. This script owns just the instance it launches.
[CmdletBinding()]
param(
    [string]$Exe = "$PSScriptRoot\..\target\release\winisland.exe",
    [switch]$AfterMenu,
    [ValidateRange(0,600)][int]$Warmup = 60,
    [ValidateRange(1,3600)][int]$Seconds = 300,
    [string]$OutputDirectory = "$PSScriptRoot\..\target\measurements"
)
$ErrorActionPreference = 'Stop'
if (Get-Process -Name winisland -ErrorAction SilentlyContinue) {
    throw 'Close WinIsland before starting a clean measurement.'
}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class IslandCounters {
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int id);
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int L,T,R,B; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out Rect r);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    public static bool IsResting(IntPtr h,int dpi){Rect r;return GetWindowRect(h,out r) && r.R-r.L==(int)Math.Round(228*dpi/96.0,MidpointRounding.AwayFromZero) && r.B-r.T==(int)Math.Round(38*dpi/96.0,MidpointRounding.AwayFromZero);}
    public static int Owner(IntPtr h){int id;GetWindowThreadProcessId(h,out id);return id;}
    [DllImport("user32.dll")] public static extern int GetGuiResources(IntPtr h, int kind);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, int msg, IntPtr wp, IntPtr lp);
}
'@
$null = New-Item -ItemType Directory -Force -Path $OutputDirectory
$hash = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash
$prefix = Join-Path $OutputDirectory (Get-Date -Format 'yyyyMMdd-HHmmss')
$logical = [Environment]::ProcessorCount
$previousDpi=[IslandCounters]::SetThreadDpiAwarenessContext(-4)
$timer = [Diagnostics.Stopwatch]::StartNew()
$app = Start-Process -FilePath (Resolve-Path $Exe) -PassThru
try {
    $window = [IntPtr]::Zero
    do {
        if ($app.HasExited -or $timer.Elapsed.TotalSeconds -gt 8) { throw 'No visible idle window.' }
        $app.Refresh()
        $window = [IslandCounters]::FindWindow("WinIsland.Companion.Overlay.v1","WinIsland")
        if ($window -ne 0 -and [IslandCounters]::Owner($window) -ne $app.Id) { $window = [IntPtr]::Zero }
        if ($window -eq 0) {Start-Sleep -Milliseconds 10}
    } while ($window -eq 0 -or ![IslandCounters]::IsWindowVisible($window))
    $visibleMs = $timer.Elapsed.TotalMilliseconds
    $dpi = [IslandCounters]::GetDpiForWindow($window)
    Write-Output "PID $($app.Id) visible at $dpi DPI. Warm-up $Warmup s, sampling $Seconds s. Logs at $prefix"
    $paths = '\Process(winisland)\ID Process','\Process(winisland)\Working Set - Private'
    if ($AfterMenu) {
        # Exercise the native menu before the idle sample. The system creates
        # additional windows and thread-local timers on first use.
        Start-Sleep -Milliseconds 300
        $null=[IslandCounters]::PostMessageW($window,0x205,0,0)
        Start-Sleep -Milliseconds 350
        $null=[IslandCounters]::PostMessageW($window,0x1f,0,0)
        Start-Sleep -Milliseconds 500
    }
    if ($Warmup -gt 0) { Start-Sleep -Seconds $Warmup }
    $samples = Get-Counter -Counter $paths -SampleInterval 1 -MaxSamples ($Seconds + 1) |
        ForEach-Object {
            $app.Refresh()
            $values = $_.CounterSamples
            if ($app.HasExited -or $values[0].CookedValue -ne $app.Id) { throw 'Process changed.' }
            [pscustomobject]@{
                Elapsed = $timer.Elapsed.TotalSeconds
                CPU = $app.TotalProcessorTime.TotalSeconds
                PrivateWS = [long]$values[1].CookedValue
                PrivateBytes = $app.PrivateMemorySize64
                TotalWS = $app.WorkingSet64
                Handles = $app.HandleCount
                Threads = $app.Threads.Count
                GDI = [IslandCounters]::GetGuiResources($app.Handle,0)
                USER = [IslandCounters]::GetGuiResources($app.Handle,1)
                Visible = [IslandCounters]::IsWindowVisible($window)
                Resting = [IslandCounters]::IsResting($window,$dpi)
            }
        }
    $samples | Export-Csv -LiteralPath "$prefix.csv"
    $duration = $samples[-1].Elapsed - $samples[0].Elapsed
    $cpu = 100 * ($samples[-1].CPU - $samples[0].CPU) / ($duration * $logical)
    $summary = [ordered]@{
        SHA256 = $hash
        PID = $app.Id
        LogicalProcessors = $logical
        FirstVisibleWindowMs = [math]::Round($visibleMs,2)
        DPI = $dpi
        AfterMenu = $AfterMenu.IsPresent
        WarmupSeconds = $Warmup
        ElapsedSeconds = [math]::Round($duration,3)
        Samples = $samples.Count
        HiddenSamples = @($samples | Where-Object { !$_.Visible }).Count
        NonIdleSamples = @($samples | Where-Object { !$_.Resting }).Count
        NormalizedCPUPercent = [math]::Round($cpu,5)
    }
    foreach ($name in 'PrivateWS','PrivateBytes','TotalWS','Handles','Threads','GDI','USER') {
        $stats = $samples | Measure-Object -Property $name -Minimum -Maximum -Average
        $summary[$name] = [ordered]@{Min=$stats.Minimum;Mean=$stats.Average;Peak=$stats.Maximum;End=$samples[-1].$name}
    }
    $summary | ConvertTo-Json | Tee-Object -FilePath "$prefix.json"
} finally {
    if (!$app.HasExited -and $window -ne 0) {
        $null = [IslandCounters]::PostMessageW($window,0x10,0,0)
        if (!$app.WaitForExit(3000)) { Write-Warning 'Window did not close on request.' }
    }
    $app.Dispose()
    $null=[IslandCounters]::SetThreadDpiAwarenessContext($previousDpi)
}
