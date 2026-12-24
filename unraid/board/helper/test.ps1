# Tests windows.ps1 with a board and a Moonlight that are made up. Nothing of it needs Windows:
#
#   docker run --rm --network none -v "$PWD":/helper:ro mcr.microsoft.com/powershell \
#       pwsh -NoProfile -File /helper/test.ps1 [-Only PATTERN]
#
# The helper runs as a process of its own and talks real HTTP. Moonlight is a small program that
# writes down how it was called and pretends to have a window. What only Windows can show is what the
# functions at the top of windows.ps1 do, because those are replaced here. Whether 5.1 knows all that
# is used is a question for PSScriptAnalyzer: PSUseCompatibleSyntax, -Commands and -Types.
param([string] $Only = '*', [switch] $Fakes)

# ------------------------------------------------------- In place of what only Windows has

# The processes that run, with their command lines. One that has ended but was not collected yet has
# none any more.
function global:Get-Line {
    foreach ($process in Get-ChildItem /proc -Directory | Where-Object Name -Match '^\d+$') {
        $line = try { [IO.File]::ReadAllText("$process/cmdline") } catch { '' }
        if ($line) { [pscustomobject] @{ Id = [int] $process.Name; Line = $line.TrimEnd("`0") -replace "`0", ' ' } }
    }
}

function global:Get-FakeMoonlight {
    foreach ($process in Get-Line | Where-Object Line -Like '*/Moonlight.exe*') {
        $about = "$env:STATE/moonlight/$($process.Id)"
        if (-not (Test-Path "$about/title")) { continue }
        [pscustomobject] @{
            Id      = $process.Id
            Title   = Get-Content "$about/title"
            Command = $process.Line
            Path    = "$env:STATE/Moonlight.exe"
        }
    }
}

function global:Get-FakeHelper {
    Get-Line | Where-Object { $_.Line -like "*helper.ps1' -Run*" } | ForEach-Object Id
}

