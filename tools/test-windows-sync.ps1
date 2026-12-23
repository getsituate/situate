param(
    [Parameter(Mandatory)]
    [ValidateSet('setup', 'ongoing', 'reconnect')]
    [string]$Journey,
    [Parameter(Mandatory)]
    [ValidatePattern('^[0-9a-f]{40}$')]
    [string]$Revision
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (-not $IsWindows -or $PSVersionTable.PSVersion -lt [version]'7.4') { throw 'Use PowerShell 7.4 or newer on Windows.' }
Set-Location (Split-Path $PSScriptRoot)
function Assert-TestDesktop {
    pwsh -NoProfile -NonInteractive -File ./tools/windows-vm-smoke.ps1 -DesktopOnly
    if (Get-Process -Name situate-client -ErrorAction SilentlyContinue) { throw 'Use a dedicated desktop without a running client.' }
}
Assert-TestDesktop
$source = git rev-parse HEAD
if ((git status --porcelain) -or $source -cne $Revision) { throw 'Expected a clean checkout of the service revision.' }
$handoff = [Console]::In.ReadLine()
if (-not $handoff -or $handoff.Length -gt 8192) { throw 'Missing disposable service configuration.' }
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Architecture
if ($cpu -eq 12) { $target = 'aarch64-pc-windows-msvc'; $machine = 0xaa64 }
elseif ($cpu -eq 9) { $target = 'x86_64-pc-windows-msvc'; $machine = 0x8664 }
else { throw 'Expected an ARM64 or x64 processor.' }
$pin = Select-String -LiteralPath client/rust-toolchain.toml -Pattern '^channel\s*=\s*"(\d+\.\d+\.\d+)"$'
if (@($pin).Count -ne 1) { throw 'Missing Rust pin.' }
$env:RUSTUP_TOOLCHAIN = "$($pin.Matches[0].Groups[1].Value)-$target"
if ((rustc -vV) -notcontains "host: $target") { throw 'Install the pinned native MSVC toolchain.' }
Get-ChildItem Env: | Where-Object Name -Match '^(SITUATE_|TAURI_|WEBVIEW2_|VITE_|CARGO_TARGET_)' | Remove-Item
$owner = [guid]::NewGuid().ToString()
# Leave space for libgit2's pack locks in the staged restore. Both markers keep the full UUID.
$run = Join-Path $env:USERPROFILE ('.sync-' + $owner.Substring(0, 18))
New-Item -ItemType Directory -Path $run | Out-Null
$root = Join-Path $run 'data'
$install = Join-Path $run 'client'
$exe = Join-Path $install 'situate-client.exe'
$uninstaller = Join-Path $install 'uninstall.exe'
$env:CARGO_TARGET_DIR = Join-Path $run 'target'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:VITE_NATIVE_SMOKE = '1'
$installed = $false
$credentialsCleared = $true
function Invoke-Setup([string]$File, [string]$Arguments) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru
    if (-not $process.WaitForExit(120000) -or $process.ExitCode -ne 0) { throw 'Windows setup did not finish successfully.' }
}
try {
    $acl = Get-Acl -LiteralPath $run
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $acl.SetSecurityDescriptorSddlForm("D:P(A;OICI;FA;;;$sid)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", [Security.AccessControl.AccessControlSections]::Access)
    Set-Acl -LiteralPath $run -AclObject $acl
    New-Item -ItemType Directory -Path $root | Out-Null
    [IO.File]::WriteAllText((Join-Path $root '.smoke-owner'), $owner)
    $cleanup = New-Item -ItemType Directory -Path (Join-Path $root 'cleanup')
    [IO.File]::WriteAllText((Join-Path $cleanup.FullName '.smoke-owner'), $owner)
    $release = volta run node client/scripts/local-sync-release-inputs.mjs | ConvertFrom-Json
    $env:SITUATE_RELEASE_VERSION = $release.SITUATE_RELEASE_VERSION
    $env:SITUATE_RELEASE_HISTORY_FILE = Join-Path $run 'sync-test-release-history.json'
    New-Item -ItemType File -Path $env:SITUATE_RELEASE_HISTORY_FILE -Value $release.history | Out-Null
    $env:SITUATE_RELEASE_HISTORY_SHA256 = $release.SITUATE_RELEASE_HISTORY_SHA256
    $env:SITUATE_MIGRATION_MINIMUM_VERSIONS = $release.SITUATE_MIGRATION_MINIMUM_VERSIONS
    $config = Join-Path $run 'smoke.json'
    @{
        productName = "Situate Sync Test $owner"
        version = $env:SITUATE_RELEASE_VERSION
        app = @{ appDirectoriesOverride = $root }
        build = @{ beforeBuildCommand = '' }
        bundle = @{ windows = @{ nsis = @{ installMode = 'currentUser' }; webviewInstallMode = @{ type = 'skip' } } }
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $config -Encoding utf8NoBOM
    volta run node tools/test-windows.mjs frontend
    Push-Location client/app
    try {
        volta run node ../node_modules/@tauri-apps/cli/tauri.js build --ci --debug --target $target --bundles nsis --features native-smoke --config src-tauri/tests/smoke.conf.json --config $config --no-sign -- --locked
    } finally { Pop-Location }
    $output = Join-Path $env:CARGO_TARGET_DIR "$target/debug"
    $packages = @(Get-ChildItem -LiteralPath (Join-Path $output 'bundle/nsis') -File -Filter '*.exe')
    if ($packages.Count -ne 1 -or (git rev-parse HEAD) -cne $source -or (git status --porcelain)) { throw 'Expected a single installer from the original checkout.' }
    Assert-TestDesktop
    Invoke-Setup $packages[0].FullName "/S /D=$install"
    $installed = $true
    if ((Get-FileHash $exe).Hash -cne (Get-FileHash (Join-Path $output 'situate-client.exe')).Hash) { throw 'Installed executable mismatch.' }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($exe))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) { throw 'Installed client architecture mismatch.' }
    } finally { $reader.Dispose() }
    $env:SITUATE_SMOKE_OWNER = $owner
    $env:SITUATE_SMOKE_ROOT = $root
    $credentialsCleared = $false
    try {
        $handoff | volta run node client/scripts/native-smoke-sync-windows.mjs $Journey
    } finally {
        $env:SITUATE_SMOKE_ROOT = $cleanup.FullName
        if ((& $exe '--sync-workspace-smoke=cleanup') -notcontains 'SITUATE_SYNC_CREDENTIALS_CLEARED') { throw 'Could not verify test credential cleanup.' }
        $credentialsCleared = $true
    }
} finally {
    if (-not $credentialsCleared) { throw 'Retained test installation: credential cleanup failed.' }
    if ($installed) {
        Invoke-Setup $uninstaller '/S'
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while ((Test-Path -LiteralPath $install) -and $timer.Elapsed.TotalSeconds -lt 15) {
            Start-Sleep -Milliseconds 250
        }
    }
    if (Test-Path -LiteralPath $install) { throw 'Check the retained test installation before removing the run directory.' }
    Remove-Item -LiteralPath $run -Recurse -Force
}
