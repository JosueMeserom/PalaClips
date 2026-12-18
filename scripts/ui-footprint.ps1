param(
    [int]$Seconds = 30,
    [int]$Settle = 10,
    [int]$Clips = 500,
    [int]$Port = 9351,
    [double]$MaxBusyPercent = 10,
    [switch]$CheckOnly,
    [switch]$KeepSources
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$journalDir = Join-Path $root "target\journals"
New-Item -ItemType Directory -Force $journalDir | Out-Null
$stamp = Get-Date -Format "yyyy-MM-dd_HH-mm"
$journal = Join-Path $journalDir "ui-footprint-$stamp.txt"
$table = Join-Path $journalDir "ui-footprint-$stamp.md"
$sources = Join-Path $root "target\footprint-sources"
$config = Join-Path $root "target\test-config"
$ffmpeg = Join-Path $root "third_party\ffmpeg\bin\ffmpeg.exe"
$cdp = Join-Path $PSScriptRoot "cdp.mjs"
$cores = [Environment]::ProcessorCount
function Write-Journal([string]$Line) { $Line | Tee-Object -FilePath $journal -Append | Write-Host }

Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace Footprint -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
[DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr window);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
[DllImport("user32.dll")] public static extern bool AttachThreadInput(uint from, uint to, bool attach);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);
'@
[Footprint.Win]::SetProcessDPIAware() | Out-Null

function Page([string]$Expression) {
    $output = node $cdp $Port $Expression
    if ($LASTEXITCODE -ne 0) { throw "CDP : $output" }
    $output | ConvertFrom-Json
}

function Get-Tree([int]$ProcessId) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId
    $ids = [System.Collections.Generic.List[int]]::new()
    $ids.Add($ProcessId)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        $all | Where-Object { $_.ParentProcessId -eq $ids[$i] } | ForEach-Object { $ids.Add([int]$_.ProcessId) }
    }
    $ids
}

function Get-CpuSeconds([int[]]$Ids) {
    $times = @{}
    foreach ($id in $Ids) {
        $process = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($process) { $times[$id] = $process.TotalProcessorTime.TotalSeconds }
    }
    $times
}

function Get-Median([double[]]$Values) {
    if (-not $Values) { return 0 }
    $sorted = @($Values | Sort-Object)
    $sorted[[int][math]::Floor($sorted.Count / 2)]
}

function Get-RunningApp { Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in @('palaclips-app', 'PalaClips') } }

function Assert-QuietMachine {
    $battery = Get-CimInstance -Namespace root\wmi -ClassName BatteryStatus -ErrorAction SilentlyContinue
    if ($battery -and -not ($battery | Where-Object PowerOnline)) { throw "le PC est sur batterie : branche-le, la puissance réduite fausse les mesures" }
    Write-Journal "alimentation : $(if ($battery) { 'portable sur secteur' } else { 'PC fixe' })"
    $open = Get-Process | Where-Object MainWindowTitle | ForEach-Object ProcessName | Sort-Object -Unique
    Write-Journal "applis avec une fenêtre : $($open -join ', ')"
    $before = @{}
    Get-Process | ForEach-Object { $before[$_.Id] = $_.CPU }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds 5
    $elapsed = $clock.Elapsed.TotalSeconds
    $loads = Get-Process | Where-Object { $_.CPU -and $before.ContainsKey($_.Id) } | ForEach-Object {
        [pscustomobject]@{ Name = $_.ProcessName; Percent = 100 * ($_.CPU - $before[$_.Id]) / $elapsed / $cores }
    } | Sort-Object Percent -Descending
    $busy = ($loads | Measure-Object Percent -Sum).Sum
    Write-Journal ("CPU déjà utilisé : {0:N1} % ({1})" -f $busy, (($loads | Select-Object -First 5 | ForEach-Object { "{0} {1:N1}" -f $_.Name, $_.Percent }) -join ", "))
    if ($busy -gt $MaxBusyPercent) { throw "la machine est occupée ($([math]::Round($busy, 1)) % de CPU, plafond $MaxBusyPercent %) : ferme les applis qui travaillent" }
}