# What the shortcut would do. It has to be the call that Windows understands.
function global:Start-FakeEntry($Path) {
    $form = '^-NoProfile -ExecutionPolicy RemoteSigned -WindowStyle Hidden -File "([^"]+)" -Run$'
    if ((Get-Content $Path) -notmatch $form) { throw 'this is not what the shortcut should call' }
    $script = $Matches[1].Replace('\', '/')
    $command = ". '$env:TESTS' -Fakes; & '$script' -Run"
    Start-Process pwsh '-NoProfile', '-Command', "`"$command`"" -RedirectStandardOutput "$env:STATE/out" -RedirectStandardError "$env:STATE/err"
}

function global:Add-Journal($Text) { Add-Content "$env:STATE/journal" $Text }

$replaced = @{
    'Get-Moonlight'     = { Get-FakeMoonlight }
    'Close-Window'      = { param($Id) Set-Content "$env:STATE/moonlight/$Id/close" '' }
    'Get-InstallFolder' = { Get-Content "$env:STATE/installed" -ErrorAction SilentlyContinue }
    'Get-QuitSetting'   = { Test-Path "$env:STATE/quits" }
    'Send-Alt'          = { Add-Journal 'alt' }
    'Show-Window'       = { param($Id) Add-Journal "show $Id" }
    'Get-StartEntry'    = { "$env:STATE/startup.lnk" }
    'New-StartEntry'    = { param($Path, $Arguments) Set-Content $Path $Arguments }
    'Start-Entry'       = { param($Path) Start-FakeEntry $Path }
    'Get-HelperProcess' = { Get-FakeHelper }
}
# An alias comes before a function of the same name, so windows.ps1 can stay as it is.
foreach ($name in $replaced.Keys) {
    Set-Item "function:global:Fake-$name" $replaced[$name]
    Set-Alias $name "Fake-$name" -Scope Global
}
if ($Fakes) { return }

$moonlight = @'
#!/bin/bash
me=$STATE/moonlight/$$; mkdir -p "$me"
title() { echo "$1" >"$me/new"; mv "$me/new" "$me/title"; }
printf '%s\n' "$@" >"$me/args"; pwd >"$me/cwd"
read -r what <"$STATE/behaviour"
echo "start $$" >>"$STATE/journal"
title Moonlight
case $what in
exits) sleep 0.2; exit 1 ;;
asks) ;;
*) sleep 0.4; title "seat1 - Moonlight" ;;
esac
while sleep 0.1; do
    [ -e "$me/close" ] || continue
    rm "$me/close"; echo "close $$" >>"$STATE/journal"
    case $what in
    stubborn) ;;
    list) title Moonlight ;;
    *) sleep 0.3; echo "end $$" >>"$STATE/journal"; exit ;;
    esac
done
'@

# ------------------------------------------------------- The board

$port = 18443
$key = 'Kk_-3' * 8 + 'abc'
$board = [hashtable]::Synchronized(@{})

$serve = {
    param($board, $port)
    $listener = [Net.HttpListener]::new()
    $listener.Prefixes.Add("http://127.0.0.1:$port/")
    $listener.Start()
    $board.Up = $true
    $next = $listener.GetContextAsync()
    while ($board.Up) {
        if (-not $next.Wait(50)) { continue }
        $call = $next.Result
        $next = $listener.GetContextAsync()
        $path = $call.Request.Url.PathAndQuery
        $status = 200
        $text = ''
        $board.Calls.Enqueue(@{ Path = $path; Key = $call.Request.Headers['Authorization']; At = [DateTime]::Now })
        try {
            if ($path -like '/helper/windows.ps1*') {
                $text = $board.Script
            } elseif ($path -like '/api/helper/done*') {
                $body = [IO.StreamReader]::new($call.Request.InputStream, [Text.Encoding]::UTF8).ReadToEnd()
                $board.Done.Enqueue($body)
                $status = 204
            } elseif ($board.Mode -ne 'normal') {
                $status, $text = @{
                    empty     = 204, ''
                    moved     = 302, 'over there'
                    page      = 200, '<html>Bad Gateway</html>'
                    forbidden = 403, 'no'
                    unknown   = 401, 'who?'
                    endless   = 200, ('x' * 70000)
                }[$board.Mode]
            } else {
                $end = [DateTime]::Now.AddSeconds(2)
                $order = $null
                while (-not $board.Orders.TryDequeue([ref] $order) -and [DateTime]::Now -lt $end) {
                    Start-Sleep -Milliseconds 20
                }
                if ($order) { $text = $order } else { $status = 204 }
            }
            $call.Response.StatusCode = $status
            $bytes = [Text.Encoding]::UTF8.GetBytes($text)
            if ($status -ne 204) { $call.Response.OutputStream.Write($bytes, 0, $bytes.Length) }
            $call.Response.Close()
        } catch {
            # The helper on the other side has gone.
            $board.Broken = "$_"
        }
    }
    $listener.Close()
}

function Start-Board {
    $board.Up = $false
    [void] (Start-ThreadJob $serve -ArgumentList $board, $port)
    Wait-Until { $board.Up } 5 'the board'
}

function Stop-Board {
    $board.Up = $false
    Get-Job | Wait-Job | Remove-Job
}

# Gives an order and returns the answer of the helper.
function Send-Order($Order, $Seconds = 6) {
    $board.Done.Clear()
    $board.Orders.Enqueue($(if ($Order -is [string]) { $Order } else { ConvertTo-Json $Order -Compress }))
    Wait-Until { $board.Done.Count } $Seconds 'an answer'
    $text = $null
    [void] $board.Done.TryDequeue([ref] $text)
    ConvertFrom-Json $text
}

# Waits for the next question. An order that is given earlier may go to a helper that was stopped while
# it was waiting for one, and the real board cannot tell either.
function Wait-Question {
    $board.Calls.Clear()
    Wait-Until { $board.Calls.Count } 6 'a question'
}

function Open-App($App = 'Steam Big Picture', $Seconds = 6) {
    Send-Order @{ id = '7'; cmd = 'open'; host = 'seat1'; app = $App } $Seconds
}

# ------------------------------------------------------- Tests

function Wait-Until([scriptblock] $Condition, $Seconds, $What) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (& $Condition)) {
        if ($clock.Elapsed.TotalSeconds -gt $Seconds) { throw "$What did not come within $Seconds s" }
        Start-Sleep -Milliseconds 30
    }
}

function Assert-Equal($Is, $Expected) {
    $is, $should = "$($Is -join "`n")", "$($Expected -join "`n")"
    if ($is -cne $should) { throw "expected:`n$should`nbut it is:`n$is" }
}

function Assert-Match($Is, $Pattern) {
    if ("$Is" -cnotmatch $Pattern) { throw "expected something like:`n$Pattern`nbut it is:`n$Is" }
}

function Get-Journal { @(Get-Content "$env:STATE/journal" -ErrorAction SilentlyContinue) }

# The journal without the numbers of the processes.
function Get-Story { (Get-Journal) -replace ' \d+$' -join ', ' }

function Get-LogText { Get-Content "$env:LOCALAPPDATA/Polyseat/helper.log" -Raw -ErrorAction SilentlyContinue }

function Get-Argument($Id) { Get-Content "$env:STATE/moonlight/$Id/args" }

# As the owner does it.
function Install-FromBoard {
    Invoke-Expression (Invoke-RestMethod "http://127.0.0.1:$port/helper/windows.ps1?code=K7QF3MXN")
}

# A Moonlight that somebody has started by hand, and that shows a stream.
function Start-ByHand([string[]] $Arguments) {
    $start = @{ FilePath = "$env:STATE/Moonlight.exe" }
    if ($Arguments) { $start.ArgumentList = $Arguments }
    $process = Start-Process @start -PassThru
    Wait-Until { (Get-FakeMoonlight | Where-Object Id -EQ $process.Id).Title -like '* - Moonlight' } 3 'the stream'
    $process
}

$failed = 0
function Test([string] $Name, [scriptblock] $Body) {
    if ($Name -notlike $Only) { return }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $env:STATE = "/tmp/test-$([Guid]::NewGuid().ToString('N').Substring(0, 8))"
    # Users have names like this one.
    $env:LOCALAPPDATA = "$env:STATE/M$([char] 0xFC)ller"
    $env:ProgramFiles = "$env:STATE/programs"
    [void] (New-Item "$env:STATE/moonlight", $env:LOCALAPPDATA, $env:ProgramFiles -ItemType Directory)
    Set-Content "$env:STATE/Moonlight.exe" $moonlight
    chmod +x "$env:STATE/Moonlight.exe"
    Set-Content "$env:STATE/behaviour" 'streams'
    Set-Content "$env:STATE/installed" $env:STATE
    $board.Orders = [Collections.Concurrent.ConcurrentQueue[string]]::new()
    $board.Done = [Collections.Concurrent.ConcurrentQueue[string]]::new()
    $board.Calls = [Collections.Concurrent.ConcurrentQueue[object]]::new()
    $board.Mode = 'normal'
    $board.Script = $source.Replace('@BOARD@', "http://127.0.0.1:$port").Replace('@KEY@', $key)
    Start-Board
    try {
        & $Body
        '{0,6:n1} s  ok    {1}' -f $clock.Elapsed.TotalSeconds, $Name
    } catch {
        $script:failed++
        '{0,6:n1} s  FAIL  {1}' -f $clock.Elapsed.TotalSeconds, $Name
        "$_`n$($_.ScriptStackTrace)`n--- log`n$(Get-LogText)--- errors`n$(Get-Content "$env:STATE/err" -Raw -ErrorAction SilentlyContinue)" -replace '(?m)^', '          '
    } finally {
        Get-Line | Where-Object Line -Match "helper.ps1' -Run|/Moonlight.exe" | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
        Stop-Board
        Remove-Item $env:STATE -Recurse -Force
    }
}

$env:TESTS = $PSCommandPath
$source = Get-Content "$PSScriptRoot/windows.ps1" -Raw
# For the functions alone. A variable that does not exist is an error then, which finds typing mistakes.
$functions = { Set-StrictMode -Version 1; $ErrorActionPreference = 'Stop'; . "$PSScriptRoot/windows.ps1" }

Test 'file: Windows PowerShell can read it' {
    $errors = $null
    [void] [Management.Automation.Language.Parser]::ParseInput($source, [ref] $null, [ref] $errors)
    Assert-Equal $errors @()
    if ($source -match '[^\x20-\x7E\n]') { throw 'there is something else than ASCII, a tab or a return in it' }
    # Whatever the board puts there must not come up a second time.
    Assert-Equal ([regex]::Matches($source, '@[A-Z]+@').Value) '@BOARD@', '@KEY@'
    if ($source.Length -gt 60000) { throw 'the helper reads at most 64 KB' }
}

Test 'file: nothing happens when it is loaded' {
    Assert-Equal (. $functions) ''
    Assert-Equal (Get-ChildItem $env:LOCALAPPDATA) @()
    Assert-Equal $board.Calls.Count 0
}

Test 'orders: only names get through' {
    . $functions
    $read = { param($order) Read-Order (ConvertTo-Json $order) }
    foreach ($name in 'seat1', 'SEAT-1.example.net', '10.0.0.5', '10.0.0.5:47989', '[fd00::5]:47989',
        '2B6A1C0E-11f5-4d3a-9b0c-7D8E9FA0B1C2', 'Polyseat seat1') {
        Assert-Equal (& $read @{ id = '1'; cmd = 'open'; host = $name; app = 'x' }).Problem ''
    }
    # The last one is no K but the sign for Kelvin, which counts as one if case does not matter.
    foreach ($name in '', ' ', '-seat1', '--quit-after', 'seat1"', 'seat1\', "seat1`n", "seat`t1", 'a&b', '$(x)',
        ('a' * 254), "$([char] 0x212A)seat") {
        Assert-Match (& $read @{ id = '1'; cmd = 'open'; host = $name; app = 'x' }).Problem 'Host'
    }
    $snowman, $horse, $umlaut = [char] 0x2603, [char]::ConvertFromUtf32(0x1F434), [char] 0xFC
    foreach ($name in 'Steam Big Picture', "Baldur's Gate 3 (DX11)", "M${umlaut}ller & Co. 100% $snowman $horse", '$(x) `x` ;| <a>') {
        $order = & $read @{ id = '1'; cmd = 'open'; host = 'a'; app = $name }
        Assert-Equal $order.Problem ''
        Assert-Equal $order.App $name
    }
    foreach ($name in '', ' x', '-x', 'a"b', 'a\', "a`n", "a`0b", "a$([char] 0x9B)b", ('a' * 201)) {
        Assert-Match (& $read @{ id = '1'; cmd = 'open'; host = 'a'; app = $name }).Problem 'App'
    }
    foreach ($command in 'quit', 'OPEN', 'Leave', '', "leave`n", "front`n") {
        Assert-Match (& $read @{ id = '1'; cmd = $command; host = 'a'; app = 'x' }).Problem 'Auftrag'
    }
    foreach ($command in 'front', 'leave') { Assert-Equal (& $read @{ id = '1'; cmd = $command }).Problem '' }
    foreach ($text in '{}', '{"id":""}', '{"id":"1 2","cmd":"leave"}', '{"id":{"a":1},"cmd":"leave"}', '[]', '7', '<html>') {
        $refused = try { [void] (Read-Order $text); $false } catch { $true }
        if (-not $refused) { throw "this is no order: $text" }
    }
}

Test 'Moonlight: is found, the nearest first' {
    . $functions
    $places = [ordered] @{
        'own'       = "$env:STATE/elsewhere/Moonlight.exe"
        'installed' = "$env:STATE/setup/Moonlight.exe"
        'programs'  = "$env:ProgramFiles/Moonlight Game Streaming/Moonlight.exe"
        'user'      = "$env:LOCALAPPDATA/Programs/Moonlight Game Streaming/Moonlight.exe"
        'user, old' = "$env:LOCALAPPDATA/Moonlight Game Streaming/Moonlight.exe"
        'path'      = "$env:STATE/path/Moonlight.exe"
    }
    foreach ($path in $places.Values) { [void] (New-Item $path -Force) }
    chmod +x $places.path
    $before = $env:PATH
    $env:PATH = "$env:STATE/path:$before"
    Set-Content "$env:STATE/installed" "$env:STATE/setup"
    [void] (New-Item $Helper.Folder -ItemType Directory)
    Set-Content $Helper.Own " `"$($places.own)`" "
    foreach ($place in $places.Keys) {
        Assert-Equal (Find-Moonlight).Replace('\', '/') $places[$place]
        Remove-Item $places[$place]
        if ($place -eq 'own') {
            # Written down, but not there: that is a mistake somebody has to know about.
            $why = try { Find-Moonlight } catch { "$_" }
            Assert-Match $why 'moonlight.txt steht kein Pfad'
            Remove-Item $Helper.Own
        }
    }
    $why = try { Find-Moonlight } catch { "$_" }
    Assert-Match $why 'nicht zu finden.*moonlight.txt'
    $env:PATH = $before
    # One that runs shows where it is.
    [void] (Start-ByHand)
    Assert-Equal (Find-Moonlight) "$env:STATE/Moonlight.exe"
}

Test 'Moonlight: whether it would quit the game' {
    . $functions
    $asks = { param($command) Test-QuitsGame ([pscustomobject] @{ Command = $command; Path = "$env:STATE/Moonlight.exe" }) }
    foreach ($setting in $false, $true) {
        if ($setting) { Set-Content "$env:STATE/quits" '' }
        Assert-Equal (& $asks 'Moonlight.exe') $setting
        Assert-Equal (& $asks 'Moonlight.exe stream "a" "b"') $setting
        Assert-Equal (& $asks 'Moonlight.exe stream "a" "b" --no-quit-after') $false
        Assert-Equal (& $asks 'Moonlight.exe stream --quit-after "a" "b"') $true
    }
    # The setting of a portable Moonlight is a file, so the real function can be asked for that.
    Remove-Item alias:Get-QuitSetting
    . $functions
    [void] (New-Item "$env:STATE/portable.dat")
    Assert-Equal (Get-QuitSetting $env:STATE) $false
    [void] (New-Item "$env:STATE/Moonlight Game Streaming Project" -ItemType Directory)
    foreach ($value in 'false', 'true') {
        Set-Content "$env:STATE/Moonlight Game Streaming Project/Moonlight.ini" "[General]`nfps=60`nquitAppAfter=$value"
        Assert-Equal (Get-QuitSetting $env:STATE) ($value -eq 'true')
    }
    Set-Alias Get-QuitSetting Fake-Get-QuitSetting -Scope Global
}

Test 'log: stays small, and one entry is one line' {
    . $functions
    [void] (New-Item $Helper.Folder -ItemType Directory)
    Add-LogLine "one`r`n2026-01-01 00:00:00 two"
    Assert-Match (Get-LogText) '\A\d{4}-\d\d-\d\d \d\d:\d\d:\d\d one 2026-01-01 00:00:00 two\r?\n\z'
    foreach ($n in 1..260) { Add-LogLine ('x' * 1000) }
    $sizes = Get-ChildItem $Helper.Folder | Sort-Object Name | ForEach-Object Length
    Assert-Equal $sizes.Count 2
    if (($sizes | Measure-Object -Sum).Sum -gt 210KB) { throw "too much: $sizes" }
    # No place to write is no reason to stop.
    Remove-Item $Helper.Folder -Recurse
    Add-LogLine 'nowhere'
}

Test 'setup: one line installs it, and it reports for work' {
    $said = Install-FromBoard
    Assert-Equal $said @(
        'Fertig. Das Polyseat-Board kann Moonlight auf diesem PC jetzt starten und beenden.'
        'Wieder entfernen:'
        "  powershell -ExecutionPolicy RemoteSigned -File `"$env:LOCALAPPDATA\Polyseat\helper.ps1`" -Remove"
    )
    Assert-Equal (Get-Content "$env:LOCALAPPDATA/Polyseat/helper.ps1" -Raw) $board.Script
    Assert-Equal @(Get-FakeHelper).Count 1
    # The code is good once, so the copy for the disk is fetched with the key.
    $first = @($board.Calls)[0, 1]
    Assert-Equal $first.Path '/helper/windows.ps1?code=K7QF3MXN', '/helper/windows.ps1'
    Assert-Equal $first.Key '', "Bearer $key"
    Wait-Question
    Wait-Question
    $calls = @($board.Calls)
    Assert-Equal ($calls.Path | Select-Object -Unique) '/api/helper/next?v=2'
    Assert-Equal ($calls.Key | Select-Object -Unique) "Bearer $key"
    Assert-Match (Get-LogText) 'Verbunden mit http://127'
}

