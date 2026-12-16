#Requires -Version 7.4
# Compile a lab copy with isolated filesystem and registry destinations.
# The release installer has no runtime option to redirect these destinations.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Compiler,
    [Parameter(Mandatory)][string]$PreviousSource,
    [string]$Source = "$PSScriptRoot/../release/v1.0.11"
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot -Parent
$id = [guid]::NewGuid().ToString('N')
$name = "PomDeskLab$id"
$base = [IO.Directory]::CreateDirectory("$root\target\installer-$id").FullName
$app = "$base\app"
$profile = [IO.Directory]::CreateDirectory("$base\profile").FullName
$uninstall = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$($name)_is1"
$fixture = "Software\PomDeskLab$id"
$run = "HKCU:\$fixture\Run"
$menu = "HKCU:\$fixture\Menu"
$compiler = (Resolve-Path $Compiler).Path
$source = (Resolve-Path $Source).Path
$previousSource = (Resolve-Path $PreviousSource).Path
$all = 'PomDesk.exe','pomdesk-settings.exe','NOTICE.txt','LICENSE','pomdesk-cli.exe','pomdesk-updater.exe'
# Rebuild only the registry helper in an isolated source copy. Never let an
# installer test call the installed host against the real user's PATH.
$pathKey = "HKCU:\$fixture\Environment"
$labSource = [IO.Directory]::CreateDirectory("$base\source").FullName
foreach ($item in 'src','assets','Cargo.toml','Cargo.lock','build.rs','win_resources.rs','app.manifest','resources.rc') {
    Copy-Item -LiteralPath "$root\$item" -Destination $labSource -Recurse
}
$module = "$labSource\src\cli_path.rs"
$text = [IO.File]::ReadAllText($module).
    Replace('const ENV: &str = "Environment";', ('const ENV: &str = r"' + $fixture + '\Environment";')).
    Replace('Software\PomDesk\CliPath', "$fixture\Owners").
    Replace('fn notify() {', 'fn notify() {} fn unused_broadcast() {')
