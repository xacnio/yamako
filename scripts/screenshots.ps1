# Takes screenshots of Yamako on an emulator, with sample data (demo mode).
#
#   ./scripts/screenshots.ps1              # build for x86_64, boot the emulator, shoot every page
#   ./scripts/screenshots.ps1 -NoBuild     # reuse the last APK
#   ./scripts/screenshots.ps1 -Pages home,tasks
#
# Output: web/screenshots/<page>.png, 540 px wide, used by the website and
# README. Needs the system image (Android CLI):
#   android sdk install system-images/android-35/google_apis/x86_64
param(
    [string[]]$Pages = @('home', 'tasks', 'job', 'settings', 'bundles', 'updates', 'signing', 'about'),
    [string]$Avd = 'yamako-shots',
    [string]$Out,
    [switch]$NoBuild,
    [switch]$Keep
)
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Out) { $Out = Join-Path $root 'web\screenshots' }
$Width = 540
if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
$sdk = $env:ANDROID_HOME
$emulator = Join-Path $sdk 'emulator\emulator.exe'
$adb = Join-Path $sdk 'platform-tools\adb.exe'
$avdmanager = Join-Path $sdk 'cmdline-tools\latest\bin\avdmanager.bat'
$image = 'system-images;android-35;google_apis;x86_64'
$pkg = 'dev.xacnio.yamako'

if (-not (Test-Path (Join-Path $sdk 'system-images\android-35\google_apis\x86_64'))) {
    throw "Missing $image. Install it: android sdk install system-images/android-35/google_apis/x86_64"
}

# A phone-sized AVD, made once.
if (-not ((& $emulator -list-avds) -contains $Avd)) {
    Write-Host "==> creating AVD $Avd"
    'no' | & $avdmanager create avd -n $Avd -k $image -d pixel_7 --force | Out-Null
    $config = Join-Path $env:USERPROFILE ".android\avd\$Avd.avd\config.ini"
    Add-Content $config "hw.keyboard=yes`nhw.gpu.enabled=yes`nhw.gpu.mode=host`nshowDeviceFrame=no"
}

if (-not $NoBuild) {
    & (Join-Path $PSScriptRoot 'build-android.ps1') -Abi x86_64
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}
$apk = Get-ChildItem (Join-Path $root 'android\app\build\outputs\apk\debug') -Filter *.apk | Select-Object -First 1
if (-not $apk) { throw 'No APK; run without -NoBuild' }

# Boot the emulator unless one is running.
$serial = (& $adb devices) | Select-String '^(emulator-\d+)\s+device' | ForEach-Object { $_.Matches[0].Groups[1].Value } | Select-Object -First 1
$started = $false
if (-not $serial) {
    Write-Host "==> booting $Avd"
    Start-Process $emulator -ArgumentList @('-avd', $Avd, '-no-snapshot-save', '-no-boot-anim', '-gpu', 'host', '-no-audio') -WindowStyle Minimized
    $started = $true
    $deadline = (Get-Date).AddMinutes(5)
    while (-not $serial) {
        if ((Get-Date) -gt $deadline) { throw 'The emulator did not start' }
        Start-Sleep 2
        $serial = (& $adb devices) | Select-String '^(emulator-\d+)\s+device' | ForEach-Object { $_.Matches[0].Groups[1].Value } | Select-Object -First 1
    }
    while ((& $adb -s $serial shell getprop sys.boot_completed 2>$null) -ne '1') {
        if ((Get-Date) -gt $deadline) { throw 'The emulator did not finish booting' }
        Start-Sleep 2
    }
}
function Invoke-Adb { & $adb -s $serial @args 2>$null }

# Clean status bar: full battery, fixed clock, no notifications.
function Set-StatusBar {
    Invoke-Adb shell settings put global sysui_demo_allowed 1
    foreach ($cmd in @(
            @('enter'),
            @('clock', '-e', 'hhmm', '1200'),
            @('battery', '-e', 'level', '100', '-e', 'plugged', 'false'),
            @('network', '-e', 'wifi', 'show', '-e', 'level', '4', '-e', 'mobile', 'hide'),
            @('notifications', '-e', 'visible', 'false'))) {
        Invoke-Adb shell am broadcast -a com.android.systemui.demo -e command @cmd | Out-Null
    }
}

Write-Host "==> installing $($apk.Name)"
Invoke-Adb install -r -g $apk.FullName | Out-Null
Invoke-Adb shell am force-stop $pkg
# Turn on demo mode.
Invoke-Adb shell run-as $pkg sh -c "'mkdir -p files && rm -rf files/demo && touch files/demo.on'"
Invoke-Adb shell am start -n "$pkg/.MainActivity" | Out-Null
$deadline = (Get-Date).AddSeconds(60)
while (-not ((Invoke-Adb shell dumpsys window) -match "mCurrentFocus=.*$pkg/")) {
    if ((Get-Date) -gt $deadline) { throw 'Yamako did not open' }
    Start-Sleep 1
}
Start-Sleep 8
Set-StatusBar

Add-Type -AssemblyName System.Drawing
function Resize-Shot([string]$path) {
    $src = [System.Drawing.Image]::FromFile($path)
    $h = [int]($src.Height * $Width / $src.Width)
    $dst = New-Object System.Drawing.Bitmap $Width, $h
    $g = [System.Drawing.Graphics]::FromImage($dst)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.DrawImage($src, 0, 0, $Width, $h)
    $g.Dispose(); $src.Dispose()
    $dst.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $dst.Dispose()
}

New-Item -ItemType Directory -Force $Out | Out-Null
foreach ($page in $Pages) {
    Invoke-Adb shell am start -a android.intent.action.VIEW -d "yamako://demo/$page" $pkg | Out-Null
    Start-Sleep 3
    $file = Join-Path $Out "$page.png"
    for ($try = 0; $try -lt 3; $try++) {
        Invoke-Adb shell screencap -p /sdcard/yamako-shot.png
        Invoke-Adb pull /sdcard/yamako-shot.png $file | Out-Null
        if ((Test-Path $file) -and (Get-Item $file).Length -gt 0) { break }
        Start-Sleep 1
    }
    Resize-Shot $file
    Write-Host "==> $file"
}
Invoke-Adb shell rm /sdcard/yamako-shot.png
Invoke-Adb shell run-as $pkg rm -f files/demo.on
Invoke-Adb shell am broadcast -a com.android.systemui.demo -e command exit | Out-Null

if ($started -and -not $Keep) {
    Invoke-Adb emu kill | Out-Null
}