Test 'setup: says what is missing' {
    Set-Content "$env:STATE/installed" ''
    Assert-Match ((Install-FromBoard) -join ' ') 'Fertig.*Nur eins fehlt noch: Moonlight ist auf diesem PC nicht zu finden'
    # The path in it has an umlaut, which has to come back as one.
    Assert-Match (Open-App).error "nicht zu finden.*$env:LOCALAPPDATA"
}

Test 'setup: not without a board' {
    foreach ($script in $source, $board.Script.Replace('http://127.0.0.1', 'http://10.0.0.1'),
        $board.Script.Replace("'$key'", "'a b'"), $board.Script.Replace(":$port'", ":$port/x'")) {
        Assert-Match (Invoke-Expression $script) 'Das hat nicht geklappt: Dieses Skript muss vom Board kommen'
    }
    # Nobody there. The reason is what counts, not the call in which it came up.
    $gone = $board.Script.Replace(":$port", ':1')
    Assert-Match (Invoke-Expression $gone) '\ADas hat nicht geklappt: (?!Exception calling)'
    # Half a script would be worse than none.
    $script = $board.Script
    $board.Script += '#' * 70000
    Assert-Match (Invoke-Expression $script) 'zu lang'
    Assert-Equal @(Get-FakeHelper).Count 0
    if (Test-Path "$env:STATE/startup.lnk") { throw 'it has installed something' }
}

