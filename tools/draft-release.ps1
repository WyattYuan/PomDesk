#Requires -Version 7.4
[CmdletBinding()]
param([switch]$Create)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot -Parent
$repo = 'WyattYuan/PomDesk'
$version = (Select-String -Path "$root/Cargo.toml" -Pattern '^version = "(\d+\.\d+\.\d+)"$').Matches[0].Groups[1].Value
$tag = "v$version"
$notes = "$root/docs/releases/$tag.md"
$names = 'PomDesk-Setup-x64.exe','PomDesk-Portable-x64.zip',"PomDesk-$tag-win-x64.zip"
$files = @($names + 'SHA256SUMS.txt' | ForEach-Object { (Resolve-Path -LiteralPath "$root/dist/$_").Path })
$lines = Get-Content -LiteralPath $files[-1]
$hashes = @{}
foreach ($line in $lines) {
    if ($line -cnotmatch '^([0-9A-F]{64})  ([\w.-]+)$' -or $hashes.ContainsKey($Matches[2])) { throw "Bad checksum entry $line" }
    $hashes.Add($Matches[2],$Matches[1])
}
foreach ($file in $files[0..2]) {
    if ((Get-FileHash -LiteralPath $file).Hash -cne $hashes[[IO.Path]::GetFileName($file)]) { throw "Digest mismatch for $file" }
}
if ((Get-Item $files[0]).VersionInfo.ProductVersion.Trim() -cne $version -or
    !(Test-Path -LiteralPath $notes) -or !(Get-Content $notes -Raw).Contains($version)) {
    throw 'Check setup version and release notes'
}
foreach ($zip in $files[1..2]) {
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $members = @('PomDesk.exe','pomdesk-settings.exe','NOTICE.txt')
        $members += if ($zip -eq $files[1]) { 'pomdesk-cli.exe','pomdesk-updater.exe','LICENSE' } else { '试用说明.txt' }
        if (Compare-Object -CaseSensitive $members $archive.Entries.FullName) { throw "Unexpected contents in $zip" }
        foreach ($entry in $archive.Entries) {
            if (!$entry.FullName.EndsWith('.exe')) { continue }
            $stream = $entry.Open()
            try {
                if ((Get-FileHash -InputStream $stream).Hash -cne $hashes[$entry.Name]) { throw "Invalid hash for $($entry.Name)" }
            } finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }
}
Write-Output "Validated $repo $tag draft with $($files.Count) attachments."
if (!$Create) { return }
# No push, tag creation or publish command. Only draft against reviewed public main.
$sha = git -C $root rev-parse HEAD
$main = gh api "repos/$repo/commits/main" --jq .sha
if ($sha -cne $main -or (git -C $root status --porcelain --untracked-files=no)) {
    throw 'The release source must match clean public main.'
}
gh release create $tag @files --repo $repo --target $sha --title "PomDesk $version" --notes-file $notes --draft
$draft = gh release view $tag --repo $repo --json isDraft,url,assets | ConvertFrom-Json
if (!$draft.isDraft -or (Compare-Object ($names + 'SHA256SUMS.txt') $draft.assets.name)) { throw 'Inspect remote draft and assets.' }
foreach ($asset in $draft.assets) {
    $file = "$root/dist/$($asset.name)"
    if ($asset.state -ne 'uploaded' -or $asset.size -ne (Get-Item $file).Length -or
        ($asset.digest -and $asset.digest -ne "sha256:$((Get-FileHash $file).Hash)")) { throw "Bad remote attachment $($asset.name)" }
}
Write-Output $draft.url
