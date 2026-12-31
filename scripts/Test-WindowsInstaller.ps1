#requires -Version 7.0
# The default administrative image only extracts files. Use -Install on a clean test account.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+\z')] [string] $Tag,
    [switch] $Install
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$version = $Tag.Substring(1)
$work = Join-Path (Split-Path -Parent $PSScriptRoot) 'target/installer'
$msi = (Get-Item -LiteralPath "$work/Mocubie-$version-windows-x64.msi").FullName
$probe = (New-Item -ItemType Directory -Path "$work/test-$([guid]::NewGuid())").FullName
$installed = $false
$previousHome = $env:MOCUBIE_HOME

function Invoke-Msi([string] $Action, [string] $Extra = '') {
    $log = Join-Path $probe "$Action.log"
    $options = '/{0} "{1}" /qn /norestart /L*v "{2}" {3}' -f $Action, $msi, $log, $Extra
    $p = Start-Process msiexec.exe -ArgumentList $options -WindowStyle Hidden -PassThru -Wait
    if ($p.ExitCode) {
        Get-Content -LiteralPath $log -Tail 25 | Out-Host
        throw "msiexec /$Action failed with exit code $($p.ExitCode). See $log"
    }
}

function Test-UserPath([string] $Directory) {
    $entries = [Environment]::GetEnvironmentVariable('Path', 'User') -split ';'
    return ($entries | ForEach-Object { $_.TrimEnd('\') }) -contains $Directory.TrimEnd('\')
}

try {
    $env:MOCUBIE_HOME = Join-Path $probe 'test library'
    if ($Install) {
        $dir = Join-Path $env:LOCALAPPDATA 'Programs\Mocubie'
        $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Mocubie.lnk'
        $desktopShortcut = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Mocubie.lnk'
        if ((Test-Path $dir) -or (Test-Path $shortcut) -or (Test-Path $desktopShortcut) -or
            (Test-Path 'HKCU:\Software\Mocubie') -or
            (Test-UserPath "$dir\bin")) { throw 'Run -Install on a clean test account.' }
        Invoke-Msi i
        $installed = $true
        if (!(Test-UserPath "$dir\bin")) { throw 'User PATH entry missing.' }
        $shell = New-Object -ComObject WScript.Shell
        foreach ($link in $shortcut, $desktopShortcut) {
            if (!(Test-Path $link) -or $shell.CreateShortcut($link).TargetPath -ne "$dir\mocubie.exe") {
                throw "Shortcut missing or points to the wrong executable: $link"
            }
        }
    }
    else {
        Invoke-Msi a ('TARGETDIR="{0}"' -f $probe)
        $dir = Join-Path $probe 'Programs\Mocubie'
    }

    $cli = Join-Path $dir 'bin\mocubie.exe'
    foreach ($file in $cli, "$dir\mocubie.exe") {
        if ((Get-Item -LiteralPath $file).VersionInfo.ProductVersion -cne $version) {
            throw "Unexpected Windows product version on $file."
        }
    }
    $info = & $cli info --json | ConvertFrom-Json
    if ($LASTEXITCODE -or !$info.desktop -or $info.version -cne $version) {
        throw 'The console launcher did not reach the expected desktop host.'
    }
    $source = Join-Path $probe 'Example app'
    & $cli init $source --runtime nodejs --id org.example.check --json | Out-Host
    if ($LASTEXITCODE) { throw 'Failed to initialize a package at a path with spaces.' }
    & $cli validate $source --strict --json | Out-Host
    if ($LASTEXITCODE) { throw 'Failed to validate the generated package.' }
    Write-Host "Verified Mocubie $version in $dir"
}
finally {
    $env:MOCUBIE_HOME = $previousHome
    if ($installed) {
        Invoke-Msi x
        if ((Test-Path "$dir\mocubie.exe") -or (Test-Path "$dir\bin\mocubie.exe") -or
            (Test-Path $shortcut) -or (Test-Path $desktopShortcut) -or (Test-UserPath "$dir\bin")) {
            throw 'Uninstall left files, a shortcut or a user PATH entry.'
        }
    }
}
