#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Tag,
    [string] $WixBin,
    [switch] $FetchWix
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$assets = Join-Path $root 'installer/windows'
$work = Join-Path $root 'target/installer'
$payload = Join-Path $work 'payload'
$target = 'x86_64-pc-windows-msvc'

function Invoke-BuildTool([string] $Tool) {
    & $Tool @args | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed with exit code $LASTEXITCODE" }
}

function Get-WixBin {
    if ($FetchWix) {
        if ($WixBin) { throw 'Choose either -FetchWix or -WixBin.' }
        $zip = Join-Path $work 'wix3141.zip'
        $bin = Join-Path $work 'wix3141'
        if (!(Test-Path -LiteralPath $zip)) {
            $url = 'https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip'
            Invoke-WebRequest -Uri $url -OutFile $zip
        }
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31') {
            throw "WiX archive verification failed. Check or remove $zip before retrying."
        }
        Expand-Archive -LiteralPath $zip -DestinationPath $bin -Force
        return $bin
    }
    if ($WixBin) { return (Resolve-Path -LiteralPath $WixBin).Path }
    if ($env:WIX) { return Join-Path $env:WIX 'bin' }
    throw 'Supply -WixBin with the WiX 3.14.1 bin folder or use -FetchWix.'
}

$oldFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
Push-Location $root
try {
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot read workspace metadata.' }
    $version = ($metadata.packages | Where-Object name -eq 'mocubie').version
    if ($version -cnotmatch '^([0-9]+)\.([0-9]+)\.([0-9]+)$' -or
        [int]$Matches[1] -gt 255 -or [int]$Matches[2] -gt 255 -or [int]$Matches[3] -gt 65535) {
        throw "Version $version must fit the MSI range 0.0.0 through 255.255.65535."
    }
    if ($PSBoundParameters.ContainsKey('Tag') -and $Tag -cne "v$version") {
        throw "Tag '$Tag' does not match the workspace version. Expected v$version."
    }

    New-Item -ItemType Directory -Path "$payload/bin" -Force | Out-Null
    $wix = Get-WixBin
    # The standalone console launcher uses rustc directly. Cargo embeds the
    # same icon and version in the desktop host through build.rs.
    $sdk = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
    $rc = Get-ChildItem "$sdk/bin/*/x64/rc.exe" | Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
        Select-Object -First 1
    if (!$rc) { throw 'Install the Windows SDK with the x64 resource compiler.' }

    $template = Get-Content -LiteralPath "$assets/Mocubie.rc" -Raw
    $template.Replace('@VERSION@', $version).Replace('@VERSION_TUPLE@', $version.Replace('.', ',') + ',0') |
        Set-Content -LiteralPath "$work/Mocubie.rc" -Encoding ascii
    $resource = Join-Path $work 'Mocubie.res'
    Invoke-BuildTool $rc.FullName /nologo /i $assets /fo $resource "$work/Mocubie.rc"

    # Keep the host's proc macros dynamic while statically linking the target CRT.
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
    Invoke-BuildTool cargo build --locked --release --target $target --target-dir "$root/target" --bin mocubie
    Copy-Item -LiteralPath "$root/target/$target/release/mocubie.exe" -Destination "$payload/mocubie.exe" -Force
    Invoke-BuildTool rustc --edition=2024 --target $target -O -C target-feature=+crt-static -C "link-arg=$resource" "$assets/cli.rs" -o "$payload/bin/mocubie.exe"

    $msi = Join-Path $work "Mocubie-$version-windows-x64.msi"
    Invoke-BuildTool "$wix/candle.exe" -nologo -arch x64 "-dVersion=$version" "-dPayload=$payload" "-dAssets=$assets" -out "$work/Mocubie.wixobj" "$assets/Mocubie.wxs"
    Invoke-BuildTool "$wix/light.exe" -nologo -ext "$wix/WixUIExtension.dll" -out $msi "$work/Mocubie.wixobj"
    Get-Item -LiteralPath $msi
}
finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $oldFlags
    Pop-Location
}