Test 'setup: a new one takes the place of the old one' {
    [void] (Install-FromBoard)
    $old = Get-FakeHelper
    $board.Script += "# newer`n"
    [void] (Install-FromBoard)
    $new = @(Get-FakeHelper)
    Assert-Equal $new.Count 1
    if ($new[0] -eq $old) { throw 'the old one still runs' }
    Assert-Match (Get-Content "$env:LOCALAPPDATA/Polyseat/helper.ps1" -Raw) '# newer'
    Wait-Question
    Assert-Equal (Open-App).ok $true
}

# If the two did not fit together, an old helper would go on, and the installer would not notice.
Test 'setup: a helper is recognized by the call that the shortcut makes' {
    [void] (Install-FromBoard)
    $call = '"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe" ' + (Get-Content "$env:STATE/startup.lnk")
    $lines = @{
        1001 = $call
        1002 = '"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe"'
        1003 = $call.Replace('-Run', '-Remove')
        1004 = $null
        $PID = $call
    }
    function Get-CimInstance {
        $lines.Keys | ForEach-Object { [pscustomobject] @{ ProcessId = $_; CommandLine = $lines[$_] } }
    }
    Remove-Item alias:Get-HelperProcess
    try {
        . $functions
        Assert-Equal (Get-HelperProcess) 1001
    } finally {
        Set-Alias Get-HelperProcess Fake-Get-HelperProcess -Scope Global
    }
}

