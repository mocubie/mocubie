#requires -Version 7.0
# Drive the debug test host through GPUI Kit's stdin protocol.
[CmdletBinding(PositionalBinding = $false)]
param(
    [string] $Case = 'All',
    [ValidateSet('Light', 'Dark', 'Both')] [string] $Theme = 'Light',
    [ValidateRange(560, 4096)] [int] $Width = 930,
    [ValidateRange(440, 4096)] [int] $Height = 680,
    [switch] $Offline
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$suite = Join-Path $project 'tests/gui'
$output = Join-Path $project 'target/gui-tests'
$build = Join-Path $output 'build'
Push-Location -LiteralPath $project
try {
    $options = @('build', '--locked', '--bins', '--manifest-path', "$suite/Cargo.toml", '--target-dir', $build)
    if ($Offline) { $options += '--offline' }
    & cargo @options
    if ($LASTEXITCODE) { throw "GUI test build failed with code $LASTEXITCODE" }
    $runner = Join-Path $build 'debug/suite'
    if ($IsWindows) { $runner += '.exe' }
    $trace = [int]($VerbosePreference -eq 'Continue')
    & $runner $Case $Theme $Width $Height $trace
    if ($LASTEXITCODE) { throw "GUI tests failed with code $LASTEXITCODE" }
} finally {
    Pop-Location
}
