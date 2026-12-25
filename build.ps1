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
        $msvcDirs = Get-ChildItem -Path "$vsRoot\*\*\VC\Tools\MSVC\*" -Directory -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending
        foreach ($dir in $msvcDirs) {
            $libFile = Join-Path $dir.FullName 'lib\x64\msvcrt.lib'
            $linkPath = Join-Path $dir.FullName 'bin\Hostx64\x64\link.exe'
            if ((Test-Path $libFile) -and (Test-Path $linkPath)) {
                $msvcDir = $dir.FullName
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

Write-Host '=== 2. Building C# WPF configurator (single-file release) ==='
New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
# Clean previous loose build files in dist/ while preserving profiles/
Get-ChildItem $DistDir -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

Push-Location $ConfigDir
try {
    dotnet publish -c Release -r win-x64 --no-self-contained -p:PublishSingleFile=true -p:DebugType=none -p:DebugSymbols=false -o $DistDir
    if ($LASTEXITCODE -ne 0) { throw 'C# publish failed' }
} finally {
    Pop-Location
}

Write-Host '=== 3. Packaging dist/ ==='
$RunnerBin = Join-Path $RunnerDir 'target\release\runner.exe'
Copy-Item $RunnerBin (Join-Path $DistDir 'runner.exe') -Force
New-Item -ItemType Directory -Path (Join-Path $DistDir 'profiles') -Force | Out-Null

Write-Host "Build complete! Ready-to-use files are in: $DistDir"
Get-ChildItem $DistDir | Select-Object Name, Length
