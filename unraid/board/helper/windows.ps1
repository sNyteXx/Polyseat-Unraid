# Opens and leaves Moonlight on this PC when the Polyseat board asks for it.
#
# The board serves this file with its own address and a key for this PC filled in. Called without a
# switch it installs itself for the current user: a copy in %LOCALAPPDATA%\Polyseat, and a shortcut
# in the Startup folder that keeps the copy running, out of sight. README.md has the rest.
#
# It has to work in Windows PowerShell 5.1. It is plain ASCII because 5.1 takes both files and
# downloads for something else than UTF-8, so what it says does without umlauts.
param(
    # What the shortcut uses: stay, and wait for orders.
    [switch] $Run,
    # Stop, and take away everything that was installed.
    [switch] $Remove
)

$Helper = @{
    Board   = '@BOARD@'
    # It is good for these orders and for nothing else on the board.
    Key     = '@KEY@'
    # Tells the board which orders this one understands.
    Version = 2
    Folder  = "$env:LOCALAPPDATA\Polyseat"
    Mutex   = 'Local\Polyseat-Helper'
}
$Helper.Script = "$($Helper.Folder)\helper.ps1"
$Helper.Log = "$($Helper.Folder)\helper.log"
# For a Moonlight that is not found: a file with one line, the path of its Moonlight.exe.
$Helper.Own = "$($Helper.Folder)\moonlight.txt"

# ------------------------------------------------------- What only Windows has
#
# The tests put something else in place of these.

# The Moonlights of this user: process, title of the window, command line, and path.
function Get-Moonlight {
    $session = (Get-Process -Id $PID).SessionId
    foreach ($process in Get-Process -Name Moonlight -ErrorAction SilentlyContinue) {
        if ($process.SessionId -ne $session) { continue }
        $id = $process.Id
        $more = Get-CimInstance Win32_Process -Filter "ProcessId = $id" -ErrorAction SilentlyContinue
        [pscustomobject] @{
            Id      = $id
            Title   = [string] $process.MainWindowTitle
            Command = [string] $more.CommandLine
            Path    = [string] $more.ExecutablePath
        }
    }
}

# Does what a click on the X does. Moonlight ends the stream and says goodbye to the host.
function Close-Window([int] $Id) {
    $process = Get-Process -Id $Id -ErrorAction SilentlyContinue
    if ($process) { [void] $process.CloseMainWindow() }
}

# Where the installer has put Moonlight, if it says so.
function Get-InstallFolder {
    $list = 'Microsoft\Windows\CurrentVersion\Uninstall\*'
    $keys = "HKCU:\Software\$list", "HKLM:\Software\$list", "HKLM:\Software\WOW6432Node\$list"
    Get-ItemProperty $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -like 'Moonlight*' -and $_.InstallLocation } |
        ForEach-Object { $_.InstallLocation }
}

# Moonlight's own setting "quit the app on the host after the stream", for a Moonlight in $Folder.
function Get-QuitSetting([string] $Folder) {
    $name = 'Moonlight Game Streaming Project\Moonlight'
    if (Test-Path -LiteralPath "$Folder\portable.dat") {
        $ini = Get-Content -LiteralPath "$Folder\$name.ini" -ErrorAction SilentlyContinue
        return [bool] (@($ini) -match '^quitAppAfter=true')
    }
    $settings = Get-ItemProperty "HKCU:\Software\$name" -ErrorAction SilentlyContinue
    return $settings.quitAppAfter -eq 'true'
}

# A press of Alt, which Windows takes for the user: a screen that has only gone dark comes back, and
# for a moment another window may come to the front. A program in the background may not do that
# otherwise. If the PC is locked neither works, and the stream has to do without.
function Send-Alt {
    try { (New-Object -ComObject WScript.Shell).SendKeys('%') } catch { Write-Verbose "$_" }
}