Test 'setup: there is only ever one' {
    [void] (Install-FromBoard)
    $first = Get-FakeHelper
    Start-FakeEntry "$env:STATE/startup.lnk"
    Wait-Until { @(Get-FakeHelper).Count -eq 2 } 5 'a second helper'
    Wait-Until { @(Get-FakeHelper).Count -eq 1 } 10 'the end of it'
    Assert-Equal (Get-FakeHelper) $first
    # One that was stopped by force does not stand in the way of the next.
    Stop-Process -Id $first -Force
    Start-FakeEntry "$env:STATE/startup.lnk"
    Wait-Question
    Assert-Equal (Open-App).ok $true
}

Test 'setup: leaves nothing behind' {
    [void] (Install-FromBoard)
    $stream = Start-ByHand
    $said = pwsh -NoProfile -Command ". '$env:TESTS' -Fakes; & '$env:LOCALAPPDATA/Polyseat/helper.ps1' -Remove"
    Assert-Equal $said 'Entfernt. Moonlight bleibt, wie es ist.'
    Assert-Equal @(Get-FakeHelper).Count 0
    Assert-Equal (Get-ChildItem $env:LOCALAPPDATA) @()
    if (Test-Path "$env:STATE/startup.lnk") { throw 'the shortcut is still there' }
    if ($stream.HasExited) { throw 'Moonlight is gone' }
}

