$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$RunnerDir = Join-Path $Root 'runner'
$ConfigDir = Join-Path $Root 'configurator'
$DistDir = Join-Path $Root 'dist'

function Initialize-MsvcEnv {
    if (Get-Command link.exe -ErrorAction SilentlyContinue) {
        return
    }

    $vsRoots = @(
        'C:\Program Files\Microsoft Visual Studio',
        'C:\Program Files (x86)\Microsoft Visual Studio'
    )

    $msvcDir = $null
    foreach ($vsRoot in $vsRoots) {
        if (-not (Test-Path $vsRoot)) { continue }
        $candidates = Get-ChildItem $vsRoot -Recurse -Filter 'msvcrt.lib' -Depth 7 -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -like '*\lib\x64\msvcrt.lib' } |
            Sort-Object FullName -Descending
        foreach ($cand in $candidates) {
            $verRoot = Split-Path (Split-Path (Split-Path $cand.FullName -Parent) -Parent) -Parent
            $linkPath = Join-Path $verRoot 'bin\Hostx64\x64\link.exe'
            if (Test-Path $linkPath) {
                $msvcDir = $verRoot
                break
            }
        }
        if ($msvcDir) { break }
    }

    $sdkRoot = 'C:\Program Files (x86)\Windows Kits\10\Lib'
    $sdkVerDir = $null
    if (Test-Path $sdkRoot) {
        $sdkVerDir = Get-ChildItem $sdkRoot -Directory |
            Where-Object { Test-Path (Join-Path $_.FullName 'um\x64\kernel32.lib') } |
            Sort-Object Name -Descending |
            Select-Object -First 1 -ExpandProperty FullName
    }

    if ($msvcDir -and $sdkVerDir) {
        $env:PATH = "$msvcDir\bin\Hostx64\x64;$env:PATH"
        $env:LIB = "$msvcDir\lib\x64;$sdkVerDir\ucrt\x64;$sdkVerDir\um\x64"
        Write-Host "[MSVC] Using $msvcDir + $sdkVerDir"
    }
}

Write-Host '=== 1. Building Rust hidden runner (release) ==='
Initialize-MsvcEnv
Push-Location $RunnerDir
try {
    cargo test
    if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed' }
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'Rust release build failed' }
} finally {
    Pop-Location
}

Write-Host '=== 2. Building C# WPF configurator (release) ==='
Push-Location $ConfigDir
try {
    $env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
    $env:DOTNET_NOLOGO = '1'
    $nugetCfg = Join-Path $env:APPDATA 'NuGet\NuGet.Config'
    $tmpDotnet = $null
    try {
        if (Test-Path $nugetCfg) { [void](Get-Content $nugetCfg -TotalCount 1 -ErrorAction Stop) }
    } catch {
        $tmpDotnet = Join-Path $Root '.build_tmp'
        New-Item -ItemType Directory -Path $tmpDotnet -Force | Out-Null
        $env:APPDATA = $tmpDotnet
        $env:NUGET_PACKAGES = Join-Path $tmpDotnet 'pkgs'
        $env:DOTNET_CLI_HOME = $tmpDotnet
    }
    try {
        dotnet publish -c Release -o $DistDir --no-self-contained -p:RestoreConfigFile=nuget.config
        if ($LASTEXITCODE -ne 0) { throw 'C# publish failed' }
    } finally {
        if ($tmpDotnet -and (Test-Path $tmpDotnet)) {
            Remove-Item $tmpDotnet -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} finally {
    Pop-Location
}

Write-Host '=== 3. Packaging dist/ ==='
$RunnerBin = Join-Path $RunnerDir 'target\release\runner.exe'
Copy-Item $RunnerBin (Join-Path $DistDir 'runner.exe') -Force
New-Item -ItemType Directory -Path (Join-Path $DistDir 'profiles') -Force | Out-Null

Write-Host "Build complete! Ready-to-use files are in: $DistDir"
Get-ChildItem $DistDir | Select-Object Name, Length