# To the front, and out of the taskbar if it is there. AppActivate alone would leave it minimized.
function Show-Window([int] $Id) {
    $small = $false
    try {
        $user32 = Add-Type -Namespace Polyseat -Name User32 -PassThru -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
[DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int how);
'@
        $window = (Get-Process -Id $Id).MainWindowHandle
        # The press of Alt would reach the game.
        if ($user32::GetForegroundWindow() -eq $window) { return }
        $small = $user32::IsIconic($window)
    } catch { Write-Verbose "$_" }
    Send-Alt
    # 9: as large as it was before.
    if ($small) { [void] $user32::ShowWindowAsync($window, 9) }
    try { [void] (New-Object -ComObject WScript.Shell).AppActivate($Id) } catch { Write-Verbose "$_" }
}

function Get-StartEntry {
    [Environment]::GetFolderPath('Startup') + '\Polyseat Helper.lnk'
}

# Minimized, because Windows Terminal takes over every console that is not, and does not let
# PowerShell hide it.
function New-StartEntry([string] $Path, [string] $Arguments) {
    $entry = (New-Object -ComObject WScript.Shell).CreateShortcut($Path)
    $entry.TargetPath = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $entry.Arguments = $Arguments
    $entry.WindowStyle = 7
    $entry.Description = 'Opens Moonlight when the Polyseat board asks for it'
    $entry.Save()
}

# What Windows does with it at the next sign-in.
function Start-Entry([string] $Path) {
    Invoke-Item -LiteralPath $Path
}

