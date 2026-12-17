param(
    [string]$Device = "",
    [string]$Name = "game-lists"
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$workDir = Join-Path $root "target\game-lists"
$journalDir = Join-Path $root "target\journals"
New-Item -ItemType Directory -Force $workDir, $journalDir | Out-Null
$journal = Join-Path $journalDir "$Name-$(Get-Date -Format "yyyy-MM-dd_HH-mm").txt"
$gameExe = Join-Path $workDir "tone-game.exe"
$toolExe = Join-Path $workDir "tone-tool.exe"
$otherExe = Join-Path $workDir "tone-other.exe"

function Write-Journal([string]$Line) {
    $Line | Tee-Object -FilePath $journal -Append | Write-Host
}

Add-Type -Namespace PalaClips -Name Windows -MemberDefinition @'
[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr window);
[DllImport("user32.dll")] public static extern System.IntPtr FindWindowEx(System.IntPtr parent, System.IntPtr after, string cls, string title);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr window, out uint pid);
[DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, System.UIntPtr extra);
'@

function Get-ToneWindow($Process) {
    $window = [IntPtr]::Zero
    while (($window = [PalaClips.Windows]::FindWindowEx([IntPtr]::Zero, $window, "PalaClipsAvEmitter", [NullString]::Value)) -ne [IntPtr]::Zero) {
        $owner = 0
        [PalaClips.Windows]::GetWindowThreadProcessId($window, [ref]$owner) | Out-Null
        if ($owner -eq $Process.Id) { return $window }
    }
    throw "fenêtre de $($Process.Name) introuvable"
}

function Set-Focus([IntPtr]$Window, [string]$Label) {
    [PalaClips.Windows]::keybd_event(0xE8, 0, 0, [UIntPtr]::Zero)
    [PalaClips.Windows]::keybd_event(0xE8, 0, 2, [UIntPtr]::Zero)
    [PalaClips.Windows]::SetForegroundWindow($Window) | Out-Null
    Start-Sleep -Milliseconds 400
    if ([PalaClips.Windows]::GetForegroundWindow() -ne $Window) { throw "Windows a refusé de passer $Label au premier plan" }
}

