# native-packages' Inno Setup recipe for the windows-amd64 and windows-arm64
# targets, each built natively on its own architecture:
#
#   pwsh packaging/windows/setup.ps1 PAYLOAD PACKAGE VERSION [-SignedUninstallerDir DIR] [-ExtractUninstaller]
#
# Compiles packaging/windows/rawmakase.iss over the staged payload into exactly
# PACKAGE. Inno Setup 6.3 or newer.
#
# For SignPath code signing, Inno Setup's signed uninstaller uses a two-pass flow:
#   Pass 1 (-ExtractUninstaller -SignedUninstallerDir DIR): compiles just far
#     enough for Inno Setup to write the unsigned uninstaller stub (uninst-*.e*)
#     into DIR, then exits cleanly once that PE file is verified.
#   Pass 2 (-SignedUninstallerDir DIR or RAWMAKASE_SIGNED_UNINSTALLER_DIR env):
#     compiles the installer with the externally signed stub already in DIR.
param(
    [Parameter(Mandatory)][string]$Payload,
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Version,
    [string]$SignedUninstallerDir = $env:RAWMAKASE_SIGNED_UNINSTALLER_DIR,
    [switch]$ExtractUninstaller
)
$ErrorActionPreference = 'Stop'
if (-not $ExtractUninstaller -and (Test-Path $Package)) { throw "$Package already exists" }
if (-not $Package.EndsWith('.exe')) { throw "$Package is not an .exe" }

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
if (-not (Test-Path $iscc)) { throw 'Inno Setup 6 is not installed (choco install innosetup)' }

$output = [System.IO.Path]::GetFullPath($Package)
$outputDir = [System.IO.Path]::GetDirectoryName($output)
$architectures = if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') { 'arm64' } else { 'x64compatible' }
$isccArgs = @(
    '/Q',
    "/DVersion=$Version",
    "/DNumericVersion=$($Version.Split('-')[0])",
    "/DArchitectures=$architectures",
    "/DPayload=$([System.IO.Path]::GetFullPath($Payload))",
    "/DOutputDir=$outputDir",
    "/DOutputName=$([System.IO.Path]::GetFileNameWithoutExtension($output))"
)

if ($ExtractUninstaller) {
    if (-not $SignedUninstallerDir) {
        throw '-ExtractUninstaller requires -SignedUninstallerDir (or RAWMAKASE_SIGNED_UNINSTALLER_DIR)'
    }
    $uninstallerDir = [System.IO.Path]::GetFullPath($SignedUninstallerDir)
    New-Item -ItemType Directory -Force -Path $uninstallerDir | Out-Null
    New-Item -ItemType Directory -Force -Path $outputDir | Out-Null
    $existing = @(Get-ChildItem -Path $uninstallerDir -Filter 'uninst-*.e*' -File)
    if ($existing.Count -gt 0) {
        throw "$uninstallerDir already contains uninstaller stub(s): $($existing.Name -join ', ')"
    }
    $isccArgs += "/DSignedUninstallerDir=$uninstallerDir"
    $isccArgs += (Join-Path $PSScriptRoot 'rawmakase.iss')

    # Pass 1 intentionally exits non-zero after writing the unsigned uninstaller
    # stub because no SignTool is configured.
    $previousErrorPref = $ErrorActionPreference
    $previousNativePref = $PSNativeCommandUseErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $PSNativeCommandUseErrorActionPreference = $false
    try {
        $isccOutput = & $iscc @isccArgs 2>&1
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorPref
        $PSNativeCommandUseErrorActionPreference = $previousNativePref
    }
    $stubs = @(Get-ChildItem -Path $uninstallerDir -Filter 'uninst-*.e*' -File)
    if ($stubs.Count -ne 1) {
        if ($isccOutput) { $isccOutput | Write-Host }
        throw "Expected Inno Setup pass 1 to write 1 uninstaller stub in $uninstallerDir (exit $exitCode), found $($stubs.Count)"
    }
    $stub = $stubs[0]
    $header = [System.IO.File]::ReadAllBytes($stub.FullName)
    if ($header.Length -lt 64 -or $header[0] -ne 0x4D -or $header[1] -ne 0x5A) {
        throw "Generated uninstaller stub $($stub.FullName) is not a valid PE binary"
    }
    Write-Output $stub.FullName
    exit 0
}

if ($SignedUninstallerDir) {
    $uninstallerDir = [System.IO.Path]::GetFullPath($SignedUninstallerDir)
    if (-not (Test-Path $uninstallerDir -PathType Container)) {
        throw "SignedUninstallerDir does not exist: $uninstallerDir"
    }
    $stubs = @(Get-ChildItem -Path $uninstallerDir -Filter 'uninst-*.e*' -File)
    if ($stubs.Count -eq 0) {
        throw "SignedUninstallerDir $uninstallerDir contains no signed uninstaller stub (uninst-*.e*)"
    }
    $isccArgs += "/DSignedUninstallerDir=$uninstallerDir"
}

$isccArgs += (Join-Path $PSScriptRoot 'rawmakase.iss')
& $iscc @isccArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if (-not (Test-Path $output)) { throw "Inno Setup did not create $output" }

# Inno Setup pads StringFileInfo fields with trailing spaces in place; trim
# them on the final setup .exe so SignPath metadata restrictions match exactly.
python (Join-Path $PSScriptRoot 'trim_pe_version.py') $output
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($output)
if ($info.ProductName -cne 'RAWmakase') {
    throw "Installer ProductName is '$($info.ProductName)', expected 'RAWmakase'"
}
if ($info.ProductVersion -cne $Version) {
    throw "Installer ProductVersion is '$($info.ProductVersion)', expected '$Version'"
}
