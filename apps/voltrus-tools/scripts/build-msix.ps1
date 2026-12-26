# Package voltrus-tools.exe as an MSIX for the Microsoft Store, and a
# test-signed copy for sideloading. Needs the Windows 10/11 SDK (makeappx,
# makepri, signtool) and Python 3, as on GitHub's windows-latest runners.
#
# Usage: scripts/build-msix.ps1 -Exe target/release/voltrus-tools.exe -Out dist-msix [-Cli target/release/voltrus.exe] [-Arch x64|arm64] [-Name "Voltrus Tools"] [-TestSign]
#
# -Arch is the exe's architecture, written to the manifest's
# ProcessorArchitecture (x64 by default). -Name is the package's file name
# without .msix. The Store bundle of both is scripts/build-msix-store.ps1.
#
# -Cli adds the voltrus command-line tool (crate vt-cli): the manifest's
# app execution alias puts `voltrus` on every terminal's PATH once the
# package is installed. Without it the alias is left out of the manifest.
#
# The package identity comes from Partner Center (Product identity page):
#   MSIX_IDENTITY_NAME            Package/Identity/Name
#   MSIX_PUBLISHER                Package/Identity/Publisher ("CN=...")
#   MSIX_PUBLISHER_DISPLAY_NAME   Package/Properties/PublisherDisplayName
# Unset, they fall back to stand-ins that sideload but can't be submitted.
#
# Writes to -Out:
#   Voltrus Tools.msix                      unsigned: what Partner Center takes
#   sideload/Voltrus Tools.msix             signed with a throwaway certificate
#   sideload/voltrus-tools-test.cer         that certificate, to trust it
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Cli,
    [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
    [string]$Name = 'Voltrus Tools',
    [switch]$TestSign
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$here = Split-Path -Parent $PSScriptRoot
$windows = Join-Path $here 'packaging/windows'

function Get-Setting([string]$name, [string]$fallback) {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ([string]::IsNullOrWhiteSpace($value)) { return $fallback }
    return $value.Trim()
}
$identityName = Get-Setting 'MSIX_IDENTITY_NAME' 'PartnerCenter.IdentityName.VoltrusTools'
$publisher = Get-Setting 'MSIX_PUBLISHER' 'CN=PARTNER-CENTER-PUBLISHER-ID'
$publisherDisplay = Get-Setting 'MSIX_PUBLISHER_DISPLAY_NAME' 'PT Joyo Digitama Solusi'

# MSIX versions have four parts; the Store wants the last one 0.
$cargo = Get-Content (Join-Path $here 'Cargo.toml') -Raw
if ($cargo -notmatch '(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"') { throw 'no workspace version in Cargo.toml' }
$version = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"

# The newest Windows SDK's x64 tools.
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$sdk = Get-ChildItem $kits -Directory |
    Where-Object { $_.Name -match '^10\.' -and (Test-Path (Join-Path $_.FullName 'x64\makeappx.exe')) } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (-not $sdk) { throw "no Windows SDK with makeappx.exe under $kits" }
$tools = Join-Path $sdk.FullName 'x64'
Write-Host "Windows SDK $($sdk.Name); package $identityName $version, publisher $publisher"
function Invoke-Tool([string]$tool) {
    & (Join-Path $tools $tool) @args
    if ($LASTEXITCODE -ne 0) { throw "$tool failed with exit code $LASTEXITCODE" }
}

# A clean Windows has no Visual C++ runtime, and the manifest declares no dependency on its package: neither program
# may need it (.cargo/config.toml links it statically).
$programs = @($Exe) + @($Cli | Where-Object { $_ })
python (Join-Path $PSScriptRoot 'check-windows-imports.py') @programs
if ($LASTEXITCODE -ne 0) { throw 'the programs would not start on a clean Windows (check-windows-imports.py)' }

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$layout = Join-Path $Out "layout-$Arch"
if (Test-Path $layout) { Remove-Item -Recurse -Force $layout }
New-Item -ItemType Directory $layout | Out-Null

# The package's files: the exe, the logos, the manifest and the licences.
Copy-Item $Exe (Join-Path $layout 'voltrus-tools.exe')
if ($Cli) { Copy-Item $Cli (Join-Path $layout 'voltrus.exe') }
Copy-Item -Recurse (Join-Path $windows 'Assets') (Join-Path $layout 'Assets')
$licenses = New-Item -ItemType Directory (Join-Path $layout 'Licenses')
Copy-Item (Join-Path $here '../../LICENSE') (Join-Path $licenses 'LICENSE.txt')
Copy-Item (Join-Path $here 'NOTICE.md') $licenses
Copy-Item (Join-Path $here 'crates/vt-ui/assets/fonts/OFL-JetBrainsMono.txt') $licenses
Copy-Item (Join-Path $here 'crates/vt-ui/assets/icons/LICENSE-lucide.txt') $licenses
Copy-Item (Join-Path $here 'packaging/licenses/*.txt') $licenses

$manifest = (Get-Content (Join-Path $windows 'AppxManifest.xml') -Raw).
    Replace('@IDENTITY_NAME@', [Security.SecurityElement]::Escape($identityName)).
    Replace('@PUBLISHER_DISPLAY_NAME@', [Security.SecurityElement]::Escape($publisherDisplay)).
    Replace('@PUBLISHER@', [Security.SecurityElement]::Escape($publisher)).
    Replace('@VERSION@', $version).
    Replace('ProcessorArchitecture="x64"', "ProcessorArchitecture=`"$Arch`"")
if (-not $Cli) {
    # No command-line tool in this package: drop its application and alias.
    $manifest = [regex]::Replace($manifest, '(?s)\s*<!-- CLI BEGIN -->.*?<!-- CLI END -->', '')
}
if ($manifest -notmatch "ProcessorArchitecture=`"$Arch`"") { throw "AppxManifest.xml: no ProcessorArchitecture to set to $Arch" }
if ($manifest -match '@[A-Z_]+@') { throw "unfilled placeholder $($Matches[0]) in AppxManifest.xml" }
[IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

# resources.pri: how Windows picks Square44x44Logo.targetsize-24.png and
# the other scaled logos for the plain names in the manifest.
$priconfig = Join-Path $Out "priconfig-$Arch.xml"
Invoke-Tool makepri.exe createconfig /cf $priconfig /dq en-US /pv 10.0.0 /o
Invoke-Tool makepri.exe new /pr $layout /cf $priconfig /mn (Join-Path $layout 'AppxManifest.xml') /of (Join-Path $layout 'resources.pri') /o

# makeappx checks the manifest against the schema and the files it names.
$package = Join-Path $Out "$Name.msix"
Invoke-Tool makeappx.exe pack /d $layout /p $package /o
Write-Host "Packed $package ($([math]::Round((Get-Item $package).Length / 1MB, 1)) MB)"

if ($TestSign) {
    # A throwaway code-signing certificate whose subject is the package's
    # publisher, as signing requires. Trust the .cer (Local Machine,
    # Trusted People) to install the signed copy; never ship it.
    $sideload = New-Item -ItemType Directory -Force (Join-Path $Out 'sideload')
    $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher `
        -KeyUsage DigitalSignature -FriendlyName 'Voltrus Tools MSIX test signing' `
        -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddDays(30) `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    $password = ConvertTo-SecureString -String ([guid]::NewGuid().ToString()) -Force -AsPlainText
    $pfx = Join-Path $Out 'test-signing.pfx'
    Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $password | Out-Null
    Export-Certificate -Cert $cert -FilePath (Join-Path $sideload 'voltrus-tools-test.cer') | Out-Null
    $signed = Join-Path $sideload "$Name.msix"
    Copy-Item $package $signed
    $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($password))
    Invoke-Tool signtool.exe sign /fd SHA256 /f $pfx /p $plain $signed
    Remove-Item $pfx
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
    Write-Host "Test-signed $signed"
}

Remove-Item -Recurse -Force $layout
Remove-Item $priconfig
