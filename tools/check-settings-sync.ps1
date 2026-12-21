#Requires -Version 7
# Send explicit revisions to the real offscreen editor to exercise ordering
# that cannot be scheduled deterministically by mouse input alone.
[CmdletBinding()]
param(
    [string]$BinDir = "$PSScriptRoot\..\release\qa-v1",
    [string]$OutDir = "$PSScriptRoot\..\evidence\v1.0.13\settings-sync"
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$editor = (Resolve-Path -LiteralPath "$BinDir\pomdesk-settings.exe").ProviderPath
$dir = (New-Item -ItemType Directory -Path "$OutDir\$([guid]::NewGuid().ToString('N'))").FullName
Write-Output "Evidence: $dir"

function Receive-EditorLine {
    param([Diagnostics.Process]$Editor)
    $read = $Editor.StandardOutput.ReadLineAsync()
    if (!$read.Wait(15000)) { throw 'No response from editor within 15s' }
    if (!$read.Result) { throw 'Unexpected EOF' }
    return $read.Result
}
function Send-EditorLine {
    param([Diagnostics.Process]$Editor, [hashtable]$Command)
    $Editor.StandardInput.WriteLine(($Command | ConvertTo-Json -Depth 32 -Compress))
    $Editor.StandardInput.Flush()
}
foreach ($case in 'rebase','converged','unconfirmed') {
    $info = [Diagnostics.ProcessStartInfo]::new($editor, '--hosted --lab')
    $info.WorkingDirectory = $dir
    $info.UseShellExecute = $false
    $info.WindowStyle = 'Hidden'
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $info.RedirectStandardError = $info.RedirectStandardOutput = $true
    $info.StandardInputEncoding = $info.StandardErrorEncoding = $info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    foreach ($key in @($info.Environment.Keys -like 'POMDESK*')) { [void]$info.Environment.Remove($key) }
    $info.Environment['POMDESK_OFFSCREEN'] = '1'
    $info.Environment['POMDESK_TEST_ACTION'] = if ($case -eq 'rebase') { 'save' } else { 'rules' }
    $proc = [Diagnostics.Process]::Start($info)
    try {
        $errors = $proc.StandardError.ReadToEndAsync()
        $initial = @{revision=7;settings=@{};boxes=@(,(1,'Trial'))}
        Send-EditorLine $proc $initial
        if ((Receive-EditorLine $proc) -ne '"Ready"') { throw 'Missing ready acknowledgement' }
        $first = (Receive-EditorLine $proc) | ConvertFrom-Json -AsHashtable
        if ($first.Save[0] -ne 7) { throw 'Unexpected base revision' }
        # The UI has requested close. A desktop-side edit invalidates the first
        # save while the pipe also contains a late acknowledgement for it.
        $remote = @{revision=8;settings=@{snap=$false};boxes=$initial.boxes}
        if ($case -eq 'converged') { $remote.settings.show_hidden = $true }
        Send-EditorLine $proc @{Refresh=$remote}
        if ($case -ne 'converged') {
            Send-EditorLine $proc @{Rejected=@(7,'stale')}
            Send-EditorLine $proc @{Applied=$initial}
            $count = 0
            do {
                $response = Receive-EditorLine $proc | ConvertFrom-Json -AsHashtable
                if ($response.Contains('Save')) { break }
                if (!$response.Contains('Preview') -or $response.Preview[0] -ne 7 -or ++$count -gt 5) {
                    throw 'Unexpected management or preview command while closing'
                }
            } while ($true)
            $desired = $response.Save[1]
            if ($response.Save[0] -ne 8 -or $desired.snap) { throw 'Did not preserve the newer external change' }
            if ($case -eq 'rebase') {
                $custom = $desired.boxes['1']
                if ($custom.icon_size -ne 64 -or $custom.blur -or $custom.labels -or $custom.border) {
                    throw 'Queue lost the last completed edit'
                }
            } elseif (!$desired.show_hidden -or $desired.rules.entries[0].name -eq '试验规则') {
                throw 'Unconfirmed rule escaped into a preference commit'
            }
            $remote.settings = $desired
            Send-EditorLine $proc @{Applied=$remote}
        }
        if (!$proc.WaitForExit(10000)) { throw "Editor did not close in $case" }
        if ($proc.ExitCode -or $proc.StandardOutput.ReadToEnd().Trim()) { throw "Unexpected extra event or exit in $case" }
        "$case passed" | Tee-Object -FilePath "$dir\results.txt" -Append
    } finally {
        if (!$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
        $errors.Result | Set-Content -LiteralPath "$dir\$case.log"
        $proc.Dispose()
    }
}