# The helpers that run, this process aside.
function Get-HelperProcess {
    Get-CimInstance Win32_Process -Filter "Name = 'powershell.exe'" |
        Where-Object { $_.ProcessId -ne $PID } |
        Where-Object { "$($_.CommandLine)".Contains("$($Helper.Script)`" -Run") } |
        ForEach-Object { $_.ProcessId }
}

# ------------------------------------------------------- Moonlight

# A path from the registry may lead to a drive that is not there, or be none at all.
function Test-File([string] $Path) {
    $Path -and (Test-Path -LiteralPath $Path -PathType Leaf -ErrorAction SilentlyContinue)
}

function Find-Moonlight {
    if (Test-File $Helper.Own) {
        # UTF-8 is what Notepad writes.
        $path = "$(Get-Content -LiteralPath $Helper.Own -TotalCount 1 -Encoding UTF8)".Trim().Trim('"')
        if (Test-File $path) { return $path }
        throw "In $($Helper.Own) steht kein Pfad zu Moonlight.exe"
    }
    $folders = @(Get-InstallFolder)
    foreach ($base in $env:ProgramFiles, "$env:LOCALAPPDATA\Programs", $env:LOCALAPPDATA) {
        $folders += "$base\Moonlight Game Streaming"
    }
    # The one that runs comes first. It may be one that nobody has installed.
    $paths = @(Get-Moonlight | ForEach-Object { $_.Path })
    $paths += $folders | ForEach-Object { "$_\Moonlight.exe" }
    foreach ($path in $paths) {
        if (Test-File $path) { return $path }
    }
    $command = Get-Command Moonlight.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($command) { return @($command)[0].Path }
    throw "Moonlight ist auf diesem PC nicht zu finden. Sein Pfad kann in $($Helper.Own) stehen"
}

function Start-Moonlight([string] $Path, [string] $Arguments) {
    $program = Get-Item -LiteralPath $Path
    $start = New-Object Diagnostics.ProcessStartInfo $program.FullName, $Arguments
    # A portable Moonlight looks for its settings where it is started.
    $start.WorkingDirectory = $program.DirectoryName
    $start.UseShellExecute = $false
    [void] [Diagnostics.Process]::Start($start)
}

# The Moonlights that show a stream or are on their way to one. A Moonlight that only shows its list
# of hosts is none of our business. The window of a stream is called "<host> - Moonlight".
function Get-Stream {
    Get-Moonlight | Where-Object { $_.Title -like '* - Moonlight' -or $_.Command -match '\sstream\s' }
}

# Whether this Moonlight would quit the game when its stream ends. Ours never do.
function Test-QuitsGame($Moonlight) {
    if ($Moonlight.Command -match '\s--no-quit-after\b') { return $false }
    if ($Moonlight.Command -match '\s--quit-after\b') { return $true }
    return $Moonlight.Path -and (Get-QuitSetting (Split-Path $Moonlight.Path))
}

# Ends the picture and leaves the game running on the host, where another screen can go on with it.
function Close-Stream {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    foreach ($stream in @(Get-Stream)) {
        # Whoever is stopped by force cannot quit the game either.
        if (Test-QuitsGame $stream) { Stop-Moonlight $stream.Id } else { Close-Window $stream.Id }
    }
    while (($left = @(Get-Stream)).Count) {
        if ($clock.Elapsed.TotalSeconds -gt 9) { throw 'Moonlight reagiert nicht' }
        if ($clock.Elapsed.TotalSeconds -gt 6) { $left | ForEach-Object { Stop-Moonlight $_.Id } }
        Start-Sleep -Milliseconds 300
    }
}

# By force. It may have gone by itself in the meantime.
function Stop-Moonlight([int] $Id) {
    Stop-Process -Id $Id -Force -ErrorAction SilentlyContinue
}

# Ends whatever stream is there and shows this one. The board waits 20 s for the answer, so this
# gives up before that, but leaves Moonlight alone: it may only need a little longer.
function Open-Stream([string] $HostName, [string] $App) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $path = Find-Moonlight
    Send-Alt
    Close-Stream
    # The patterns in Read-Order let neither a quote nor a backslash through, which are the two
    # characters that could end an argument early.
    Start-Moonlight $path "stream `"$HostName`" `"$App`" --no-quit-after"
    $started = $clock.Elapsed
    while ($clock.Elapsed.TotalSeconds -lt 17) {
        Start-Sleep -Milliseconds 300
        $streams = @(Get-Stream)
        $shown = @($streams | Where-Object { $_.Title -like '* - Moonlight' })
        if ($shown.Count) {
            Show-Window $shown[0].Id
            return
        }
        if (-not $streams.Count -and ($clock.Elapsed - $started).TotalSeconds -gt 3) {
            throw 'Moonlight hat sich gleich wieder beendet'
        }
    }
    # It asks whether to quit another game, wants to be paired, or cannot reach the host. Its window
    # says which, but not to other programs.
    Show-Window $streams[0].Id
    throw 'Moonlight ist offen, zeigt aber noch keinen Stream. Der Grund steht dort auf dem Bildschirm'
}

# Brings the stream that runs to the front, as it is.
function Show-Stream {
    $shown = @(Get-Stream | Where-Object { $_.Title -like '* - Moonlight' })
    if (-not $shown.Count) { throw 'Moonlight zeigt hier gerade keinen Stream' }
    Show-Window $shown[0].Id
}

# ------------------------------------------------------- The board

# What has gone wrong, without PowerShell's own words about the call it happened in.
function Get-Reason($Failure) {
    $Failure.Exception.GetBaseException().Message
}

function Add-LogLine([string] $Text) {
    try {
        $log = Get-Item -LiteralPath $Helper.Log -ErrorAction SilentlyContinue
        if ($log -and $log.Length -gt 100KB) {
            Move-Item -LiteralPath $Helper.Log "$($Helper.Log).old" -Force
        }
        $line = '{0:yyyy-MM-dd HH:mm:ss} {1}' -f (Get-Date), ($Text -replace '\s+', ' ')
        Add-Content -LiteralPath $Helper.Log $line -Encoding UTF8 -ErrorAction Stop
    } catch {
        # A full disk is no reason to stop working, and there is nobody to tell.
        Write-Verbose "$_"
    }
}

# Asks the board and returns the status and the text of its answer. Everything but success throws.
function Send-Request([string] $Method, [string] $Path, [int] $Seconds, [string] $Body) {
    $request = [Net.WebRequest]::Create($Helper.Board + $Path)
    $request.Method = $Method
    $request.Timeout = $request.ReadWriteTimeout = 1000 * $Seconds
    # The board is in the home network. Looking for a proxy only takes time.
    $request.Proxy = $null
    # After the laptop has slept, a connection that was kept would be a dead one.
    $request.KeepAlive = $false
    $request.AllowAutoRedirect = $false
    $request.Headers.Add('Authorization', "Bearer $($Helper.Key)")
    if ($Body) {
        $bytes = [Text.Encoding]::UTF8.GetBytes($Body)
        $request.ContentType = 'application/json'
        $request.ContentLength = $bytes.Length
        # Or it would ask first whether it may send them, and wait for an answer that nobody gives.
        $request.ServicePoint.Expect100Continue = $false
        $stream = $request.GetRequestStream()
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Close()
    }
    try {
        $response = $request.GetResponse()
    } catch [Net.WebException] {
        $response = $_.Exception.Response
        if ($response) {
            $status = [int] $response.StatusCode
            # Left open, two of these would block every further request.
            $response.Close()
            if ($status -eq 401) {
                throw 'Das Board kennt diesen PC nicht mehr. Der Helfer muss dort neu geholt werden'
            }
        }
        throw
    }
    try {
        if ([int] $response.StatusCode -ge 300) { throw 'Das Board schickt den Helfer woanders hin' }
        $reader = New-Object IO.StreamReader $response.GetResponseStream(), ([Text.Encoding]::UTF8)
        $text = New-Object char[] 65536
        $length = $reader.ReadBlock($text, 0, $text.Length)
        if ($length -eq $text.Length) { throw 'Die Antwort des Boards ist zu lang' }
        [pscustomobject] @{ Status = [int] $response.StatusCode; Text = New-Object string $text, 0, $length }
    } finally {
        $response.Close()
    }
}

# Takes an order apart. Nothing in it is ever run as code, and what does not look like the name of a
# host or of an app does not even become an argument. (\z, because $ would let a newline through.)
function Read-Order([string] $Text) {
    $order = ConvertFrom-Json $Text
    $read = @{
        Id      = "$($order.id)"
        Command = "$($order.cmd)"
        Host    = "$($order.host)"
        App     = "$($order.app)"
    }
    if ($read.Id -cnotmatch '\A[A-Za-z0-9_-]{1,64}\z') {
        throw 'Die Antwort des Boards ist nicht zu verstehen'
    }
    $opens = $read.Command -ceq 'open'
    $read.Problem = if (-not $opens -and $read.Command -cnotin 'front', 'leave') {
        'Diesen Auftrag kennt der Helfer nicht. Er sollte neu installiert werden'
    } elseif ($opens -and $read.Host -cnotmatch '\A[A-Za-z0-9\[][A-Za-z0-9 ._:\[\]-]{0,252}\z') {
        'Das ist kein Name eines Hosts'
    } elseif ($opens -and $read.App -cnotmatch '\A[^\p{Cc}\s"\\-][^\p{Cc}"\\]{0,199}\z') {
        'Das ist kein Name einer App'
    }
    return $read
}

function Invoke-Order($Order) {
    $problem = $Order.Problem
    if (-not $problem) {
        try {
            switch ($Order.Command) {
                'open' { Open-Stream $Order.Host $Order.App }
                'front' { Show-Stream }
                'leave' { Close-Stream }
            }
        } catch {
            $problem = Get-Reason $_
        }
    }
    $what = "$($Order.Command) $($Order.Host) $($Order.App)".Trim()
    Add-LogLine "$($what): $(if ($problem) { $problem } else { 'ok' })"
    $answer = [ordered] @{ id = $Order.Id; ok = -not $problem; error = "$problem" }
    try {
        [void] (Send-Request POST /api/helper/done -Seconds 5 -Body (ConvertTo-Json $answer -Compress))
    } catch {
        # The board gives up by itself, and a second try would come too late.
        Add-LogLine "Die Antwort kam nicht an: $(Get-Reason $_)"
    }
}

# Waits for orders until the process ends.
function Wait-Order {
    $connected = $null
    $pause = 0
    while ($true) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        try {
            # The board holds this for 25 s when there is nothing to do.
            $answer = Send-Request GET "/api/helper/next?v=$($Helper.Version)" -Seconds 40
            if (-not $connected) { Add-LogLine "Verbunden mit $($Helper.Board)" }
            $connected = $true
            if ($answer.Status -eq 200) {
                Invoke-Order (Read-Order $answer.Text)
                $pause = 0
            } elseif ($clock.Elapsed.TotalSeconds -ge 1) {
                $pause = 0
            } else {
                # A board that does not hold it must not keep this PC busy.
                $pause = 2
            }
        } catch {
            if ($connected -ne $false) { Add-LogLine "Nicht verbunden: $(Get-Reason $_)" }
            $connected = $false
            # The PC has slept, or is somewhere else. Never more than half a minute between two
            # tries, so that it is soon there again when the PC is.
            $pause = [Math]::Min(30, [Math]::Max(2, 2 * $pause))
        }
        Start-Sleep -Seconds $pause
    }
}

