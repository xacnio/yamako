# Builds the Yamako APK: Rust library (cargo-ndk) + Gradle.
#
#   ./scripts/build-android.ps1                 # release .so, debug-signed APK
#   ./scripts/build-android.ps1 -Release        # release APK (needs android/keystore.properties or YAMAKO_KEYSTORE* env)
#   ./scripts/build-android.ps1 -Install        # also adb install + launch
#   ./scripts/build-android.ps1 -DebugRust      # unoptimized Rust (huge .so; for debugging only)
#   ./scripts/build-android.ps1 -Abi x86_64     # for the emulator
param(
    [string]$Abi = 'arm64-v8a',
    [switch]$Release,
    [switch]$Install,
    [switch]$DebugRust
)
# Not 'Stop': Windows PowerShell turns native tools' stderr progress output into
# terminating errors. Failures are detected through $LASTEXITCODE instead.
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot

if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
if (-not $env:ANDROID_NDK_HOME) {
    $ndk = Get-ChildItem (Join-Path $env:ANDROID_HOME 'ndk') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ndk) { throw 'Android NDK not found; install it with the SDK manager.' }
    $env:ANDROID_NDK_HOME = $ndk.FullName
}
if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) { throw 'cargo-ndk missing: cargo install cargo-ndk' }

$jniLibs = Join-Path $root 'android\app\src\main\jniLibs'
$cargoArgs = @('ndk', '-t', $Abi, '-P', '26', '-o', $jniLibs, 'build', '-p', 'mp-app')
if (-not $DebugRust) { $cargoArgs += '--release' }

Push-Location $root
try {
    Write-Host "==> cargo $($cargoArgs -join ' ')"
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally { Pop-Location }

$local = Join-Path $root 'android\local.properties'
if (-not (Test-Path $local)) {
    "sdk.dir=$($env:ANDROID_HOME -replace '\\','/')" | Out-File -Encoding ascii $local
}

$task = if ($Release) { 'assembleRelease' } else { 'assembleDebug' }
Push-Location (Join-Path $root 'android')
try {
    Write-Host "==> gradlew $task"
    & .\gradlew.bat $task --console=plain "-Pyamako.abis=$Abi"
    if ($LASTEXITCODE -ne 0) { throw 'gradle build failed' }
} finally { Pop-Location }

$variant = if ($Release) { 'release' } else { 'debug' }
$apk = Get-ChildItem (Join-Path $root "android\app\build\outputs\apk\$variant") -Filter *.apk | Select-Object -First 1
Write-Host "==> $($apk.FullName) ($([math]::Round($apk.Length / 1MB, 1)) MB)"

if ($Install) {
    & adb install -r $apk.FullName
    & adb shell am start -n 'dev.xacnio.yamako/.MainActivity'
}
