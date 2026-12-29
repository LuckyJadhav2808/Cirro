param(
    [ValidateSet("desktop", "android")]
    [string]$Mode = "desktop"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$CoreDir = Join-Path $Root "core"

if ($Mode -eq "desktop") {
    Write-Host "Building stowage-core (release) for host platform..."
    Push-Location $CoreDir
    try {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally {
        Pop-Location
    }
    Write-Host "Done. Library output is in $(Join-Path $CoreDir 'target\release')"
    exit 0
}

if (-not $env:ANDROID_NDK_HOME) {
    Write-Error "ANDROID_NDK_HOME must be set to your Android NDK path."
    exit 1
}

$Toolchain = Join-Path $env:ANDROID_NDK_HOME "toolchains\llvm\prebuilt\windows-x86_64\bin"
if (-not (Test-Path $Toolchain)) {
    Write-Error "NDK LLVM toolchain not found at $Toolchain"
    exit 1
}

$Api = if ($env:ANDROID_API_LEVEL) { $env:ANDROID_API_LEVEL } else { "24" }
$JniDir = Join-Path $Root "flutter_app\android\app\src\main\jniLibs"
$Targets = @(
    @{ Triple = "aarch64-linux-android"; Abi = "arm64-v8a"; EnvPrefix = "AARCH64_LINUX_ANDROID"; CcPrefix = "aarch64_linux_android" },
    @{ Triple = "x86_64-linux-android";  Abi = "x86_64";    EnvPrefix = "X86_64_LINUX_ANDROID";  CcPrefix = "x86_64_linux_android" }
)

rustup target add aarch64-linux-android x86_64-linux-android
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Push-Location $CoreDir
try {
    foreach ($t in $Targets) {
        $AbiDir = Join-Path $JniDir $t.Abi
        New-Item -ItemType Directory -Force -Path $AbiDir | Out-Null
        $Clang = Join-Path $Toolchain "$($t.Triple)$Api-clang.cmd"
        $Ar = Join-Path $Toolchain "llvm-ar.exe"

        Set-Item -Path "Env:CC_$($t.CcPrefix)" -Value $Clang
        Set-Item -Path "Env:AR_$($t.CcPrefix)" -Value $Ar
        Set-Item -Path "Env:CARGO_TARGET_$($t.EnvPrefix)_LINKER" -Value $Clang
        Set-Item -Path "Env:CARGO_TARGET_$($t.EnvPrefix)_RUSTFLAGS" -Value "-C link-arg=-Wl,-z,max-page-size=16384"

        Write-Host "Building stowage-core for $($t.Abi) (API $Api)..."
        cargo build --release --locked --lib --target $t.Triple
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        Copy-Item -Force (Join-Path $CoreDir "target\$($t.Triple)\release\libstowage_core.so") $AbiDir
    }
} finally {
    Pop-Location
}

Write-Host "Done. Android libraries copied to $JniDir"