Test 'open: Moonlight gets exactly the names' {
    [void] (Install-FromBoard)
    $horse, $umlaut = [char]::ConvertFromUtf32(0x1F434), [char] 0xFC
    foreach ($name in 'Steam Big Picture', "Baldur's Gate 3 (DX11)", "M${umlaut}ller  & Co. 100%PATH% $horse", '$(touch x) `id` ;|<a> --quit-after') {
        $answer = Open-App $name
        Assert-Equal (ConvertTo-Json $answer -Compress) '{"id":"7","ok":true,"error":""}'
        $shown = @(Get-FakeMoonlight)
        Assert-Equal $shown.Count 1
        Assert-Equal (Get-Argument $shown[0].Id) 'stream', 'seat1', $name, '--no-quit-after'
        Assert-Equal (Get-Content "$env:STATE/moonlight/$($shown[0].Id)/cwd") $env:STATE
        Assert-Equal (Get-Journal)[-1] "show $($shown[0].Id)"
    }
    # Each one ends before the next begins.
    Assert-Match (Get-Story) '^alt, start, show, alt, close, end, start, show, alt, close, end, start, show, '
}

Test 'open: takes over from a stream that was started by hand' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'list'
    $stream = Start-ByHand
    Set-Content "$env:STATE/behaviour" 'streams'
    Assert-Equal (Open-App).ok $true
    # The other one is back at its list of hosts and may stay.
    Assert-Equal (Get-FakeMoonlight | Where-Object Id -EQ $stream.Id).Title 'Moonlight'
    Assert-Equal (Get-Story) 'start, alt, close, start, show'
}

