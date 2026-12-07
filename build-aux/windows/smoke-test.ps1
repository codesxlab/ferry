# Installs Ferry from the test installer in <dist> and checks it on a real Windows: the browser host registration, one
# instance only, a download handed over by the browser host, the program's version resource, and a clean uninstall.
# Screenshots and Ferry's error output go to <dist>. Used by .github/workflows/windows.yml.
param([string]$Dist = "dist")
$ErrorActionPreference = 'Stop'
$failures = [System.Collections.Generic.List[string]]::new()
function Fail([string]$what) { Write-Host "FAIL: $what"; $failures.Add($what) }
function Pass([string]$what) { Write-Host "ok: $what" }

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
function Screenshot([string]$name) {
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
    [System.Drawing.Graphics]::FromImage($bitmap).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    $bitmap.Save((Join-Path $Dist $name))
}

$setup = Get-ChildItem (Join-Path $Dist 'Ferry-Setup-*.exe') | Select-Object -First 1
Start-Process $setup.FullName -ArgumentList '/VERYSILENT', '/CURRENTUSER', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait
$exe = Join-Path $env:LOCALAPPDATA 'Programs\Ferry\bin\ferry.exe'
if (-not (Test-Path $exe)) { throw "not installed at $exe" }
Pass "installed at $exe"

# The program's own resources: version and icon.
$info = (Get-Item $exe).VersionInfo
if ($info.ProductName -eq 'Ferry') { Pass "version resource $($info.ProductVersion)" } else { Fail 'ferry.exe has no version resource' }

# The installer registered the browser host for Chrome and Firefox.
foreach ($browser in 'Google\Chrome', 'Mozilla') {
    $key = "HKCU:\Software\$browser\NativeMessagingHosts\io.github.codesxlab.ferry"
    $manifest = (Get-Item $key -ErrorAction SilentlyContinue).GetValue('')
    if (-not $manifest -or -not (Test-Path $manifest)) { Fail "no browser host for $browser"; continue }
    $path = (Get-Content $manifest -Raw | ConvertFrom-Json).path
    if ($path -eq $exe) { Pass "browser host for $browser -> $manifest" } else { Fail "host for $browser points at $path" }
}

function FerryProcesses { @(Get-Process ferry -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }) }

# First start: the window.
$app = Start-Process $exe -PassThru -RedirectStandardError (Join-Path $Dist 'ferry-stderr.txt')
Start-Sleep -Seconds 20
if ($app.HasExited) { Fail "Ferry exited with code $($app.ExitCode)" } else { Pass 'Ferry runs' }
Screenshot 'ferry-windows.png'

# A second start hands over to the first and ends.
$second = Start-Process $exe -PassThru -RedirectStandardError (Join-Path $Dist 'ferry-second-stderr.txt')
if ($second.WaitForExit(20000)) { Pass "second start ended (code $($second.ExitCode))" } else { Fail 'second start keeps running' }
Start-Sleep -Seconds 2
$count = (FerryProcesses).Count
if ($count -eq 1) { Pass 'one instance' } else { Fail "$count instances run" }

# The browser host, as Chrome starts it: a ping, then a download for the running app.
$psi = New-Object System.Diagnostics.ProcessStartInfo $exe, 'chrome-extension://ejkbckelbbhdpdjmbjboaagbgjflcboi/ --parent-window=0'
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$nativeHost = [System.Diagnostics.Process]::Start($psi)
function Send($message) {
    $body = [System.Text.Encoding]::UTF8.GetBytes(($message | ConvertTo-Json -Compress))
    $stream = $nativeHost.StandardInput.BaseStream
    $stream.Write([BitConverter]::GetBytes([uint32]$body.Length), 0, 4)
    $stream.Write($body, 0, $body.Length)
    $stream.Flush()
}
function ReadExactly([int]$count) {
    $buffer = New-Object byte[] $count
    $done = 0
    while ($done -lt $count) {
        $task = $nativeHost.StandardOutput.BaseStream.ReadAsync($buffer, $done, $count - $done)
        if (-not $task.Wait(20000) -or $task.Result -eq 0) { return $null }
        $done += $task.Result
    }
    return $buffer
}
function Receive {
    $length = ReadExactly 4
    if ($null -eq $length) { return $null }
    $body = ReadExactly ([BitConverter]::ToUInt32($length, 0))
    if ($null -eq $body) { return $null }
    return [System.Text.Encoding]::UTF8.GetString($body) | ConvertFrom-Json
}
Send @{ type = 'ping' }
$reply = Receive
if ($reply.ok) { Pass "browser host answers (version $($reply.version))" } else { Fail "browser host ping: $reply" }
Send @{ type = 'download'; url = 'https://example.com/ferry-smoke-test.bin'; filename = 'ferry-smoke-test.bin' }
$reply = Receive
if ($reply.ok) { Pass 'browser host took a download' } else { Fail "browser host download: $($reply.error)" }
$nativeHost.StandardInput.Close()
if (-not $nativeHost.WaitForExit(10000)) { Fail 'browser host keeps running'; $nativeHost.Kill() }
Start-Sleep -Seconds 6
$count = (FerryProcesses).Count
if ($count -eq 1) { Pass 'the download went to the running Ferry' } else { Fail "$count instances after the browser host" }
Screenshot 'ferry-windows-add.png'

# The MCP server (and through it the app's D-Bus interface): the download from the browser host is listed.
$psi = New-Object System.Diagnostics.ProcessStartInfo $exe, 'mcp'
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$mcp = [System.Diagnostics.Process]::Start($psi)
$mcp.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}')
$mcp.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
$mcp.StandardInput.WriteLine('{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_downloads","arguments":{}}}')
$mcp.StandardInput.Flush()
function ReadLineWithin([int]$ms) {
    $task = $mcp.StandardOutput.ReadLineAsync()
    if ($task.Wait($ms)) { return $task.Result } else { return $null }
}
$hello = ReadLineWithin 20000
$listed = ReadLineWithin 20000
$mcp.StandardInput.Close()
if (-not $mcp.WaitForExit(10000)) { $mcp.Kill() }
if ($hello -match '"serverInfo"') { Pass 'MCP server answers' } else { Fail "MCP initialize: $hello" }
if ($listed -match 'ferry-smoke-test\.bin') { Pass 'MCP lists the download (D-Bus interface works)' } else { Fail "MCP list: $listed" }

# Ends Ferry and the session bus, then uninstalls.
FerryProcesses | Stop-Process -Force
$uninstaller = Join-Path $env:LOCALAPPDATA 'Programs\Ferry\unins000.exe'
Start-Process $uninstaller -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait
Start-Sleep -Seconds 5
if (Test-Path 'HKCU:\Software\Google\Chrome\NativeMessagingHosts\io.github.codesxlab.ferry') { Fail 'browser host left after uninstall' } else { Pass 'browser host removed' }
if (Test-Path $exe) { Fail 'ferry.exe left after uninstall' } else { Pass 'uninstalled' }

foreach ($log in 'ferry-stderr.txt', 'ferry-second-stderr.txt') {
    Write-Host "--- $log"
    Get-Content (Join-Path $Dist $log) -ErrorAction SilentlyContinue | Select-Object -First 40
}
if ($failures.Count) { throw "$($failures.Count) checks failed: $($failures -join '; ')" }
