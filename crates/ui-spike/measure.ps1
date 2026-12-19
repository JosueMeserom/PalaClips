param(
    [int]$Seconds = 20,
    [int]$Settle = 8,
    [int]$Passes = 3,
    [int]$PlaySeconds = 70,
    [ValidateSet("window", "texture")][string]$Video = "window",
    [switch]$Smoke
)

$ErrorActionPreference = "Stop"
if ($Smoke) { $Seconds = 4; $Settle = 3; $Passes = 1; $PlaySeconds = 12 }
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root
$work = Join-Path $root "target\spike-sources"
$thumbnails = Join-Path $work "thumbnails"
$clip = Join-Path $work "clip-1440p60-hevc.mp4"
$journals = Join-Path $root "target\journals"
$stamp = Get-Date -Format "yyyy-MM-dd_HH-mm"
$journal = Join-Path $journals "ui-spike-$Video-$stamp.txt"
$output = Join-Path $journals "ui-spike-$Video-$stamp-output.txt"
$exe = Join-Path $root "target\release\palaclips-ui-spike-$Video.exe"
$ffmpeg = Join-Path $root "third_party\ffmpeg\bin\ffmpeg.exe"
$cores = [Environment]::ProcessorCount
New-Item -ItemType Directory -Force $thumbnails, $journals | Out-Null
function Write-Journal([string]$Line) { $Line | Tee-Object -FilePath $journal -Append | Write-Host }

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace Spike -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
[DllImport("user32.dll")] public static extern bool AttachThreadInput(uint from, uint to, bool attach);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, int[] area);
[DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);
'@

function Wait-Quietly([double]$Duration) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Duration) {
        [System.Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 100
    }
}

function Set-Foreground([IntPtr]$Window) {
    $mine = [Spike.Win]::GetCurrentThreadId()
    $owner = [uint32]0
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        if ([Spike.Win]::GetForegroundWindow() -eq $Window) { return }
        $other = [Spike.Win]::GetWindowThreadProcessId([Spike.Win]::GetForegroundWindow(), [ref]$owner)
        $attached = $other -ne 0 -and $other -ne $mine -and [Spike.Win]::AttachThreadInput($mine, $other, $true)
        [Spike.Win]::SetForegroundWindow($Window) | Out-Null
        if ($attached) { [Spike.Win]::AttachThreadInput($mine, $other, $false) | Out-Null }
        Wait-Quietly 0.3
    }
    throw "Windows ne donne pas le premier plan à la fenêtre voulue"
}

[Spike.Win]::SetProcessDPIAware() | Out-Null

function Save-Capture([string]$Name) {
    if (-not $Smoke) { return }
    $area = [int[]]::new(4)
    [Spike.Win]::GetWindowRect($script:window, $area) | Out-Null
    $picture = [System.Drawing.Bitmap]::new($area[2] - $area[0], $area[3] - $area[1])
    $canvas = [System.Drawing.Graphics]::FromImage($picture)
    $canvas.CopyFromScreen($area[0], $area[1], 0, 0, $picture.Size)
    $picture.Save((Join-Path $journals "ui-spike-$Video-$Name.png"))
    $canvas.Dispose(); $picture.Dispose()
}

function Wait-Window {
    $title = "PalaClips UI spike"
    $deadline = (Get-Date).AddSeconds(15)
    do { Wait-Quietly 0.2; $script:app.Refresh() } until ($script:app.HasExited -or $script:app.MainWindowTitle -eq $title -or (Get-Date) -gt $deadline)
    if ($script:app.HasExited -or $script:app.MainWindowTitle -ne $title) { throw "fenêtre du prototype introuvable" }
    $script:app.MainWindowHandle
}

function Send-Command([string]$Command) {
    $script:app.StandardInput.WriteLine($Command)
    $script:app.StandardInput.Flush()
}