Test 'open: a question on the screen is reported in time' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'asks'
    $clock = [Diagnostics.Stopwatch]::StartNew()
    # The board does not wait any longer than this.
    $answer = Open-App 'Steam' 20
    Assert-Equal $answer.ok $false
    Assert-Match $answer.error 'zeigt aber noch keinen Stream'
    if ($clock.Elapsed.TotalSeconds -lt 15) { throw 'it did not wait long enough' }
    # It may still be answered there, so it has to be seen. The next order clears it away.
    Assert-Equal @(Get-FakeMoonlight).Count 1
    Assert-Equal (Get-Story) 'alt, start, show'
    Assert-Equal (Send-Order @{ id = '8'; cmd = 'leave' }).ok $true
    Assert-Equal @(Get-FakeMoonlight).Count 0
}

Test 'open: a Moonlight that ends at once is reported' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'exits'
    $answer = Open-App
    Assert-Equal $answer.ok $false
    Assert-Match $answer.error 'gleich wieder beendet'
}

Test 'front: shows what runs, as it is' {
    [void] (Install-FromBoard)
    $stream = Start-ByHand
    Assert-Equal (ConvertTo-Json (Send-Order @{ id = '8'; cmd = 'front' }) -Compress) '{"id":"8","ok":true,"error":""}'
    Assert-Equal (Get-Journal)[-1] "show $($stream.Id)"
    Assert-Equal (Get-Story) 'start, show'
    if ($stream.HasExited) { throw 'Moonlight is gone' }
}

Test 'front: says so if there is no stream' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'asks'
    [void] (Start-Process "$env:STATE/Moonlight.exe" -PassThru)
    Wait-Until { Get-FakeMoonlight } 3 'Moonlight'
    $answer = Send-Order @{ id = '8'; cmd = 'front' }
    Assert-Equal $answer.ok $false
    Assert-Match $answer.error 'gerade keinen Stream'
    Assert-Equal (Get-Story) 'start'
}

Test 'leave: closes the window and nothing else' {
    [void] (Install-FromBoard)
    Assert-Equal (ConvertTo-Json (Send-Order @{ id = '8'; cmd = 'leave' }) -Compress) '{"id":"8","ok":true,"error":""}'
    Assert-Equal (Get-Story) ''
    [void] (Open-App)
    Assert-Equal (Send-Order @{ id = '9'; cmd = 'leave' }).ok $true
    Assert-Equal @(Get-FakeMoonlight).Count 0
    # It ended by itself, which is how the host hears of it.
    Assert-Equal (Get-Story) 'alt, start, show, close, end'
}

Test 'leave: a list of hosts is not a stream' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'asks'
    $list = Start-Process "$env:STATE/Moonlight.exe" -PassThru
    Wait-Until { Get-FakeMoonlight } 3 'Moonlight'
    Assert-Equal (Send-Order @{ id = '8'; cmd = 'leave' }).ok $true
    Assert-Equal (Get-Story) 'start'
    if ($list.HasExited) { throw 'Moonlight is gone' }
}

