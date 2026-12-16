#Requires -Version 7.4
# Use the same portable compiler on the hosted runner and in a fresh local checkout.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dir = [IO.Directory]::CreateDirectory("$root/target/inno6").FullName
$file = "$root/target/innosetup-6.7.4.exe"
$expected = 'A549929319F9120716677C685535CA4671E4B937B5FDC87E2585F32D8EB30E8C'
if (!(Test-Path -LiteralPath $file)) {
    Invoke-WebRequest -Uri 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe' -OutFile $file
}
if ((Get-FileHash $file).Hash -cne $expected -or (Get-AuthenticodeSignature $file).Status -ne 'Valid') {
    throw 'Inno Setup compiler verification failed'
}
$p = Start-Process -FilePath $file -ArgumentList '/VERYSILENT','/CURRENTUSER','/PORTABLE=1',"/DIR=""$dir""",'/NORESTART','/SUPPRESSMSGBOXES','/SP-' -WindowStyle Hidden -Wait -PassThru
if ($p.ExitCode -ne 0 -or !(Test-Path "$dir/ISCC.exe")) { throw 'Portable compiler setup failed' }
