# SPDX-License-Identifier: Apache-2.0

[CmdletBinding()]
param(
    [switch] $SmokeTest
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Build the DBAver installer using PowerShell 7 on Windows.' }
if ($SmokeTest -and ($env:GITHUB_ACTIONS -ne 'true' -or -not $env:RUNNER_TEMP)) {
    throw 'The install/uninstall smoke test is intended for a disposable GitHub Actions runner only.'
}

$repo = Split-Path $PSScriptRoot -Parent
$target = 'x86_64-pc-windows-msvc'
$publicKey = $env:PUBLIC_KEY_BASE64
$jobs = $env:CARGO_BUILD_JOBS
$targetDir = $env:CARGO_TARGET_DIR

function Invoke-InstallerProcess([string] $Path, [string] $Arguments) {
    $process = Start-Process -FilePath $Path -ArgumentList $Arguments -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        throw "$([IO.Path]::GetFileName($Path)) failed with exit code $($process.ExitCode)."
    }
}

Push-Location $repo
try {
    # The upstream Core build requires an Ed25519 verification key even though
    # DBAver does not issue Pro licenses. No corresponding private key is kept.
    if (-not $env:PUBLIC_KEY_BASE64) {
        $env:PUBLIC_KEY_BASE64 = 'PUFSIM3KQoUVZQjO6uMO58PW39sVDp60KyzxGE/sg/0='
    }
    if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '3' }
    $env:CARGO_TARGET_DIR = Join-Path $repo 'src-tauri/target'
    $version = (Get-Content -LiteralPath package.json -Raw | ConvertFrom-Json).version

    # The repository's pnpm wrapper adds duckdb-bundled so the installer
    # does not depend on an external DuckDB DLL.
    & pnpm tauri build --target $target --bundles nsis --config src-tauri/tauri.dbaver-installer.conf.json -- --locked
    if ($LASTEXITCODE -ne 0) { throw "Tauri build failed with exit code $LASTEXITCODE." }

    $bundle = Join-Path $env:CARGO_TARGET_DIR "$target/release/bundle/nsis"
    $expectedName = "DBAver_${version}_x64-setup.exe"
    $setup = Get-Item -LiteralPath (Join-Path $bundle $expectedName)

    if ($SmokeTest) {
        $installRoot = Join-Path $env:RUNNER_TEMP ("dbaver-smoke-" + [Guid]::NewGuid().ToString('N'))
        # NSIS requires /D to be last and the path to have no surrounding quotes.
        Invoke-InstallerProcess $setup.FullName "/S /D=$installRoot"
        $files = @(Get-ChildItem -LiteralPath $installRoot -File -Filter '*.exe')
        $app = @($files | Where-Object Name -ne 'uninstall.exe')
        $uninstallerPath = Join-Path $installRoot 'uninstall.exe'
        if ($app.Count -ne 1 -or -not (Test-Path -LiteralPath $uninstallerPath -PathType Leaf)) {
            throw 'Silent install did not create exactly one application executable and its uninstaller.'
        }

        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($app[0].FullName))
        try {
            [void] $reader.BaseStream.Seek(0x3c, [IO.SeekOrigin]::Begin)
            $peOffset = $reader.ReadUInt32()
            [void] $reader.BaseStream.Seek($peOffset, [IO.SeekOrigin]::Begin)
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
                throw 'The installed DBAver executable is not a Windows x64 PE.'
            }
        } finally {
            $reader.Dispose()
        }

        Invoke-InstallerProcess $uninstallerPath '/S'
        # NSIS normally runs the actual uninstaller from a temporary copy.
        $deadline = [DateTime]::UtcNow.AddSeconds(20)
        while ((Test-Path -LiteralPath $app[0].FullName) -and [DateTime]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 250
        }
        if (Test-Path -LiteralPath $app[0].FullName) { throw 'Silent uninstall did not remove DBAver.' }
        Write-Host 'Silent install, x64 executable, and silent uninstall verified (Oracle login not tested).'
    }

    $outDir = New-Item -ItemType Directory -Force -Path (Join-Path $repo 'dist/windows')
    $artifact = Join-Path $outDir.FullName $expectedName
    Copy-Item -LiteralPath $setup.FullName -Destination $artifact -Force
    $sum = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
    "$sum  $expectedName" | Set-Content -LiteralPath "$artifact.sha256" -Encoding ascii
    Write-Host "Installer: $artifact"
    Write-Host "SHA-256: $sum"
} finally {
    $env:PUBLIC_KEY_BASE64 = $publicKey
    $env:CARGO_BUILD_JOBS = $jobs
    $env:CARGO_TARGET_DIR = $targetDir
    Pop-Location
}