if (!$text.Contains("r`"$fixture\Environment`"") -or !$text.Contains("r`"$fixture\Owners`"") -or
    !$text.Contains('fn notify() {}')) { throw 'Unsafe PATH fixture' }
[IO.File]::WriteAllText($module,$text)
$labTarget = "$root\target\installer-helper"
cargo build --quiet --offline --locked --manifest-path "$labSource\Cargo.toml" --bin PomDesk --target-dir $labTarget
$helper = "$app\path-lab.exe"
[void][IO.Directory]::CreateDirectory($app)
Copy-Item -LiteralPath "$labTarget\debug\PomDesk.exe" -Destination $helper
function Assert-UserPath([string]$Expected) {
    $actual = (Get-Item -LiteralPath $pathKey).GetValue('Path',$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($actual -cne $Expected) { throw "Unexpected fixture PATH $actual" }
}
function New-TestSetup([string]$Version,[string]$Bin,[bool]$Old) {
    $script = [IO.File]::ReadAllText("$root\installer\PomDesk.iss")
    $script = $script.Replace('{{801F9266-353B-4F3D-94CB-D78E6ABDF563}', $name).
        Replace('AppName=PomDesk',"AppName=$name").
        Replace('..\assets\pomdesk.ico',"$root\assets\pomdesk.ico").
        Replace('{localappdata}\Programs\PomDesk',$app).
        Replace('{userprograms}',"$base\links").Replace('{userdesktop}',"$base\desktop").
        Replace('Software\Classes\DesktopBackground\shell\PomDesk',"$fixture\Menu").
        Replace('Software\Microsoft\Windows\CurrentVersion\Run',"$fixture\Run").
        Replace('PomDesk.Control.1',$name)
    # The real host's registration commands always address the user's shell.
    # No production shell operation is allowed, even if the foreign guard key disappears.
    $script = $script.Replace("Exec(AppExe, '--register-desktop-menu'", "Exec('missing-$id.exe', 'disabled'").
        Replace("Exec(AppExe, '--unregister-desktop-menu'", "Exec('missing-$id.exe', 'disabled'")
    if ($Old) {
        $script = $script -replace "(?m)^ +if not Exec\(AppExe, '--(un)?install-cli-path'.+$", '    if False then'
    } else {
        $script = $script.Replace("Exec(AppExe, '--install-cli-path'", "Exec('$helper', '--install-cli-path'").
            Replace("Exec(AppExe, '--uninstall-cli-path'", "Exec('$helper', '--uninstall-cli-path'")
    }
    if ($script -match 'Exec\(AppExe|register-desktop-menu|\\DesktopBackground\\|CurrentVersion\\Run|\{user|\{localappdata|PomDesk\.Control\.1' -or
        !$script.Contains("DefaultDirName=$app") -or !$script.Contains("AppId=$name")) { throw 'Unsafe installer test template' }
    $iss = "$base\$Version.iss"
    [IO.File]::WriteAllText($iss,$script)
    & $compiler /Qp "/DSourceDir=$Bin" "/DAppVersion=$Version" "/O$base" "/F$Version" $iss | Out-Null
}
function Invoke-TestSetup([string]$File, [string]$Step, [switch]$Reject) {
    $p = Start-Process -FilePath $File -WindowStyle Hidden -PassThru -ArgumentList @(
        '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-',"/LOG=""$base\$Step.log""")
    if (!$p.WaitForExit(90000)) { throw "Timeout during $Step" }
    if (($p.ExitCode -eq 0) -eq [bool]$Reject) { throw "$Step returned $($p.ExitCode)" }
}
function Assert-Installed([string]$Version,[string]$Bin,[string[]]$Members) {
    $entry = Get-ItemProperty -LiteralPath $uninstall
    if ($entry.DisplayVersion -ne $Version -or $entry.InstallLocation.TrimEnd('\') -ne $app -or
        $entry.UninstallString -ne ('"' + $app + '\unins000.exe"') -or
        !(Test-Path -LiteralPath "$base\links\PomDesk.lnk") -or (Test-Path -LiteralPath "$base\desktop\PomDesk.lnk")) {
        throw "Unexpected registration or shortcuts for $Version"
    }
    foreach ($file in $Members) {
        if ((Get-FileHash "$app\$file").Hash -ne (Get-FileHash "$Bin\$file").Hash) { throw "Changed $file" }
    }
    if ((Get-ItemProperty $menu).Icon -ne 'foreign') { throw 'Foreign menu changed' }
    Write-Output "PASS $Version registered at $app with $($Members.Count) verified files"
}
function Assert-Preserved {
    if ([IO.File]::ReadAllText("$app\personal.txt") -ne 'keep' -or
        [IO.File]::ReadAllText("$profile\settings.json") -ne '{"snap":false}' -or
        (Get-ItemProperty $menu).Icon -ne 'foreign') { throw 'Sample data or foreign menu changed' }
}
function Test-Uninstall {
    Invoke-TestSetup "$app\unins000.exe" "uninstall-$([guid]::NewGuid().ToString('N'))"
    for ($i=0; $i -lt 80 -and (Test-Path -LiteralPath "$app\unins000.exe"); $i++) { Start-Sleep -Milliseconds 100 }
    foreach ($path in @($uninstall,"$base\links\PomDesk.lnk","$app\unins000.exe","$app\unins000.dat") + @($all | ForEach-Object { "$app\$_" })) {
        if (Test-Path -LiteralPath $path) { throw "Uninstall left $path" }
    }
    Assert-Preserved
}
Write-Output "Installer evidence $base"
if ((Test-Path $uninstall) -or (Test-Path "HKCU:\$fixture")) { throw 'Lab identifier collision' }
New-TestSetup '1.0.10' $PreviousSource $true
New-TestSetup '1.0.11' $Source $false
try {
    $null = New-Item -Path $menu,$run,$pathKey -Force
    $original = '%USERPROFILE%\bin;D:\Tools'
    $null = New-ItemProperty -LiteralPath $pathKey -Name Path -PropertyType ExpandString -Value $original
    Set-ItemProperty -LiteralPath $menu -Name Icon -Value foreign
    [IO.File]::WriteAllText("$profile\settings.json",'{"snap":false}')
    Invoke-TestSetup "$base\1.0.10.exe" previous
    Assert-Installed '1.0.10' $PreviousSource $all
    [IO.File]::WriteAllText("$app\personal.txt",'keep')
    Set-ItemProperty $run -Name PomDesk -Value ('"' + $app + '\PomDesk.exe"')
    Assert-UserPath $original
    Invoke-TestSetup "$base\1.0.11.exe" upgrade
    Assert-UserPath "$original;$app"
    Invoke-TestSetup "$base\1.0.11.exe" repair
    Assert-UserPath "$original;$app"
    Assert-Installed '1.0.11' $Source $all
    Assert-Preserved
    Invoke-TestSetup "$base\1.0.10.exe" downgrade -Reject
    Assert-Installed '1.0.11' $Source $all
    Test-Uninstall
    Assert-UserPath $original
    if ((Get-ItemProperty $run).PomDesk) { throw 'Owned startup entry remains' }
    Write-Output 'PASS upgrade, downgrade refusal, uninstall and owned startup cleanup'
    Set-ItemProperty $run -Name PomDesk -Value foreign
    Invoke-TestSetup "$base\1.0.11.exe" fresh
    Assert-UserPath "$original;$app"
    Assert-Installed '1.0.11' $Source $all
    Test-Uninstall
    Assert-UserPath $original
    if ((Get-ItemProperty $run).PomDesk -ne 'foreign') { throw 'Foreign startup changed' }
    Write-Output 'PASS fresh install, uninstall, retained samples, foreign startup and menu'
    Set-ItemProperty -LiteralPath $pathKey -Name Path -Value "$original;$app"
    Invoke-TestSetup "$base\1.0.11.exe" external
    Assert-UserPath "$original;$app"
    Test-Uninstall
    Assert-UserPath "$original;$app"
    Write-Output 'PASS default PATH, upgrade, repair, uninstall and external PATH preservation'
} finally {
    if ((Test-Path "$app\unins000.exe") -and (Test-Path $uninstall)) {
        Invoke-TestSetup "$app\unins000.exe" cleanup
    }
    if ($fixture -match '^Software\\PomDeskLab[0-9a-f]{32}$' -and (Test-Path "HKCU:\$fixture")) {
        Remove-Item -LiteralPath "HKCU:\$fixture" -Recurse -Force
    }
}