function New-Recording([string]$File, [string]$Video, [int]$Duration, [string]$Bitrate, [string[]]$Titles) {
    if (Test-Path $File) { return }
    $partial = [IO.Path]::ChangeExtension($File, ".partial.mp4")
    $inputs = @("-f", "lavfi", "-i", "$($Video):duration=$Duration")
    $maps = @("-map", "0:v")
    $metadata = @()
    for ($index = 0; $index -lt $Titles.Count; $index++) {
        $inputs += @("-f", "lavfi", "-i", "sine=frequency=$(220 + 110 * $index):beep_factor=4:duration=$($Duration):sample_rate=48000")
        $maps += @("-map", "$($index + 1):a")
        $metadata += @("-metadata:s:a:$index", "title=$($Titles[$index])", "-metadata:s:a:$index", "handler_name=$($Titles[$index])")
    }
    & $ffmpeg -hide_banner -loglevel error -y @inputs @maps -c:v h264_nvenc -rc cbr -b:v $Bitrate -g 120 -bf 0 `
        -c:a aac -b:a 192k -ac 2 @metadata -movflags +hybrid_fragmented $partial
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg n'a pas pu créer $File" }
    Move-Item $partial $File
}

function Get-ForegroundName {
    $owner = [uint32]0
    [Footprint.Win]::GetWindowThreadProcessId([Footprint.Win]::GetForegroundWindow(), [ref]$owner) | Out-Null
    (Get-Process -Id $owner -ErrorAction SilentlyContinue).ProcessName
}

function Set-Foreground([IntPtr]$Window) {
    $mine = [Footprint.Win]::GetCurrentThreadId()
    $owner = [uint32]0
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        $other = [Footprint.Win]::GetWindowThreadProcessId([Footprint.Win]::GetForegroundWindow(), [ref]$owner)
        $attached = $other -ne 0 -and $other -ne $mine -and [Footprint.Win]::AttachThreadInput($mine, $other, $true)
        [Footprint.Win]::BringWindowToTop($Window) | Out-Null
        [Footprint.Win]::SetForegroundWindow($Window) | Out-Null
        if ($attached) { [Footprint.Win]::AttachThreadInput($mine, $other, $false) | Out-Null }
        Wait-Quietly 0.3
        if ([Footprint.Win]::GetForegroundWindow() -eq $Window) { return }
    }
    throw "Windows garde le premier plan à $(Get-ForegroundName)"
}

function Wait-Quietly([double]$Duration) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Duration) {
        [System.Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 100
    }
}

function Assert-Focus([bool]$Focused, [string]$Label) {
    $actual = [Footprint.Win]::GetForegroundWindow() -eq $script:window
    if ($actual -ne $Focused) { throw "$Label : la fenêtre $(if ($actual) { 'a' } else { "n'a pas" }) le focus (premier plan : $(Get-ForegroundName)), mesure faussée" }
}

function Measure-State([string]$Label) {
    $ids = @(Get-Tree $script:app.Id)
    $start = Get-CpuSeconds $ids
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $private = @(); $commit = @(); $gpu = @(); $decode = @(); $encode = @(); $video = @()
    $idFilter = ($ids | ForEach-Object { "IDProcess=$_" }) -join " OR "
    $pidFilter = ($ids | ForEach-Object { "Name LIKE 'pid[_]$($_)[_]%'" }) -join " OR "
    do {
        Wait-Quietly 2
        $rows = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter $idFilter
        if ($rows.IDProcess -notcontains $script:app.Id) { throw "$Label : l'app s'est arrêtée pendant la mesure" }
        $private += ($rows | Measure-Object WorkingSetPrivate -Sum).Sum / 1e6
        $commit += ($rows | Measure-Object PrivateBytes -Sum).Sum / 1e6
        $engines = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Filter $pidFilter)
        $gpu += [double]($engines | Where-Object Name -like "*engtype_3D" | Measure-Object UtilizationPercentage -Sum).Sum
        $decode += [double]($engines | Where-Object Name -like "*engtype_VideoDecode" | Measure-Object UtilizationPercentage -Sum).Sum
        $encode += [double]($engines | Where-Object Name -like "*engtype_VideoEncode" | Measure-Object UtilizationPercentage -Sum).Sum
        $memory = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -Filter $pidFilter)
        $video += (($memory | Measure-Object DedicatedUsage -Sum).Sum + ($memory | Measure-Object SharedUsage -Sum).Sum) / 1e6
    } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    $elapsed = $clock.Elapsed.TotalSeconds
    $end = Get-CpuSeconds $ids
    $cpu = 0.0
    foreach ($id in $start.Keys) { if ($end.ContainsKey($id)) { $cpu += $end[$id] - $start[$id] } }
    $row = [pscustomobject]@{
        Label = $Label
        Processes = $ids.Count
        PrivateMb = Get-Median $private
        CommitMb = Get-Median $commit
        CpuPercent = 100 * $cpu / $elapsed / $cores
        Gpu3d = ($gpu | Measure-Object -Average).Average
        VideoDecode = ($decode | Measure-Object -Average).Average
        VideoEncode = ($encode | Measure-Object -Average).Average
        GpuMb = Get-Median $video
    }
    $script:rows += $row
    Write-Journal ("{0,-58} {1,2} processus, {2,7:N1} Mo privés ({3:N0} engagés), CPU {4:N2} %, GPU 3D {5:N1} %, VideoDecode {6:N1} %, VideoEncode {7:N1} %, mémoire GPU {8:N0} Mo" -f $Label, $row.Processes, $row.PrivateMb, $row.CommitMb, $row.CpuPercent, $row.Gpu3d, $row.VideoDecode, $row.VideoEncode, $row.GpuMb)
}

function Assert-Playing([string]$Label) {
    $video = Page "(() => { const video = document.querySelector('video'); return { paused: video.paused, ended: video.ended, error: video.error?.message ?? null, time: video.currentTime }; })()"
    if ($video.paused -or $video.ended -or $video.error -or $video.time -lt 0.9 * ($Settle + $Seconds)) {
        throw "$Label : la lecture ne tournait pas pendant toute la mesure ($($video | ConvertTo-Json -Compress))"
    }
}

function Measure-Focus([string]$Label, [switch]$Playing) {
    foreach ($focused in $true, $false) {
        $name = "$Label, $(if ($focused) { 'avec' } else { 'sans' }) focus"
        Set-Foreground $(if ($focused) { $script:window } else { $script:parking.Handle })
        if ($Playing) { Page $play | Out-Null }
        Wait-Quietly $Settle
        Assert-Focus $focused $name
        Measure-State $name
        Assert-Focus $focused $name
        if ($Playing) { Assert-Playing $name }
    }
}

function Open-Clip([string]$Name, [int]$Tracks) {
    $ready = Page "(async () => {
        const until = async (test, timeout) => { const end = performance.now() + timeout; while (!test()) { if (performance.now() > end) throw new Error('délai dépassé : ' + test); await new Promise((resolve) => setTimeout(resolve, 50)); } };
        if (!window.footprintAudios) {
            const Original = window.Audio;
            window.footprintAudios = [];
            window.Audio = function (...args) { const element = new Original(...args); element.muted = true; window.footprintAudios.push(element); return element; };
        }
        window.footprintAudios.length = 0;
        const start = performance.now();
        const card = () => document.querySelector('[data-clip`$=`"$Name`"]');
        await until(card, 30000);
        card().click();
        await until(() => document.querySelector('video')?.readyState >= 2, 60000);
        await until(() => window.footprintAudios.length >= $Tracks && window.footprintAudios.every((audio) => audio.readyState >= 2), 600000);
        return Math.round(performance.now() - start);
    })()"
    Write-Journal "lecteur ouvert sur $Name, $Tracks pistes prêtes en $ready ms"
}