function Get-Median([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    $sorted[[int][math]::Floor($sorted.Count / 2)]
}

function Measure-State([string]$Label, [IntPtr]$Foreground, [double]$Duration) {
    Set-Foreground $Foreground
    Wait-Quietly $Settle
    $script:app.Refresh()
    $cpu = $script:app.TotalProcessorTime.TotalSeconds
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $private = @(); $commit = @(); $gpu = @()
    do {
        Wait-Quietly 1
        $row = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($script:app.Id)"
        if (-not $row) { throw "$Label : le prototype s'est arrêté" }
        $private += $row.WorkingSetPrivate / 1e6
        $commit += $row.PrivateBytes / 1e6
        $engines = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Filter "Name LIKE 'pid[_]$($script:app.Id)[_]%'")
        $gpu += [double]($engines | Where-Object Name -like "*engtype_3D" | Measure-Object UtilizationPercentage -Sum).Sum
    } while ($clock.Elapsed.TotalSeconds -lt $Duration)
    $elapsed = $clock.Elapsed.TotalSeconds
    $script:app.Refresh()
    $used = 100 * ($script:app.TotalProcessorTime.TotalSeconds - $cpu) / $elapsed / $cores
    if ([Spike.Win]::GetForegroundWindow() -ne $Foreground) { throw "$Label : le premier plan a changé pendant la mesure" }
    Write-Journal ("{0,-36} {1,6:N1} Mo privés, {2,6:N1} engagés, CPU {3:N3} %, GPU 3D {4:N1} %" -f $Label, (Get-Median $private), (Get-Median $commit), $used, ($gpu | Measure-Object -Average).Average)
}

$app = $null
$parking = $null
$failure = $null
try {
    $battery = Get-CimInstance -Namespace root\wmi -ClassName BatteryStatus -ErrorAction SilentlyContinue
    if ($battery -and -not ($battery | Where-Object PowerOnline)) { throw "le PC est sur batterie" }
    if (-not (Test-Path (Join-Path $thumbnails "500.jpg"))) {
        & $ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=size=640x360:rate=10:duration=50" -q:v 4 (Join-Path $thumbnails "%03d.jpg")
        if ($LASTEXITCODE -ne 0) { throw "miniatures non créées" }
    }
    if (-not (Test-Path $clip)) {
        & $ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=size=2560x1440:rate=60:duration=90" -c:v hevc_nvenc -rc cbr -b:v 40M -g 120 -bf 0 -pix_fmt yuv420p $clip
        if ($LASTEXITCODE -ne 0) { throw "clip HEVC non créé" }
    }
    [Spike.Win]::SetThreadExecutionState([uint32]"0x80000003") | Out-Null
    Write-Journal "$(Get-Date -Format s) prototype Slint 1.19.1, vidéo par $Video, $Passes passe(s) de $Seconds s"
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.ArgumentList.Add($thumbnails)
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.Environment["SLINT_DESTROY_WINDOW_ON_HIDE"] = "1"
    $app = [Diagnostics.Process]::Start($start)
    $lines = $app.StandardOutput.ReadToEndAsync()
    $errors = $app.StandardError.ReadToEndAsync()
    $window = Wait-Window
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    $parking = [System.Windows.Forms.Form]@{ Text = "Mesure du prototype"; StartPosition = "Manual"; Width = 320; Height = 90; ShowInTaskbar = $false }
    $parking.Location = [System.Drawing.Point]::new($area.Right - 330, $area.Bottom - 100)
    $parking.Show()
    for ($pass = 1; $pass -le $Passes; $pass++) {
        foreach ($page in "state", "gallery") {
            Send-Command $page
            Measure-State "passe $pass, $page, avec focus" $window $Seconds
            Save-Capture $page
            Measure-State "passe $pass, $page, sans focus" $parking.Handle $Seconds
        }
    }
    Send-Command "scroll"
    Measure-State "galerie après 500 clips défilés" $window $Seconds
    Save-Capture "scrolled"
    Send-Command "play $clip"
    Measure-State "lecture 1440p60 HEVC, avec focus" $window ($PlaySeconds - $Settle)
    Save-Capture "lecture"
    Send-Command "stop"
    Measure-State "galerie après lecture" $window $Seconds
    Send-Command "close"
    Measure-State "fenêtre fermée" $parking.Handle $Seconds
    Send-Command "open"
    $window = Wait-Window
    Measure-State "fenêtre rouverte, galerie" $window $Seconds
    Save-Capture "rouverte"
    Send-Command "quit"
    if (-not $app.WaitForExit(10000)) { throw "le prototype ne se ferme pas" }
    $lines.Result, $errors.Result | Set-Content $output -Encoding utf8
    Write-Journal ($lines.Result + $errors.Result).Trim()
    if ($app.ExitCode -ne 0) { throw "code de sortie $($app.ExitCode)" }
}
catch { $failure = "$_ ($($_.InvocationInfo.ScriptLineNumber))" }
finally {
    if ($app -and -not $app.HasExited) { $app.Kill() }
    if ($parking) { $parking.Close() }
    [Spike.Win]::SetThreadExecutionState([uint32]"0x80000000") | Out-Null
    Write-Journal "$(Get-Date -Format s) $(if ($failure) { "ÉCHEC : $failure" } else { 'OK' })"
}
if ($failure) { exit 1 }