function Start-Tone([string]$Exe, [int]$Hz, [string]$Window) {
    $arguments = @("play-tone", "--hz", "$Hz", "--seconds", "60")
    if ($Window) { $arguments += @("--window", $Window) }
    if ($Device) { $arguments += @("--device", "`"$Device`"") }
    Start-Process $Exe -ArgumentList $arguments -PassThru -NoNewWindow
}

function Get-GameTones([string]$Clip) {
    $tracks = python -I -X utf8 (Join-Path $root "scripts\measure-tones.py") $Clip --hz 440 --hz 880 --json | Out-String | ConvertFrom-Json
    foreach ($second in ($tracks | Where-Object title -EQ "Jeu").seconds) {
        $game, $tool = $second.PSObject.Properties.Value
        [pscustomobject]@{ Game = $null -ne $game -and $game -gt -40; Tool = $null -ne $tool -and $tool -gt -40 }
    }
}

function Test-Case([string]$Label, [string]$GameWindow, [string]$ToolWindow, [string]$Lists, [switch]$CloseGame, [switch]$LeaveTool, [switch]$RelaunchGame) {
    $clips = Join-Path $workDir "clips"
    Remove-Item $clips -Recurse -Force -ErrorAction SilentlyContinue
    if (Test-Path $clips) { throw "le dossier $clips n'a pas pu être vidé" }
    $tones = @()
    $replay = $null
    try {
        $tones += Start-Tone $gameExe 440 $GameWindow
        $tones += Start-Tone $toolExe 880 $ToolWindow
        if ($LeaveTool) { $tones += Start-Tone $otherExe 220 "normal" }
        Start-Sleep -Seconds 3
        $game = Get-ToneWindow $tones[0]
        $tool = Get-ToneWindow $tones[1]
        Set-Focus $game "le jeu"
        $start = [Diagnostics.ProcessStartInfo]::new($cli, "replay --target primary --fps 30 --height 360 --bitrate-mbps 1 --duration 15 --no-mic --clips-dir `"$clips`" $Lists")
        $start.RedirectStandardInput = $true
        $start.RedirectStandardOutput = $true
        $start.UseShellExecute = $false
        $replay = [Diagnostics.Process]::Start($start)
        $output = $replay.StandardOutput.ReadToEndAsync()
        Start-Sleep -Seconds 6
        Set-Focus $tool "l'outil"
        Start-Sleep -Seconds 3
        if ($CloseGame) { Stop-Process -Id $tones[0].Id -Force }
        Start-Sleep -Seconds 2
        if ($RelaunchGame) { $tones += Start-Tone $gameExe 440 }
        Start-Sleep -Seconds 2
        if ($RelaunchGame -and [PalaClips.Windows]::GetForegroundWindow() -ne $tool) { throw "le jeu relancé est passé devant l'outil" }
        if ($RelaunchGame -and $tones[-1].HasExited) { throw "le jeu relancé s'est arrêté" }
        if ($LeaveTool) { Set-Focus (Get-ToneWindow $tones[2]) "l'autre appli" }
        Start-Sleep -Seconds 1
        $replay.StandardInput.WriteLine("")
        Start-Sleep -Seconds 4
        $replay.StandardInput.WriteLine("q")
        if (-not $replay.WaitForExit(25000)) { throw "le replay ne s'arrête pas" }
        $clip = Get-ChildItem $clips -Recurse -Filter *.mp4 -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $clip) { throw "aucun clip : $($output.Result)" }
        $seconds = @(Get-GameTones $clip.FullName)
        if (-not $seconds) { throw "piste Jeu introuvable dans $($clip.Name)" }
        $last = $seconds[-2]
        $expected = if ($CloseGame) { "tone-tool" } else { "tone-game" }
        $named = $clip.Name.StartsWith("$($expected)_") -and $clip.Directory.Name -eq $expected
        $heard = if ($CloseGame) {
            $seconds.Where({ $_.Game }).Count -gt 0 -and $last.Tool -and -not $last.Game
        } else {
            $seconds.Where({ $_.Tool -or -not $_.Game }).Count -eq 0
        }
        $ok = $named -and $heard
        Write-Journal "$(if ($ok) { 'OK   ' } else { 'ÉCHEC' }) $Label : clip $($clip.Directory.Name)\$($clip.Name), piste Jeu $($seconds.Where({ $_.Game }).Count) s de jeu et $($seconds.Where({ $_.Tool }).Count) s d'outil sur $($seconds.Count) s"
        if (-not $ok) { Write-Journal "$($seconds | ForEach-Object { "jeu $($_.Game), outil $($_.Tool)" } | Out-String)$($output.Result)" }
        return $ok
    } catch {
        Write-Journal "ÉCHEC $Label : $_"
        return $false
    } finally {
        $tones | Where-Object { -not $_.HasExited } | Stop-Process -Force -ErrorAction SilentlyContinue
        if ($replay -and -not $replay.HasExited) { $replay.Kill() }
        Remove-Item $clips -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$previous = [PalaClips.Windows]::GetForegroundWindow()
$results = @()
try {
    cargo build --release -q -p palaclips-cli
    if ($LASTEXITCODE -ne 0) { throw "compilation de palaclips-cli impossible" }
    $env:PATH = "$root\third_party\ffmpeg\bin;$env:PATH"
    $cli = Join-Path $root "target\release\palaclips-cli.exe"
    Copy-Item $cli $gameExe -Force
    Copy-Item $cli $toolExe -Force
    Copy-Item $cli $otherExe -Force
    Write-Journal "$(Get-Date -Format s) $Name : jeu 440 Hz (tone-game.exe), outil 880 Hz (tone-tool.exe) mis au premier plan pendant le replay"
    $results += Test-Case "outil ignoré" "borderless" "borderless" "--ignore-game tone-tool.exe"
    $results += Test-Case "jeu classé" "borderless" "borderless" "--always-game tone-game.exe"
    $results += Test-Case "outil en surcouche, rien de classé" "borderless" "overlay" ""
    $results += Test-Case "jeu classé dans une fenêtre normale" "normal" "borderless" "--always-game tone-game.exe"
    $results += Test-Case "jeu classé fermé pendant que l'outil est devant" "borderless" "borderless" "--always-game tone-game.exe" -CloseGame
    $results += Test-Case "jeu classé fermé, puis une autre fenêtre devant" "borderless" "borderless" "--always-game tone-game.exe" -CloseGame -LeaveTool
    $results += Test-Case "jeu classé fermé, puis relancé derrière l'outil" "borderless" "borderless" "--always-game tone-game.exe" -CloseGame -RelaunchGame
} catch {
    Write-Journal "ÉCHEC : $_"
    $results += $false
} finally {
    Remove-Item $gameExe, $toolExe, $otherExe -Force -ErrorAction SilentlyContinue
    if ($previous -ne 0) { [PalaClips.Windows]::SetForegroundWindow($previous) | Out-Null }
    Write-Journal "$(Get-Date -Format s) $($results.Where({ $_ }).Count) cas réussis sur $($results.Count), fenêtres de test fermées, clips supprimés, journal $journal"
}
exit $(if ($results -contains $false) { 1 } else { 0 })