$goTo = { param($Pattern) "(async () => { [...document.querySelectorAll('nav button')].find((button) => /$Pattern/.test(button.textContent)).click(); await new Promise((resolve) => setTimeout(resolve, 1500)); return true; })()" }
$play = "(async () => { const video = document.querySelector('video'); video.currentTime = 0; await video.play(); return true; })()"
$stop = "(() => { document.querySelector('video').pause(); return true; })()"
$back = "(async () => { [...document.querySelectorAll('button')].find((button) => /Retour|Back/.test(button.getAttribute('aria-label') ?? '')).click(); await new Promise((resolve) => setTimeout(resolve, 2000)); return true; })()"

function Measure-App([bool]$Armed) {
    $mode = if ($Armed) { "armé" } else { "désarmé" }
    $settings = @{ onboarded = $true; language = "fr"; engine = @{ replay = @{ arm_on_startup = $Armed; duration_secs = 30 } } } | ConvertTo-Json -Depth 5 -Compress
    $script:started = $true
    $script:app = & (Join-Path $PSScriptRoot "app-isolated.ps1") -Settings $settings -Clips $Clips -Link $short, $long -MainScreen `
        -Fixture @{ Seconds = 2; Size = "640x360"; VideoBitrate = "1M" } | Select-Object -Last 1
    $expected = $Clips + 2
    Page "(async () => { const end = performance.now() + 600000; for (;;) { const clips = await window.__TAURI_INTERNALS__.invoke('list_clips', { query: {} }); if (clips.length >= $expected && clips.every((clip) => clip.thumbnail)) return clips.length; if (performance.now() > end) throw new Error('index incomplet : ' + clips.length); await new Promise((resolve) => setTimeout(resolve, 1000)); } })()" | Out-Null
    $script:window = (Get-Process -Id $script:app.Id).MainWindowHandle
    if ($script:window -eq [IntPtr]::Zero) { throw "fenêtre de l'app introuvable" }
    if ($Armed) {
        $deadline = (Get-Date).AddSeconds(90)
        do {
            Wait-Quietly 1
            $state = Page "window.__TAURI_INTERNALS__.invoke('get_state')"
            if ((Get-Date) -gt $deadline) { throw "le tampon du replay ne s'est pas rempli" }
        } until ($state.capture -and $state.buffered_secs -ge 29)
        Write-Journal ("replay armé : {0}x{1} à {2} i/s, tampon {3:N1} Mo, {4} pistes" -f $state.capture.width, $state.capture.height, $state.capture.fps, ($state.buffer_bytes / 1e6), @($state.tracks).Count)
    }
    Measure-Focus "Replay $mode, État"
    Page (& $goTo "Galerie") | Out-Null
    Measure-Focus "Replay $mode, Galerie ($expected clips)"
    Open-Clip (Split-Path $short -Leaf) 3
    Measure-Focus "Replay $mode, lecture 1440p60" -Playing
    Page $stop | Out-Null
    Page $back | Out-Null
    Open-Clip (Split-Path $long -Leaf) 6
    Measure-Focus "Replay $mode, lecture 1 h, 6 pistes" -Playing
    Page $stop | Out-Null
    [Footprint.Win]::PostMessage($script:window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    $deadline = (Get-Date).AddSeconds(20)
    while (@(Get-Tree $script:app.Id).Count -gt 1 -and (Get-Date) -lt $deadline) { Wait-Quietly 0.5 }
    if (@(Get-Tree $script:app.Id).Count -gt 1) { throw "WebView2 tourne encore 20 s après la fermeture de la fenêtre" }
    Wait-Quietly $Settle
    Measure-State "Replay $mode, fenêtre fermée"
}

function Stop-TestApp {
    if ($script:app) { taskkill /F /T /PID $script:app.Id 2>&1 | Out-Null }
    $script:app = $null
    Start-Sleep -Seconds 2
}

$app = $null
$parking = $null
$sound = $null
$rows = @()
$failure = $null
$prepared = $false
$started = $false
try {
    $running = Get-RunningApp
    if ($running) { throw "PalaClips tourne déjà ($(($running | ForEach-Object Path) -join ', ')) : ferme-le d'abord" }
    $exe = Join-Path $root "target\release\palaclips-app.exe"
    if (-not (Test-Path $exe)) { throw "compile d'abord : npx tauri build --no-bundle (dans app)" }
    $cpuName = (Get-CimInstance Win32_Processor).Name.Trim()
    $gpuNames = (Get-CimInstance Win32_VideoController | ForEach-Object Name) -join " + "
    Write-Journal "$(Get-Date -Format s) ui-footprint : app $((Get-Item $exe).VersionInfo.FileVersion) en release, $cpuName ($cores cœurs logiques), $gpuNames"
    Assert-QuietMachine
    if ($CheckOnly) { return }
    if ((Get-PSDrive (Split-Path -Qualifier $root).TrimEnd(':')).Free -lt 12GB) { throw "moins de 12 Go libres" }
    [Footprint.Win]::SetThreadExecutionState([uint32]"0x80000003") | Out-Null

    $prepared = $true
    $shortSeconds = [math]::Max(90, $Seconds + $Settle + 30)
    $shortDir = Join-Path $sources "$($shortSeconds)s"
    New-Item -ItemType Directory -Force $shortDir | Out-Null
    $short = Join-Path $shortDir "Fortnite_2026-01-01_00-00-00_replay.mp4"
    $long = Join-Path $sources "Valorant_2026-01-01_01-00-00.mp4"
    New-Recording $short "testsrc2=size=2560x1440:rate=60" $shortSeconds "40M" @("Mix complet", "Micro", "Discord")
    New-Recording $long "testsrc2=size=1280x720:rate=30" 3600 "9M" @("Mix complet", "Micro", "Fortnite", "Discord", "Spotify", "Chrome")
    $tone = Join-Path $sources "tone.wav"
    & $ffmpeg -hide_banner -loglevel error -y -f lavfi -i "sine=frequency=220:duration=10:sample_rate=48000" -af "volume=0.08,tremolo=f=2:d=0.9" $tone
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg n'a pas pu créer $tone" }

    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    $parking = [System.Windows.Forms.Form]@{ Text = "Mesure PalaClips en cours"; StartPosition = "Manual"; Width = 320; Height = 90; ShowInTaskbar = $false }
    $parking.Location = [System.Drawing.Point]::new($screen.Right - 330, $screen.Bottom - 100)
    $parking.Show()
    $sound = [System.Media.SoundPlayer]::new($tone)
    $sound.PlayLooping()
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$Port"

    foreach ($armed in $false, $true) {
        Measure-App $armed
        Stop-TestApp
    }
}
catch {
    $failure = "$_ ($($_.InvocationInfo.ScriptLineNumber))"
}
finally {
    Stop-TestApp
    if ($sound) { $sound.Stop(); $sound.Dispose() }
    if ($parking) { $parking.Close() }
    [Footprint.Win]::SetThreadExecutionState([uint32]"0x80000000") | Out-Null
    Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, Env:PALACLIPS_CONFIG_DIR, Env:PALACLIPS_TEST_WINDOW -ErrorAction SilentlyContinue
    $temporary = @()
    if ($started -and -not (Get-RunningApp)) { $temporary += $config, (Join-Path $root "target\gallery-fixture-sources") }
    if ($prepared -and -not $KeepSources) { $temporary += $sources }
    foreach ($folder in $temporary) { Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue }
    $left = @(@($config, $sources) | Where-Object { Test-Path $_ })
    if ($rows) {
        @("| Situation | Processus | Mémoire privée (Mo) | Mémoire engagée (Mo) | CPU (% machine) | GPU 3D (%) | VideoDecode (%) | VideoEncode (%) | Mémoire GPU (Mo) |", "|---|---|---|---|---|---|---|---|---|") +
            ($rows | ForEach-Object { "| {0} | {1} | {2:N1} | {3:N0} | {4:N2} | {5:N1} | {6:N1} | {7:N1} | {8:N0} |" -f $_.Label, $_.Processes, $_.PrivateMb, $_.CommitMb, $_.CpuPercent, $_.Gpu3d, $_.VideoDecode, $_.VideoEncode, $_.GpuMb }) |
            Set-Content $table -Encoding utf8
    }
    Write-Journal "$(Get-Date -Format s) $(if ($failure) { "ÉCHEC : $failure" } else { 'OK' }) ; $(if ($left) { "encore sur le disque : $($left -join ', ')" } else { 'aucun fichier de test restant' })"
    Write-Host "journal : $journal"
}
if ($failure) { exit 1 }
