# Manual deploy of Kinovna to a Linux server: first commits and pushes uncommitted changes (the
# complete state is always deployed), packs the commit, sends it to the server and runs deploy/deploy.sh there
# (web and server build, DB backup, new version, check, rollback to the previous version on failure).
# Untracked files in scripts/ (SQL with passwords etc.) are not committed.
#   scripts\deploy.bat [-Server root@host]
param(
    # a terminal opened before the variable was set does not have it yet: read the user setting
    [string]$Server = $(if ($env:KINOVNA_DEPLOY_SERVER) { $env:KINOVNA_DEPLOY_SERVER } else { [Environment]::GetEnvironmentVariable('KINOVNA_DEPLOY_SERVER', 'User') })
)

$ErrorActionPreference = 'Stop'
if (-not $Server) { throw 'Set the target server: -Server root@host or the KINOVNA_DEPLOY_SERVER environment variable.' }
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Step($text) { Write-Host "`n==> $text" -ForegroundColor Yellow }
function Fail($text) { Write-Host "`nERROR: $text" -ForegroundColor Red; exit 1 }

# uncommitted changes: commit and push so that everything gets deployed
git add -u
git add -A -- . ':!scripts'
git diff --cached --quiet
if ($LASTEXITCODE -ne 0) {
    Step 'Committing uncommitted changes'
    git diff --cached --name-status | Select-Object -First 15 | ForEach-Object { Write-Host "   $_" -ForegroundColor DarkGray }
    git commit -q -m "Deploy: work-in-progress changes ($(Get-Date -Format 'yyyy-MM-dd HH:mm'))"
    if ($LASTEXITCODE -ne 0) { Fail 'commit failed' }
}
git pull -q --rebase
if ($LASTEXITCODE -ne 0) { Fail 'git pull --rebase failed (resolve the conflict and run again)' }
git push -q
if ($LASTEXITCODE -ne 0) { Write-Host 'Note: push to GitHub failed, deploying anyway.' -ForegroundColor DarkYellow }

$commit = (git rev-parse --short HEAD).Trim()
$subject = (git log -1 --format=%s).Trim()
Step "Deploying $commit – $subject"

Step 'Packing sources'
New-Item -ItemType Directory -Force (Join-Path $root 'dist') | Out-Null
$archive = Join-Path $root 'dist\kinovna-deploy.tar.gz'
# without line-ending conversion: otherwise the migration checksums do not match
git -c core.autocrlf=false archive --format=tar.gz -o $archive HEAD Cargo.toml Cargo.lock rust-toolchain.toml crates migrations web web-packages openapi deploy package.json pnpm-lock.yaml pnpm-workspace.yaml
if ($LASTEXITCODE -ne 0) { Fail 'git archive failed' }
'{0:N1} MB' -f ((Get-Item $archive).Length / 1MB) | Write-Host

Step "Sending to $Server"
scp -q -o BatchMode=yes $archive "${Server}:/root/kinovna-deploy.tar.gz"
if ($LASTEXITCODE -ne 0) { Fail 'scp failed (is the server up, does the SSH key work?)' }

Step 'Deploy on the server'
ssh -o BatchMode=yes $Server "tar -xzOf /root/kinovna-deploy.tar.gz deploy/deploy.sh | bash -s -- /root/kinovna-deploy.tar.gz $commit"
$result = $LASTEXITCODE

if ($result -ne 0) { Fail 'deploy failed (see the output above); the server is running the previous version' }
$hostName = ($Server -split '@')[-1]
Write-Host "`nDone: http://${hostName}:8096 is running $commit" -ForegroundColor Green
