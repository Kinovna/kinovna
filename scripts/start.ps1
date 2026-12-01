# Starts the whole Kinovna development stack with one command (scripts\start.bat):
#   1. SSH tunnel to the database (scripts\ssh-tunnel.bat in its own window, if not running yet)
#   2. web UI – built only after the sources change (or when the build is missing)
#   3. server at http://127.0.0.1:8096; the browser opens as soon as it is listening
# Ctrl+C in this window stops the server; the tunnel closes in its own window.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $env:KINOVNA_BIND) { $env:KINOVNA_BIND = '127.0.0.1:8096' }
if (-not $env:KINOVNA_LOG) { $env:KINOVNA_LOG = 'info' }
$dbPort = 3310
$webPort = [int]($env:KINOVNA_BIND -split ':')[-1]
$url = "http://$($env:KINOVNA_BIND)"

function Test-Port([int]$port) {
    $client = New-Object Net.Sockets.TcpClient
    try { return $client.ConnectAsync('127.0.0.1', $port).Wait(500) -and $client.Connected }
    catch { return $false }
    finally { $client.Dispose() }
}

function Wait-Port([int]$port, [int]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        if (Test-Port $port) { return $true }
        Start-Sleep -Seconds 1
    }
    return $false
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host $message -ForegroundColor Red
    Read-Host "Press Enter to exit"
    exit 1
}

# --- 1. database tunnel ---
if (Test-Port $dbPort) {
    Write-Host "[1/3] SSH tunnel is already running."
} else {
    $tunnel = Join-Path $PSScriptRoot 'ssh-tunnel.bat'
    if (-not (Test-Path $tunnel)) { Fail "Missing scripts\ssh-tunnel.bat (SSH tunnel to the database on port $dbPort)." }
    Write-Host "[1/3] Opening the SSH tunnel to the database (own window, enter the password if asked)..."
    Start-Process cmd.exe -ArgumentList '/k', "`"$tunnel`"" -WorkingDirectory $PSScriptRoot
    if (-not (Wait-Port $dbPort 120)) { Fail "The database tunnel did not come up within 2 minutes." }
}

# --- 2. web UI ---
$build = Join-Path $root 'web\build\200.html'
$stale = $true
if (Test-Path $build) {
    $built = (Get-Item $build).LastWriteTime
    $sources = @('web\src', 'web-packages') | ForEach-Object { Join-Path $root $_ }
    $newer = Get-ChildItem $sources -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch '\\node_modules\\' -and $_.LastWriteTime -gt $built } |
        Select-Object -First 1
    $stale = [bool]$newer
}
if ($stale) {
    Write-Host "[2/3] Building the web UI..."
    Push-Location $root
    try {
        pnpm install --silent
        if ($LASTEXITCODE -ne 0) { Fail "pnpm install failed." }
        Set-Location web
        pnpm build
        if ($LASTEXITCODE -ne 0) { Fail "The web UI build failed." }
    } finally { Pop-Location }
} else {
    Write-Host "[2/3] The web UI is up to date."
}

# --- 3. server ---
if (Test-Port $webPort) {
    Write-Host "Port $webPort is in use – Kinovna is probably already running: $url"
    Start-Process $url
    exit 0
}
Write-Host "[3/3] Starting the server at $url (Ctrl+C stops it)"
# the browser opens as soon as the server starts listening (the first build can take a while)
Start-Job -ScriptBlock {
    param($port, $url)
    $end = (Get-Date).AddMinutes(15)
    while ((Get-Date) -lt $end) {
        $c = New-Object Net.Sockets.TcpClient
        try { if ($c.ConnectAsync('127.0.0.1', $port).Wait(500) -and $c.Connected) { Start-Process $url; return } } catch {} finally { $c.Dispose() }
        Start-Sleep -Seconds 1
    }
} -ArgumentList $webPort, $url | Out-Null

Set-Location $root
cargo run --bin kinovna
if ($LASTEXITCODE -ne 0) { Fail "The server exited with an error (code $LASTEXITCODE)." }