# ------------------------------------------------------- Setup

function Test-Running {
    $found = $null
    if (-not [Threading.Mutex]::TryOpenExisting($Helper.Mutex, [ref] $found)) { return $false }
    $found.Dispose()
    return $true
}

function Assert-Setup {
    # What the board has not filled in does not fit either. Only the tests get away without TLS.
    if ($Helper.Board -cnotmatch '\A(https://[A-Za-z0-9.-]+|http://127\.0\.0\.1)(:\d{1,5})?\z' -or
        $Helper.Key -cnotmatch '\A[A-Za-z0-9_-]{43}\z') {
        throw 'Dieses Skript muss vom Board kommen. So kennt es keine Adresse.'
    }
    if ($ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage') {
        throw 'Eine Richtlinie auf diesem PC verbietet PowerShell, was der Helfer braucht.'
    }
}

function Stop-Helper {
    foreach ($id in @(Get-HelperProcess)) {
        Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
        # Until it has really gone, the next one would find its place taken.
        Wait-Process -Id $id -Timeout 5 -ErrorAction SilentlyContinue
    }
}

function Install-Helper {
    Assert-Setup
    [void] (New-Item $Helper.Folder -ItemType Directory -Force)
    # The same file once more: a script that came through iex has no file to copy.
    $script = Send-Request GET /helper/windows.ps1 -Seconds 20
    Stop-Helper
    Set-Content -LiteralPath $Helper.Script $script.Text -Encoding Ascii -NoNewline
    # The policy counts for this one process only, and scripts from the internet stay forbidden.
    $call = '-NoProfile -ExecutionPolicy RemoteSigned -WindowStyle Hidden -File "{0}"' -f $Helper.Script
    $entry = Get-StartEntry
    New-StartEntry $entry "$call -Run"
    # Not started directly, so that what works now also works after the next sign-in.
    Start-Entry $entry
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Running)) {
        if ($clock.Elapsed.TotalSeconds -gt 20) {
            throw 'Der Helfer startet nicht. Vielleicht verbietet eine Richtlinie Skripte auf diesem PC.'
        }
        Start-Sleep -Milliseconds 300
    }
    Write-Output 'Fertig. Das Polyseat-Board kann Moonlight auf diesem PC jetzt starten und beenden.'
    try {
        [void] (Find-Moonlight)
    } catch {
        Write-Output "Nur eins fehlt noch: $(Get-Reason $_)."
    }
    Write-Output 'Wieder entfernen:'
    Write-Output "  powershell -ExecutionPolicy RemoteSigned -File `"$($Helper.Script)`" -Remove"
}

function Uninstall-Helper {
    Stop-Helper
    foreach ($path in (Get-StartEntry), $Helper.Folder) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
    }
    Write-Output 'Entfernt. Moonlight bleibt, wie es ist.'
}

function Start-Helper {
    Assert-Setup
    $mutex = New-Object Threading.Mutex $false, $Helper.Mutex
    try {
        $first = $mutex.WaitOne(0)
    } catch [Threading.AbandonedMutexException] {
        # The last one was stopped by force. The mutex is ours all the same.
        $first = $true
    }
    if (-not $first) { return }
    try { Wait-Order } finally { $mutex.ReleaseMutex() }
}

function Invoke-Helper([switch] $Run, [switch] $Remove) {
    $ErrorActionPreference = 'Stop'
    try {
        if ($Run) { Start-Helper } elseif ($Remove) { Uninstall-Helper } else { Install-Helper }
    } catch {
        $why = Get-Reason $_
        if ($Run) { Add-LogLine $why } else { Write-Output "Das hat nicht geklappt: $why" }
    }
}

# The tests load the functions with a dot, and do not want anything to happen yet.
if ($MyInvocation.InvocationName -ne '.') { Invoke-Helper -Run:$Run -Remove:$Remove }
