# Installs the finished setup program silently the way the updater runs it,
# checks Authenticode signatures (Microsoft's on bundled DLLs, and SignPath's
# on self-authored executables when -RequireSigned is set), checks the installed
# app reports the release version, then uninstalls it.
#
#   pwsh packaging/windows/verify.ps1 dist\rawmakase-v0.1.9-x86_64-pc-windows-msvc-setup.exe 0.1.9 [-Mcp] [-Midi] [-AiMasks] [-S3] [-RequireSigned] [-ExpectedPublisher 'SignPath Foundation'] [-PortableZip path.zip] [-RmextDir dir]
#
# -Mcp, -Midi, -AiMasks and -S3 check the bundled MCP, MIDI, AI masks and S3
# extensions' programs too, for a source that ships them.
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Version,
    [switch]$Mcp,
    [switch]$Midi,
    [switch]$AiMasks,
    [switch]$S3,
    [switch]$CheckMetadata,
    [switch]$RequireSigned,
    [string]$ExpectedPublisher = 'SignPath Foundation',
    [string]$PortableZip,
    [string]$RmextDir
)
$ErrorActionPreference = 'Stop'

function Assert-PeVersionMetadata {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$ExpectedProduct,
        [Parameter(Mandatory)][string]$ExpectedVersion
    )
    if (-not (Test-Path $Path -PathType Leaf)) {
        throw "Cannot verify PE metadata; file does not exist: $Path"
    }
    $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne $ExpectedProduct) {
        throw "$Path ProductName is '$($info.ProductName)', expected '$ExpectedProduct'"
    }
    if ($info.ProductVersion -cne $ExpectedVersion) {
        throw "$Path ProductVersion is '$($info.ProductVersion)', expected '$ExpectedVersion'"
    }
}

function Get-CertificateOrganizations {
    param(
        [Parameter(Mandatory)][System.Security.Cryptography.X509Certificates.X509Certificate2]$Certificate
    )
    $orgs = @()
    foreach ($line in ($Certificate.SubjectName.Format($true) -split "`r?`n")) {
        $trimmed = $line.Trim()
        if ($trimmed -cmatch '^O=(.+)$') {
            $value = $Matches[1].Trim()
            if ($value.Length -ge 2 -and $value.StartsWith('"') -and $value.EndsWith('"')) {
                $value = $value.Substring(1, $value.Length - 2).Replace('""', '"')
            }
            $orgs += $value
        }
    }
    return $orgs
}

function Assert-AuthenticodeSignature {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$ExpectedOrganization,
        [switch]$RequireTimestamp
    )
    if (-not (Test-Path $Path -PathType Leaf)) {
        throw "Cannot verify Authenticode signature; file does not exist: $Path"
    }
    $sig = Get-AuthenticodeSignature -FilePath $Path
    if ($sig.Status -ne 'Valid') {
        throw "$Path has invalid Authenticode signature: $($sig.Status) ($($sig.StatusMessage))"
    }
    if (-not $sig.SignerCertificate) {
        throw "$Path has no signer certificate"
    }
    $orgs = @(Get-CertificateOrganizations -Certificate $sig.SignerCertificate)
    if (-not ($orgs | Where-Object { $_ -ceq $ExpectedOrganization })) {
        throw "$Path is signed by '$($sig.SignerCertificate.Subject)' (O=$($orgs -join ', ')), expected organization '$ExpectedOrganization'"
    }
    if ($RequireTimestamp -and -not $sig.TimeStamperCertificate) {
        throw "$Path has no Authenticode timestamp"
    }
    "Verified signature on $(Split-Path $Path -Leaf): $($sig.SignerCertificate.Subject)"
}

$microsoftOrg = 'Microsoft Corporation'

if ($RequireSigned) {
    Assert-AuthenticodeSignature -Path $Setup -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
}

$directory = Join-Path ([System.IO.Path]::GetTempPath()) "rawmakase-verify-$PID"
$log = "$directory.log"

