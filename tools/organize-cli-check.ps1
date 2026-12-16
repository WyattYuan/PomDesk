# Current builds keep automatic moves off by default. Preview and apply only
# this generated profile's sample items, then verify the actual stored files.
function Invoke-LabCollection {
    $raw = & $cli --lab $Name --json collect @args
    if ($LASTEXITCODE) { throw "Collection failed with exit code $LASTEXITCODE. $raw" }
    ($raw | ConvertFrom-Json).data
}

$expected = @{'资料'='目录';'网址.url'='快捷方式';'备份.zip'='压缩';'日程.txt'='文档';'插图.png'='图片';'样例.bin'='其它'}
$sample = Join-Path $testDesktop '新增.txt'
$renamed = Join-Path $testDesktop '新增.jpg'
[IO.File]::WriteAllText($sample,'new document')
$plan = Invoke-LabCollection preview
Test-That (($plan.items | Where-Object source -eq $sample).category -eq '文档') 'new document preview'
[IO.File]::Move($sample,$renamed)
[IO.File]::WriteAllText($sample,'second document')
$expected['新增.txt'] = '文档'
$expected['新增.jpg'] = '图片'
$plan = Invoke-LabCollection preview
Test-That ($plan.items.Count -eq $expected.Count) 'rename and recreation both included'
foreach ($entry in $expected.GetEnumerator()) {
    $source = Join-Path $testDesktop $entry.Key
    $dest = Join-Path $profileDir "PomDeskFiles/$($entry.Value)/$($entry.Key)"
    $row = @($plan.items | Where-Object source -eq $source)
    Test-That ($row.Count -eq 1 -and $row[0].category -eq $entry.Value -and
        [IO.Path]::GetFullPath($dest) -eq $row[0].destination -and !$row[0].conflict -and
        (Test-Path -LiteralPath $source) -and !(Test-Path -LiteralPath $dest)) "preview $($entry.Key) -> $($entry.Value)"
}
$result = Invoke-LabCollection apply --plan $plan.plan_id
Test-That ($result.completed -eq $expected.Count) 'all samples collected'
foreach ($item in $plan.items) {
    Test-That (!(Test-Path -LiteralPath $item.source) -and (Test-Path -LiteralPath $item.destination)) "moved $([IO.Path]::GetFileName($item.source))"
}
Test-That ([IO.File]::ReadAllText("$profileDir/PomDeskFiles/图片/新增.jpg") -eq 'new document') 'renamed sample intact'
Test-That ([IO.File]::ReadAllText("$profileDir/PomDeskFiles/文档/新增.txt") -eq 'second document') 'recreated sample intact'
Test-That (@((Invoke-LabCollection preview).items).Count -eq 0) 'nothing left to collect'
