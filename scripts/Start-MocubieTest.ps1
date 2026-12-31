#requires -Version 7.0
# Launch a persistent profile for manual checks. Use Test-MocubieUI.ps1 for automation.
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_-]{0,63}\z')]
    [string] $ProfileName = 'default',
    [switch] $PrepareOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$target = Join-Path $project 'target'
$debug = Join-Path $target 'debug'
$source = Join-Path $debug 'mocubie.exe'
$testRoot = Join-Path $target 'mocubie-test'
$binary = Join-Path $testRoot 'MocubieTest.exe'
$libraries = Join-Path $testRoot 'libraries'
$library = Join-Path $libraries $ProfileName

function Assert-MocubieTestPath([string] $Path) {
    if ([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing a linked test path: $Path"
    }
}

if (-not [IO.File]::Exists($source)) {
    throw "Build the desktop executable first: $source"
}
foreach ($path in $project, $target, $debug, $source) {
    Assert-MocubieTestPath $path
}
if (Get-Process -Name MocubieTest -ErrorAction SilentlyContinue) {
    throw 'Close the existing MocubieTest window and exit its process before relaunching.'
}
foreach ($path in $testRoot, $libraries, $library) {
    [void] [IO.Directory]::CreateDirectory($path)
    Assert-MocubieTestPath $path
}
if ([IO.File]::Exists((Join-Path $library 'storage.json'))) {
    throw 'This test library has storage overrides. Choose a fresh -ProfileName.'
}
if ([IO.File]::Exists($binary)) {
    Assert-MocubieTestPath $binary
}

# Replace the dedicated copy only. Cargo can rebuild the original while testing.
$stage = Join-Path $testRoot ([IO.Path]::GetRandomFileName())
[IO.File]::Copy($source, $stage, $false)
try {
    # A headless build can share the output path. See tests/windows_entry.rs.
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($stage))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = [long] $reader.ReadUInt32() + 4 + 20 + 68
        if ($reader.ReadUInt16() -ne 2) {
            throw 'The current build is not the Windows GUI. Run cargo build --locked with default features first.'
        }
    } finally {
        $reader.Dispose()
    }
    [IO.File]::Move($stage, $binary, $true)
} finally {
    if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
}

$result = [ordered]@{ Executable = $binary; MocubieHome = $library }
if (-not $PrepareOnly) {
    $start = [Diagnostics.ProcessStartInfo]::new($binary)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $testRoot
    $start.Environment['MOCUBIE_HOME'] = $library
    $start.Environment['UV_OFFLINE'] = '1'
    $start.Environment['npm_config_offline'] = 'true'
    $process = [Diagnostics.Process]::Start($start)
    try {
        $result.ProcessId = $process.Id
    } finally {
        $process.Dispose()
    }
}
[pscustomobject] $result
