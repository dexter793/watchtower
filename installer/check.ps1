# Installs the finished setup file, runs the installed app against simulated cameras and takes pictures.
$ErrorActionPreference = "Stop"
$root = (Get-Location).Path
New-Item -ItemType Directory -Force pictures | Out-Null
Start-Process -Wait "$root\dist\WatchTower-Setup.exe" "/VERYSILENT /SUPPRESSMSGBOXES"
$app = "$env:LOCALAPPDATA\Programs\WatchTower"
if (-not (Test-Path "$app\WatchTower.exe")) { throw "It did not install" }

gh release download $env:MEDIAMTX_VERSION -R bluenviron/mediamtx -p "mediamtx_*_windows_amd64.zip" -O mtx.zip
7z x -y mtx.zip -omtx | Out-Null
$env:UPDATE_FILE = "$root\dist\WatchTower-Setup.exe"
# Not the installed ffmpeg: an update closes every program that uses the installed files.
$rig = Start-Process -PassThru -NoNewWindow python "-u tests/rig/rig.py dist\WatchTower\ffmpeg.exe mtx\mediamtx.exe 8674" -RedirectStandardOutput rig.log
foreach ($i in 1..80) { if ((Test-Path rig.log) -and (Get-Content rig.log -Raw) -match "ready") { break }; Start-Sleep -Milliseconds 250 }
if ($rig.HasExited) { throw "The simulated cameras did not start" }

$env:WATCHTOWER_DATA = "$root\data"
New-Item -ItemType Directory -Force data | Out-Null
$secret = "raw:" + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes("t3st@p#ss"))
$names = "Front door", "Reception", "Car park", "Back office"
$cams = 1..4 | ForEach-Object { @{ id = $_; name = $names[$_ - 1]; host = "127.0.0.1"; user = "testcam"; secret = $secret; motion = ($_ -eq 1); record = $(if ($_ -eq 1) { "Always" } else { "Off" })
  main_url = "rtsp://127.0.0.1:8674/cam$_/unicast/c1/s0/live"; sub_url = "rtsp://127.0.0.1:8674/cam$_/unicast/c1/s1/live" } }
@{ cameras = $cams; storage = "$root\rec"; snapshots = "$root\snap" } | ConvertTo-Json -Depth 5 | Set-Content data\settings.json

foreach ($screen in "live", "camera", "recordings", "settings") {
  $env:WATCHTOWER_SHOT = "$root\pictures\$screen.png,$screen,12"
  $p = Start-Process -PassThru "$app\WatchTower.exe"
  foreach ($i in 1..60) { if ((Test-Path "pictures\$screen.png") -or $p.HasExited) { break }; Start-Sleep -Milliseconds 500 }
  if ($p.HasExited) { throw "WatchTower closed by itself on the $screen screen (code $($p.ExitCode))" }
  $kids = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) AND Name='ffmpeg.exe'"
  $p.Refresh()
  "{0}: app {1:N0} MB, {2} video processes {3:N0} MB" -f $screen, ($p.PrivateMemorySize64 / 1MB), @($kids).Count, (($kids | Measure-Object PrivatePageCount -Sum).Sum / 1MB) | Tee-Object -Append pictures\memory.txt
  Stop-Process -Force $p.Id
  Start-Sleep 1
  # Even after a forced close, no video process may stay behind.
  foreach ($k in $kids) { if (Get-Process -Id $k.ProcessId -ErrorAction SilentlyContinue) { throw "A video process outlived the app" } }
  if (-not (Test-Path "pictures\$screen.png")) { throw "No picture of the $screen screen" }
}
if (-not (Get-ChildItem rec -Recurse -Filter *.mkv | Where-Object Length -gt 100000)) { throw "Nothing was recorded" }

# A real update: the installed app finds, downloads and installs a new version, closes, and opens again.
$env:WATCHTOWER_UPDATES = "http://127.0.0.1:8675/updates"
$env:WATCHTOWER_SHOT = "$root\pictures\after-update.png,update,10"
$exe = "$app\WatchTower.exe"
$want = (Get-FileHash "$root\dist\WatchTower\WatchTower.exe").Hash
Add-Content -Path $exe -Value "old" -NoNewline   # make the installed one different
if ((Get-FileHash $exe).Hash -eq $want) { throw "The old version was not marked" }
New-Item -ItemType File data\update-once | Out-Null
$before = (Get-Content data\settings.json -Raw | ConvertFrom-Json).cameras.Count
$old = Start-Process -PassThru $exe
$t = Get-Date
do { Start-Sleep -Milliseconds 500; $new = Get-Process WatchTower -ErrorAction SilentlyContinue | Where-Object Id -ne $old.Id } until ($new -or ((Get-Date) - $t).TotalSeconds -gt 120)
if (-not $new) { throw "WatchTower did not open again after the update" }
if (-not $old.HasExited) { throw "The old WatchTower is still running" }
if ((Get-FileHash $exe).Hash -ne $want) { throw "The update did not replace WatchTower" }
foreach ($i in 1..60) { if (Test-Path pictures\after-update.png) { break }; Start-Sleep -Milliseconds 500 }
if (-not (Test-Path pictures\after-update.png)) { throw "No picture after the update" }
$after = (Get-Content data\settings.json -Raw | ConvertFrom-Json).cameras.Count
if ($after -ne $before) { throw "Cameras were lost in the update" }
"update: closed, replaced and reopened in {0:N0} s, {1} cameras kept" -f ((Get-Date) - $t).TotalSeconds, $after | Tee-Object -Append pictures\memory.txt
Stop-Process -Force $new.Id
Invoke-WebRequest http://127.0.0.1:8675/down -UseBasicParsing | Out-Null
Stop-Process -Force $rig.Id