$install = Start-Process -FilePath $Setup -Wait -PassThru -ArgumentList @(
    '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=$directory", "/LOG=$log")
if ($install.ExitCode -ne 0) { Get-Content $log; throw "Setup exited with $($install.ExitCode)" }

$exe = Join-Path $directory 'rawmakase.exe'
$ortDll = Join-Path $directory 'onnxruntime.dll'
$dxcDll = Join-Path $directory 'dxcompiler.dll'
foreach ($file in $exe, (Join-Path $directory 'LICENSE'), $ortDll, $dxcDll) {
    if (-not (Test-Path $file)) { throw "Setup did not install $file" }
}
if ((Get-Content (Join-Path $directory 'rawmakase-installer.txt')).Trim() -ne 'rawmakase-installer-v1') {
    throw 'Setup did not write the installer marker'
}

# Third-party Microsoft DLLs are distributed unmodified, never re-signed by
# SignPath. Verify their Microsoft Authenticode signatures on every build.
Assert-AuthenticodeSignature -Path $ortDll -ExpectedOrganization $microsoftOrg
Assert-AuthenticodeSignature -Path $dxcDll -ExpectedOrganization $microsoftOrg

# A windows-subsystem program still writes to redirected output.
$reported = (& $exe --version | Out-String).Trim()
if ($reported -ne "rawmakase $Version") { throw "Installed app reports '$reported', expected 'rawmakase $Version'" }

# The bundled extensions' programs: installed beside the app, built for this
# Windows and importing only Windows' DLLs; MCP's found by `rawmakase mcp`,
# which completes an MCP initialize, in the folder where the app looks for
# the others too.
$mcpProgram = Join-Path $directory 'rawmakase-mcp.exe'
$midiProgram = Join-Path $directory 'rawmakase-midi.exe'
$aiMasksProgram = Join-Path $directory 'rawmakase-ai-masks.exe'
$s3Program = Join-Path $directory 'rawmakase-s3-upload.exe'
$programNames = @()
$programs = @()
if ($Mcp) { $programNames += 'rawmakase-mcp.exe'; $programs += $mcpProgram }
if ($Midi) { $programNames += 'rawmakase-midi.exe'; $programs += $midiProgram }
if ($AiMasks) { $programNames += 'rawmakase-ai-masks.exe'; $programs += $aiMasksProgram }
if ($S3) { $programNames += 'rawmakase-s3-upload.exe'; $programs += $s3Program }
if ($programs.Count -gt 0) {
    $arm64 = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64'
    python (Join-Path $PSScriptRoot '..\check_programs.py') $exe @programs --arch $(if ($arm64) { 'aarch64' } else { 'x86_64' }) --version $Version
    if ($LASTEXITCODE -ne 0) { throw 'An installed program failed its check' }
}

$uninstaller = Join-Path $directory 'unins000.exe'
if ($CheckMetadata -or $RequireSigned) {
    Assert-PeVersionMetadata -Path $Setup -ExpectedProduct 'RAWmakase' -ExpectedVersion $Version
    Assert-PeVersionMetadata -Path $exe -ExpectedProduct 'RAWmakase' -ExpectedVersion $Version
    foreach ($program in $programs) {
        Assert-PeVersionMetadata -Path $program -ExpectedProduct 'RAWmakase' -ExpectedVersion $Version
    }
}
if ($RequireSigned) {
    Assert-AuthenticodeSignature -Path $exe -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
    foreach ($program in $programs) {
        Assert-AuthenticodeSignature -Path $program -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
    }
    Assert-AuthenticodeSignature -Path $uninstaller -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
}

if ($PortableZip) {
    $zipDir = Join-Path ([System.IO.Path]::GetTempPath()) "rawmakase-verify-zip-$PID"
    try {
        Expand-Archive -Path $PortableZip -DestinationPath $zipDir -Force
        $roots = @(Get-ChildItem -Path $zipDir -Directory)
        $portableRoot = if ($roots.Count -eq 1) { $roots[0].FullName } else { $zipDir }
        Assert-AuthenticodeSignature -Path (Join-Path $portableRoot 'onnxruntime.dll') -ExpectedOrganization $microsoftOrg
        Assert-AuthenticodeSignature -Path (Join-Path $portableRoot 'dxcompiler.dll') -ExpectedOrganization $microsoftOrg
        if ($RequireSigned) {
            Assert-AuthenticodeSignature -Path (Join-Path $portableRoot 'rawmakase.exe') -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
            foreach ($name in $programNames) {
                Assert-AuthenticodeSignature -Path (Join-Path $portableRoot $name) -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
            }
        }
    } finally {
        if (Test-Path $zipDir) { Remove-Item -Recurse -Force $zipDir }
    }
}

if ($RmextDir -and $RequireSigned) {
    $rmexts = @(Get-ChildItem -Path $RmextDir -Filter '*.rmext' -File)
    if ($rmexts.Count -ne $programs.Count) {
        throw "Expected $($programs.Count) .rmext package(s) in $RmextDir, found $($rmexts.Count): $($rmexts.Name -join ', ')"
    }
    if ($rmexts.Count -gt 0) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        foreach ($rmext in $rmexts) {
            $rmextExtract = Join-Path ([System.IO.Path]::GetTempPath()) "rawmakase-verify-rmext-$PID-$([System.IO.Path]::GetFileNameWithoutExtension($rmext.Name))"
            try {
                [System.IO.Compression.ZipFile]::ExtractToDirectory($rmext.FullName, $rmextExtract)
                $exes = @(Get-ChildItem -Path $rmextExtract -Filter '*.exe' -Recurse -File)
                if ($exes.Count -eq 0) {
                    throw "$($rmext.Name) contains no .exe binary to verify"
                }
                foreach ($bin in $exes) {
                    Assert-AuthenticodeSignature -Path $bin.FullName -ExpectedOrganization $ExpectedPublisher -RequireTimestamp
                }
            } finally {
                if (Test-Path $rmextExtract) { Remove-Item -Recurse -Force $rmextExtract }
            }
        }
    }
}

$uninstall = Start-Process -FilePath $uninstaller -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
if ($uninstall.ExitCode -ne 0) { throw "Uninstall exited with $($uninstall.ExitCode)" }
# The uninstaller removes its own copy after it exits.
for ($i = 0; $i -lt 30 -and (Test-Path $exe); $i++) { Start-Sleep -Seconds 1 }
if (Test-Path $exe) { throw 'Uninstall left the app behind' }
if (Test-Path $dxcDll) { throw 'Uninstall left DXC behind' }
if (Test-Path $mcpProgram) { throw 'Uninstall left the MCP program behind' }
if (Test-Path $midiProgram) { throw 'Uninstall left the MIDI program behind' }
if (Test-Path $aiMasksProgram) { throw 'Uninstall left the AI masks program behind' }
if (Test-Path $s3Program) { throw 'Uninstall left the S3 program behind' }
"Installed, reported '$reported' and uninstalled cleanly"
