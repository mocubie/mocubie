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
$cases = @(Get-ChildItem -LiteralPath "$suite/cases" -Filter '*.psd1' -File |
    Where-Object { $Case -eq 'All' -or $_.BaseName -eq $Case } | Sort-Object Name)
if (!$cases.Count) { throw "No GUI case '$Case' in $suite/cases" }

function Invoke-GpuiStep($Process, $Step, [string] $Directory) {
    # Windows with custom title bars can report an empty native title.
    if ($Step -is [hashtable] -and $Step.ContainsKey('TargetWindow')) {
        $number = [int]$Step.TargetWindow
        for ($i = 0; $i -lt 30; $i++) {
            $windows = @(Invoke-GpuiStep $Process 'windows' $Directory)
            if ($windows.Count -ge $number) { break }
            Invoke-GpuiStep $Process 'wait 100' $Directory
        }
        if ($number -lt 1 -or $windows.Count -lt $number) { throw "No GPUI window $number" }
        $Step = "target $($windows[$number - 1].id)"
    }
    $command = if ($Step -is [hashtable]) { "find $($Step.Find)" } else { $Step }
    if ([string]::IsNullOrWhiteSpace($command) -or $command -match '[\r\n]') {
        throw 'Each step must be one GPUI command'
    }
    Write-Verbose $command
    $Process.StandardInput.WriteLine($command)
    $read = $Process.StandardOutput.ReadLineAsync()
    if (!$read.Wait(30000)) { throw "GPUI timed out on '$command'" }
    $line = $read.GetAwaiter().GetResult()
    if (!$line) { throw "GPUI closed the connection on '$command'" }
    $reply = ConvertFrom-Json -InputObject $line -AsHashtable
    @{ command = $command; reply = $reply } | ConvertTo-Json -Compress -Depth 16 |
        Add-Content -LiteralPath "$Directory/driver.jsonl" -Encoding utf8NoBOM
    $failure = $null
    if (!$reply.ok) {
        $failure = "GPUI failed on '$command' - $($reply.error)"
    } elseif ($command.StartsWith('find ')) {
        $expected = if ($Step -is [hashtable]) { $Step['Count'] } else { 1 }
        $visible = @($reply.elements | Where-Object { $_.visible })
        if ($visible.Count -ne $expected) {
            $failure = "'$command' expected $expected visible match(es), got $($visible.Count)"
        } elseif ($Step -is [hashtable] -and $Step.ContainsKey('Value') -and
            ($visible.Count -ne 1 -or $visible[0].value -cne $Step.Value)) {
            $failure = "'$command' expected one control with value '$($Step.Value)'"
        } elseif ($Step -is [hashtable] -and $Step.ContainsKey('LabelPattern') -and
            ($visible.Count -ne 1 -or $visible[0].label -cnotmatch $Step.LabelPattern)) {
            $failure = "'$command' expected one label matching '$($Step.LabelPattern)'"
        }
    }
    if ($failure) {
        if (!$command.StartsWith('screenshot ')) {
            try { Invoke-GpuiStep $Process 'screenshot failure.png' $Directory }
            catch { Write-Warning "Could not capture the failure frame. $_" }
        }
        throw $failure
    }
    if ($command -eq 'windows') { return $reply.windows }
    if ($command.StartsWith('screenshot ')) {
        $png = Get-Item -LiteralPath (Join-Path $Directory $reply.path)
        if (!$png.Length -or $reply.width -lt 1 -or $reply.height -lt 1) {
            throw "Empty GPUI screenshot '$($png.FullName)'"
        }
    }
}

function Invoke-MocubieGuiCase([IO.FileInfo] $File, [string] $Mode) {
    $test = Import-PowerShellDataFile -LiteralPath $File.FullName
    if (!$test.Steps.Count) { throw "Empty GUI case '$($File.BaseName)'" }
    $name = "$($File.BaseName)-$Mode"
    $directory = (New-Item -ItemType Directory -Path "$run/$name").FullName
    $start = [Diagnostics.ProcessStartInfo]::new($binary)
    $start.WorkingDirectory = $directory
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardOutputEncoding = [Text.Encoding]::UTF8
    $start.Environment['MOCUBIE_HOME'] = Join-Path $directory 'home'
    $start.Environment['GPUI_KIT_DRIVER'] = 'stdin'
    $start.Environment['GPUI_KIT_DRIVER_SIZE'] = "${Width}x${Height}"
    $start.Environment['UV_OFFLINE'] = '1'
    $start.Environment['UV_PYTHON_DOWNLOADS'] = 'never'
    $start.Environment['npm_config_offline'] = 'true'
    $start.ArgumentList.Add($Mode.ToLowerInvariant())
    if ($test['SamplePackage']) { $start.ArgumentList.Add('--sample-package') }
    if ($test['SampleHistory']) { $start.ArgumentList.Add('--sample-history') }
    if ($test['SampleInputs']) { $start.ArgumentList.Add('--sample-inputs') }
    if ($test.ContainsKey('Fixture')) {
        $start.ArgumentList.Add((Get-Item -LiteralPath "$suite/fixtures/$($test.Fixture)").FullName)
        if ($test.ContainsKey('App')) { $start.ArgumentList.Add($test.App) }
    }

    Write-Host "Running $name"
    $child = [Diagnostics.Process]::Start($start)
    try {
        foreach ($step in $test.Steps) {
            Invoke-GpuiStep $child $step $directory
        }
        # End of input tells GPUI to shut down the test application.
        $child.StandardInput.Close()
        if (!$child.WaitForExit(10000)) { throw "$name did not exit" }
        if ($child.ExitCode) { throw "$name exited with code $($child.ExitCode)" }
    } finally {
        if (!$child.HasExited) {
            $child.StandardInput.Close()
            if (!$child.WaitForExit(3000)) { $child.Kill() }
        }
        $child.Dispose()
    }
    Write-Host "Passed $name"
}

Push-Location -LiteralPath $project
try {
    $options = @('build', '--locked', '--manifest-path', "$suite/Cargo.toml", '--target-dir', $build)
    if ($Offline) { $options += '--offline' }
    & cargo @options
    if ($LASTEXITCODE) { throw "GUI test build failed with code $LASTEXITCODE" }
    $binary = Join-Path $build 'debug/mocubie-gui-test'
    if ($IsWindows) { $binary += '.exe' }
    $run = (New-Item -ItemType Directory -Path "$output/run-$([guid]::NewGuid())").FullName
    Write-Host "GUI artifacts in $run"
    $modes = if ($Theme -eq 'Both') { 'Light', 'Dark' } else { $Theme }
    foreach ($file in $cases) {
        foreach ($mode in $modes) { Invoke-MocubieGuiCase $file $mode }
    }
} finally {
    Pop-Location
}