Test 'leave: one that would quit the game is not asked to close' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/quits" ''
    [void] (Start-ByHand)
    Assert-Equal (Send-Order @{ id = '8'; cmd = 'leave' }).ok $true
    Assert-Equal @(Get-FakeMoonlight).Count 0
    Assert-Equal (Get-Story) 'start'
    # Ours is told on its command line not to, whatever the setting says.
    [void] (Open-App)
    Assert-Equal (Send-Order @{ id = '9'; cmd = 'leave' }).ok $true
    Assert-Equal (Get-Story) 'start, alt, start, show, close, end'
}

Test 'leave: one that does not react is stopped' {
    [void] (Install-FromBoard)
    Set-Content "$env:STATE/behaviour" 'stubborn'
    [void] (Start-ByHand)
    Assert-Equal (Send-Order @{ id = '8'; cmd = 'leave' } 12).ok $true
    Assert-Equal @(Get-FakeMoonlight).Count 0
    Assert-Equal (Get-Story) 'start, close'
}

Test 'leave: one that cannot be stopped is reported' {
    . $functions
    Set-Content "$env:STATE/behaviour" 'stubborn'
    [void] (Start-ByHand)
    # As if it had been started as administrator.
    function Stop-Process { }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $why = try { Close-Stream } catch { "$_" }
    Assert-Equal $why 'Moonlight reagiert nicht'
    # An open still has to get its own answer out before the board gives up.
    if ($clock.Elapsed.TotalSeconds -gt 13) { throw 'that took too long' }
}

Test 'board: nonsense is refused and changes nothing' {
    [void] (Install-FromBoard)
    $answer = Send-Order @{ id = '1'; cmd = 'open'; host = '--quit-after'; app = 'x' }
    Assert-Equal $answer.ok $false
    Assert-Match $answer.error 'Host'
    Assert-Match (Send-Order @{ id = '2'; cmd = 'open'; host = 'a'; app = 'x" & calc "' }).error 'App'
    Assert-Match (Send-Order @{ id = '3'; cmd = 'quit' }).error 'Auftrag'
    $board.Orders.Enqueue('{"id":"no number at all!","cmd":"leave"}')
    $board.Orders.Enqueue('<html>')
    # It gets over that, and the next order is as good as any.
    Assert-Equal (Open-App 'Steam' 15).ok $true
    Assert-Equal (Get-Story) 'alt, start, show'
}

Test 'board: one that was away is found again' {
    [void] (Install-FromBoard)
    Wait-Until { Get-LogText } 5 'the first contact'
    Stop-Board
    Start-Sleep 9
    Start-Board
    Assert-Equal (Open-App 'Steam' 20).ok $true
    # From then on everything is as quick as before.
    Assert-Equal (Open-App 'Steam' 4).ok $true
    # One line for all the tries that failed.
    $log = Get-LogText
    Assert-Match $log '(?s)Verbunden mit.*Nicht verbunden.*Verbunden mit.*open seat1 Steam: ok'
    Assert-Equal ([regex]::Matches($log, 'Nicht verbunden').Count) 1
}

# How often the helper asks a board that does not do what it should, and whether it recovers.
function Test-Trouble($Mode, $Most, $Seconds) {
    [void] (Install-FromBoard)
    Wait-Question
    $board.Mode = $Mode
    Wait-Question
    Start-Sleep $Seconds
    if ($board.Calls.Count -gt $Most) { throw "$($board.Calls.Count) questions in $Seconds s" }
    $board.Mode = 'normal'
    Assert-Equal (Open-App 'Steam' 20).ok $true
}

Test 'board: one that does not hold a question is not asked all the time' { Test-Trouble 'empty' 5 7 }
# At 0, 2, 6 and 14 s.
Test 'board: one that refuses is asked less and less often' { Test-Trouble 'forbidden' 3 11 }
Test 'board: one that does not know the helper is asked less and less often' {
    Test-Trouble 'unknown' 3 11
    Assert-Match (Get-LogText) 'Nicht verbunden: Das Board kennt diesen PC nicht mehr'
}
Test 'board: one that sends a page is asked less and less often' { Test-Trouble 'page' 3 11 }
Test 'board: one that sends too much is asked less and less often' { Test-Trouble 'endless' 3 11 }
Test 'board: one that sends the helper elsewhere is asked less and less often' { Test-Trouble 'moved' 3 11 }

Get-Job | Remove-Job -Force
if ($failed) { "$failed failed"; exit 1 }
