# Launch until the overlay is visible, wait for one composition flush, then Quit.
# Close existing WinIsland instances first. The script never closes other instances.
[CmdletBinding()]
param([string]$Exe = "$PSScriptRoot\..\target\release\winisland.exe",
    [ValidateRange(1,100)][int]$Count=20)
$ErrorActionPreference="Stop"
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
public static class IslandStart {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string title);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h,int msg,IntPtr wp,IntPtr lp);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport("dwmapi.dll")] static extern int DwmFlush();
 public static double[] Measure(string exe,int count){
  var ms=new double[count];
  if (FindWindow("WinIsland.LocalSend.Overlay.v1","WinIsland")!=IntPtr.Zero)throw new Exception("Already running");
  for(int i=0;i<count;i++){
   var sw=Stopwatch.StartNew();
   using(var app=Process.Start(new ProcessStartInfo(exe){UseShellExecute=false})){
    IntPtr h;
    int process;
    do {
    h=FindWindow("WinIsland.LocalSend.Overlay.v1","WinIsland");
     if (h!=IntPtr.Zero && GetWindowThreadProcessId(h,out process)!=0 && process==app.Id && IsWindowVisible(h))break;
     if(app.HasExited || sw.Elapsed.TotalSeconds>3)throw new Exception("No visible window");
     Thread.Sleep(1);
    }while(true);
    DwmFlush();
    ms[i]=sw.Elapsed.TotalMilliseconds;
    if(!PostMessageW(h,273,(IntPtr)111,IntPtr.Zero)||!app.WaitForExit(2500)||app.ExitCode!=0)throw new Exception("Quit failed");
   }
  }
  return ms;
 }
}
'@

$directory=Join-Path $PSScriptRoot '..\target\measurements'
$null=New-Item -ItemType Directory -Force -Path $directory
$ms=[IslandStart]::Measure((Resolve-Path $Exe).Path,$Count)
[pscustomobject]@{
 SHA256=(Get-FileHash -LiteralPath $Exe).Hash
 Runs=$Count
 P95Ms=@($ms|Sort-Object)[[int][Math]::Ceiling(0.95*$Count)-1]
 SamplesMs=$ms
} | ConvertTo-Json | Tee-Object -FilePath (Join-Path $directory ('launch-'+(Get-Date -Format 'yyyyMMdd-HHmmss')+'.json'))
