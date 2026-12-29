# Run the separate metrics build using synthetic state changes in that window only.
# cargo build --release --locked --features metrics --target-dir target/instrumented
[CmdletBinding()]
param(
    [string]$Exe = "$PSScriptRoot\..\target\instrumented\release\winisland.exe",
    [ValidateRange(1,50)][int]$Cycles=25
)
$ErrorActionPreference='Stop'
if (Get-Process -Name winisland -ErrorAction SilentlyContinue) {throw 'Close WinIsland before replay.'}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class IslandMotion {
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls,string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h,int msg,IntPtr flag,IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    public static bool Ready(IntPtr h,int id) {
        int pid;
        return h!=IntPtr.Zero && GetWindowThreadProcessId(h,out pid)!=0 && pid==id && IsWindowVisible(h);
    }
    public static void Close(IntPtr h,int id) {
        int pid;
        if(h!=IntPtr.Zero && GetWindowThreadProcessId(h,out pid)!=0 && pid==id)
            PostMessageW(h,0x10,IntPtr.Zero,IntPtr.Zero);
    }
    public static void Send(IntPtr h,int id,int msg,int value) {
        if(!Ready(h,id) || !PostMessageW(h,msg,(IntPtr)value,IntPtr.Zero))throw new Exception("Invalid or hidden overlay");
    }
}
'@
$directory=Join-Path $PSScriptRoot '..\target\measurements'
$null=New-Item -ItemType Directory -Force -Path $directory
$prefix=Join-Path (Resolve-Path $directory) ('motion-'+(Get-Date -Format 'yyyyMMdd-HHmmss'))
$info=[Diagnostics.ProcessStartInfo]::new()
$info.FileName=(Resolve-Path $Exe).Path
$info.UseShellExecute=$false
$info.EnvironmentVariables['WINISLAND_METRICS']="$prefix.csv"
$app=[Diagnostics.Process]::Start($info)
$target=0x8000+20
try {
    $clock=[Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 20
        $window=[IslandMotion]::FindWindow('WinIsland.LocalSend.Overlay.v1','WinIsland')
        if ($clock.Elapsed.TotalSeconds -gt 5 -or $app.HasExited){throw 'No test window.'}
    } until ([IslandMotion]::Ready($window,$app.Id))
    Start-Sleep -Milliseconds 1800
    $app.Refresh()
    $h0=$app.HandleCount
    $b0=$app.PrivateMemorySize64
    for($i=0;$i -lt $Cycles;$i++) {
        # Allow full settling in both directions, then reverse after 150 ms.
        foreach($step in @(@(1,1250),@(0,1000),@(1,150),@(0,1050))){
            [IslandMotion]::Send($window,$app.Id,$target,$step[0])
            Start-Sleep -Milliseconds $step[1]
        }
    }
    $app.Refresh()
    $h1=$app.HandleCount
    $b1=$app.PrivateMemorySize64
    Start-Sleep -Seconds 30
    $app.Refresh()
    $h2=$app.HandleCount
    $b2=$app.PrivateMemorySize64
} finally {
    if (!$app.HasExited) {
        [IslandMotion]::Close($window,$app.Id)
        if (!$app.WaitForExit(4000)) { throw 'Quit timed out.' }
    }
    $app.Dispose()
}
$frames=Import-Csv -LiteralPath "$prefix.csv"
$prev=$null
$targets=0
$settled=0
$durations=[Collections.Generic.List[double]]::new()
$intervals=foreach($f in $frames) {
    if($prev -and $prev.expanded -ne $f.expanded){$targets++}
    if($prev -and $prev.animating -eq 'true' -and $f.animating -eq 'false'){$settled++}
    if ($prev -and $prev.animating -eq 'true' -and $prev.expanded -eq $f.expanded) {
        ([long]$f.end_us-[long]$prev.end_us)/1000
        $durations.Add(([long]$f.end_us-[long]$f.start_us)/1000)
    }
    $prev=$f
}
if(!$intervals.Count -or $targets -ne 4*$Cycles) {throw "Expected $($Cycles*4) changes, observed $targets. Inspect $prefix.csv"}
function Get-Percentile([double[]]$Values,[double]$P){
    $sorted=@($Values|Sort-Object)
    $sorted[[Math]::Ceiling($P*$sorted.Count)-1]
}
[ordered]@{
    SHA256=(Get-FileHash $Exe).Hash
    TargetChanges=$targets
    Settled=$settled
    Frames=$frames.Count
    ActiveIntervals=$intervals.Count
    SubmissionHz=1000/($intervals|Measure-Object -Average).Average
    P95IntervalMs=Get-Percentile $intervals 0.95
    P99IntervalMs=Get-Percentile $intervals 0.99
    P95RenderMs=Get-Percentile $durations 0.95
    MaxIntervalMs=($intervals|Measure-Object -Maximum).Maximum
    StallsOver50Ms=@($intervals|Where-Object {$_ -gt 50}).Count
    HandlesBeforeEndAnd30s=@($h0,$h1,$h2)
    PrivateBytesBeforeEndAnd30s=@($b0,$b1,$b2)
    FinalWidth=$frames[-1].width
    FinalAnimating=$frames[-1].animating
} | ConvertTo-Json | Tee-Object -FilePath "$prefix.json"
