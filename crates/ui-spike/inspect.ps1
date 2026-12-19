param([int]$Step = 20)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$thumbnails = Join-Path $root "target\spike-sources\thumbnails"
$journals = Join-Path $root "target\journals"
$exe = Join-Path $root "target\release\palaclips-ui-spike.exe"
$stamp = Get-Date -Format "yyyy-MM-dd_HH-mm"
$journal = Join-Path $journals "ui-spike-inspect-$stamp.txt"
if (-not (Test-Path (Join-Path $thumbnails "500.jpg"))) { throw "miniatures absentes : lancer measure.ps1 d'abord" }
New-Item -ItemType Directory -Force $journals | Out-Null
function Write-Journal([string]$Line) { $Line | Tee-Object -FilePath $journal -Append | Write-Host }

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class Marks {
    [StructLayout(LayoutKind.Sequential)] public struct Area { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out Area area);
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr window);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr window, IntPtr context);
    [DllImport("gdi32.dll")] static extern uint SetPixel(IntPtr context, int x, int y, uint color);
    [DllImport("gdi32.dll")] static extern uint GetPixel(IntPtr context, int x, int y);
    [DllImport("gdi32.dll")] static extern bool GdiFlush();
    const uint Color = 0x00FF00FF;

    public static List<int[]> Find(IntPtr window, int step, bool paint) {
        Area area;
        if (!GetClientRect(window, out area)) throw new Exception("GetClientRect");
        IntPtr context = GetDC(window);
        if (context == IntPtr.Zero) throw new Exception("GetDC");
        var missing = new List<int[]>();
        try {
            for (int y = step / 2; y < area.Bottom; y += step)
                for (int x = step / 2; x < area.Right; x += step) {
                    if (paint) SetPixel(context, x, y, Color);
                    else if (GetPixel(context, x, y) != Color) missing.Add(new[] { x, y });
                }
            GdiFlush();
        }
        finally { ReleaseDC(window, context); }
        return missing;
    }

    public static int Count(IntPtr window, int step) {
        Area area;
        GetClientRect(window, out area);
        int columns = 0, rows = 0;
        for (int x = step / 2; x < area.Right; x += step) columns++;
        for (int y = step / 2; y < area.Bottom; y += step) rows++;
        return columns * rows;
    }
}
'@
[Marks]::SetProcessDPIAware() | Out-Null

function Send-Command([string]$Command) {
    $app.StandardInput.WriteLine($Command)
    $app.StandardInput.Flush()
}

function Show-Redrawn([string]$Label, [string]$Command) {
    [Marks]::Find($window, $Step, $true) | Out-Null
    $lost = [Marks]::Find($window, $Step, $false).Count
    if ($Command) { Send-Command $Command }
    Start-Sleep -Milliseconds 1500
    $missing = [Marks]::Find($window, $Step, $false)
    $total = [Marks]::Count($window, $Step)
    $zone = "aucune"
    if ($missing.Count) {
        $x = $missing | ForEach-Object { $_[0] } | Measure-Object -Minimum -Maximum
        $y = $missing | ForEach-Object { $_[1] } | Measure-Object -Minimum -Maximum
        $zone = "x $($x.Minimum) à $($x.Maximum), y $($y.Minimum) à $($y.Maximum)"
    }
    Write-Journal ("{0,-30} {1,5} marques effacées sur {2} ({3:N1} %), zone : {4} ; {5} manquantes juste après la pose" -f $Label, $missing.Count, $total, (100 * $missing.Count / $total), $zone, $lost)
}

function Wait-Element([string]$Name) {
    $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $found = [System.Windows.Automation.AutomationElement]::FromHandle($window).FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
        if ($found) { return $found }
        Start-Sleep -Milliseconds 50
    } while ($clock.Elapsed.TotalSeconds -lt 5)
    throw "élément absent de l'arbre UI Automation : $Name"
}

function Show-Tree([string]$Label) {
    Write-Journal "arbre UI Automation, $Label"
    $tree = [System.Windows.Automation.AutomationElement]::FromHandle($window)
    $all = $tree.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($element in $all) {
        $value = $null
        $patterns = @($element.GetSupportedPatterns() | ForEach-Object { $_.ProgrammaticName -replace "PatternIdentifiers.Pattern", "" })
        $pattern = $null
        if ($element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) { $value = $pattern.Current.Value }
        $current = $element.Current
        Write-Journal ("  {0} « {1} » valeur « {2} » focus {3} [{4}]" -f ($current.ControlType.ProgrammaticName -replace "ControlType.", ""), $current.Name, $value, $current.IsKeyboardFocusable, ($patterns -join ", "))
    }
}

$app = $null
$failure = $null
try {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.ArgumentList.Add($thumbnails)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.Environment["PATH"] = (Join-Path $root "third_party\ffmpeg\bin") + ";" + $env:PATH
    $app = [Diagnostics.Process]::Start($start)
    $deadline = (Get-Date).AddSeconds(15)
    do { Start-Sleep -Milliseconds 100; $app.Refresh() } until ($app.HasExited -or $app.MainWindowTitle -eq "PalaClips UI spike" -or (Get-Date) -gt $deadline)
    if ($app.HasExited -or $app.MainWindowTitle -ne "PalaClips UI spike") { throw "fenêtre du prototype introuvable" }
    $window = $app.MainWindowHandle
    Start-Sleep -Milliseconds 1000
    Show-Redrawn "État, vumètres animés"
    Show-Redrawn "État vers Galerie" "gallery"
    Show-Redrawn "Galerie immobile"
    Wait-Element "Clip 1" | Out-Null
    Show-Tree "Galerie"
    Send-Command "state"
    Wait-Element "Mix complet" | Out-Null
    Show-Tree "État"
    (Wait-Element "Galerie").GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Element "Clip 1" | Out-Null
    Show-Tree "après activation de Galerie"
    Send-Command "quit"
    if (-not $app.WaitForExit(10000)) { throw "le prototype ne se ferme pas" }
}
catch { $failure = "$_ ($($_.InvocationInfo.ScriptLineNumber))" }
finally {
    if ($app -and -not $app.HasExited) { $app.Kill() }
    Write-Journal "$(Get-Date -Format s) $(if ($failure) { "ÉCHEC : $failure" } else { 'OK' })"
}
if ($failure) { exit 1 }
