#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Source,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Compiler
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot -Parent
$Source = (Resolve-Path -LiteralPath $Source).Path
$programs = 'PomDesk.exe','pomdesk-settings.exe','pomdesk-cli.exe','pomdesk-updater.exe'
foreach ($name in $programs) {
    $info = (Get-Item -LiteralPath "$Source/$name").VersionInfo
    if ($info.ProductVersion -cne $Version -or $info.OriginalFilename -cne $name -or $info.ProductName -cne 'PomDesk') {
        throw "Unexpected program identity for $name"
    }
}
$dist = [IO.Directory]::CreateDirectory("$root/dist").FullName
$portable = "$dist/PomDesk-Portable-x64.zip"
$setup = "$dist/PomDesk-Setup-x64.exe"
$bridge = "$dist/PomDesk-v$Version-win-x64.zip"
Copy-Item -LiteralPath "$Source/PomDesk-v$Version-win-x64.zip" -Destination $portable -Force
Copy-Item -LiteralPath "$Source/legacy-bridge/PomDesk-v$Version-win-x64.zip" -Destination $bridge -Force
& $Compiler "/DSourceDir=$Source" "/DAppVersion=$Version" "/O$dist" "$root/installer/PomDesk.iss"
if ($LASTEXITCODE -or (Get-Item -LiteralPath $setup).VersionInfo.ProductVersion.Trim() -cne $Version) {
    throw 'Installer build or version check failed.'
}
# Both generations of local updater verify individual executable hashes too.
$paths = @($setup,$portable,$bridge) + @($programs | ForEach-Object { "$Source/$_" })
Get-FileHash -Algorithm SHA256 -LiteralPath $paths | ForEach-Object {
    '{0}  {1}' -f $_.Hash, [IO.Path]::GetFileName($_.Path)
} | Set-Content -Encoding ascii -LiteralPath "$dist/SHA256SUMS.txt"
$old = @{}
foreach ($key in 'POMDESK_APP','POMDESK_CURRENT','POMDESK_ZIP') {
    $old[$key] = [Environment]::GetEnvironmentVariable($key)
}
try {
    $env:POMDESK_APP = $Source
    $env:POMDESK_CURRENT = '1.0.9'
    foreach ($zip in $portable,$bridge) {
        $env:POMDESK_ZIP = $zip
        $pkg = & "$Source/pomdesk-updater.exe" inspect | ConvertFrom-Json
        if ($LASTEXITCODE -or $pkg.version -cne $Version -or $pkg.sha256 -ne (Get-FileHash $zip).Hash) {
            throw "Updater rejected $zip"
        }
    }
} finally {
    foreach ($key in $old.Keys) {
        if ($null -eq $old[$key]) { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
        else { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
    }
}
Get-Content -LiteralPath "$dist/SHA256SUMS.txt"
