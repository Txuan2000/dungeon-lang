# One-command installer of the `dg` Dungeon toolchain for Windows x64.
#   irm https://raw.githubusercontent.com/<owner>/dungeon-lang/main/scripts/install.ps1 | iex
# Downloads @dungeon2k/dng-win32-x64 from the npm registry, checks the registry's dist.integrity (sha512) and the
# package's SHA256SUMS, installs dg.exe + dg.exe.sig into %LOCALAPPDATA%\dg\bin and tells you how to add it to
# PATH (it never edits PATH, and never deletes directories).
# Afterwards it runs `dg toolchain verify` on the installed binary and deletes that one binary (+ .sig) on failure.
# That self-check only guards against corruption: it uses the binary's own embedded public key, so a forged binary
# would pass it. The download is protected by TLS + the integrity check; `dg self-update` verifies Ed25519
# signatures properly (against the key embedded in the binary you already trust).
# Environment (all optional): DG_VERSION (default: latest), DG_INSTALL_DIR (default: %LOCALAPPDATA%\dg\bin).
# Test hook: DG_REGISTRY (default https://registry.npmjs.org; any other value allows plain http).
# The tar.gz is read in-process (.NET GZipStream + a minimal ustar reader), so no tar.exe is involved
# (GNU tar from Git Bash would treat `C:` as a remote host; System32\tar.exe is fine but not needed).
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

function Fail($msg) { throw "install.ps1: $msg" } # throw, not exit: `exit` would close the terminal under `irm | iex`

# Bytes of tar member `package/<name>` from a .tgz byte array, or $null.
function Get-TarMember([byte[]]$tgz, [string]$name) {
    $gz = New-Object IO.Compression.GZipStream((New-Object IO.MemoryStream(, $tgz)), [IO.Compression.CompressionMode]::Decompress)
    $buf = New-Object IO.MemoryStream
    $gz.CopyTo($buf); $gz.Dispose()
    $t = $buf.ToArray()
    $pos = 0
    while ($pos + 512 -le $t.Length) {
        $hdr = [Text.Encoding]::ASCII.GetString($t, $pos, 100).Split([char]0)[0]
        if ($hdr -eq '') { break }
        $sizeStr = [Text.Encoding]::ASCII.GetString($t, $pos + 124, 12).Trim([char]0, ' ')
        $size = [Convert]::ToInt64($sizeStr, 8)
        if ($hdr -eq "package/$name") {
            $out = New-Object byte[] $size
            [Array]::Copy($t, $pos + 512, $out, 0, $size)
            return , $out
        }
        $pos += 512 + [int]([Math]::Ceiling($size / 512.0) * 512)
    }
    return $null
}

function Get-Hash([string]$algo, [byte[]]$bytes) {
    $h = [Security.Cryptography.HashAlgorithm]::Create($algo)
    $h.ComputeHash($bytes)
}

$registry = if ($env:DG_REGISTRY) { $env:DG_REGISTRY } else { 'https://registry.npmjs.org' }
$version = if ($env:DG_VERSION) { $env:DG_VERSION } else { 'latest' }
$dir = if ($env:DG_INSTALL_DIR) { $env:DG_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'dg\bin' }
if (-not [Environment]::Is64BitOperatingSystem) { Fail 'dg needs 64-bit Windows' }
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { Fail "no prebuilt dg for $arch (supported: win32-x64)" }

$url = "$registry/@dungeon2k/dng-win32-x64/$version"
try { $meta = Invoke-RestMethod -UseBasicParsing -Uri $url } catch { Fail "registry lookup failed: $url ($($_.Exception.Message))" }
$tarball = $meta.dist.tarball; $integrity = $meta.dist.integrity
if (-not $tarball -or -not $integrity) { Fail 'registry answer has no dist.tarball / dist.integrity' }
if ($integrity -notlike 'sha512-*') { Fail "unsupported integrity format: $integrity" }
if (-not $env:DG_REGISTRY -and $tarball -notlike 'https://*') { Fail "refusing non-https tarball URL: $tarball" }

Write-Host "downloading $tarball"
try {
    $wc = New-Object Net.WebClient
    $tgz = $wc.DownloadData($tarball)
} catch { Fail "download failed: $($_.Exception.Message)" }
$actual = 'sha512-' + [Convert]::ToBase64String((Get-Hash 'SHA512' $tgz))
if ($actual -ne $integrity) { Fail "integrity mismatch (registry says $integrity, got $actual); nothing installed" }

$files = @{}
foreach ($n in 'dg.exe', 'dg.exe.sig', 'SHA256SUMS') {
    $m = Get-TarMember $tgz $n
    if ($null -eq $m) { Fail "package has no $n" }
    $files[$n] = $m
}
$sums = [Text.Encoding]::ASCII.GetString($files['SHA256SUMS'])
foreach ($n in 'dg.exe', 'dg.exe.sig') {
    $want = $null
    foreach ($line in $sums -split "`n") {
        $f = $line.Trim() -split '\s+', 2
        if ($f.Count -eq 2 -and $f[1].TrimStart('*') -eq $n) { $want = $f[0] }
    }
    $got = ([BitConverter]::ToString((Get-Hash 'SHA256' $files[$n])) -replace '-', '').ToLower()
    if (-not $want -or $want -ne $got) { Fail "SHA256SUMS mismatch for $n; nothing installed" }
}

function Wait-Unlocked([scriptblock]$work) {
    for ($try = 1; ; $try++) {
        try { & $work; return } catch [IO.IOException] { if ($try -ge 50) { throw } }
        Start-Sleep -Milliseconds 200
    }
}

New-Item -ItemType Directory -Force -Path $dir | Out-Null
# verify under a temporary name first, so a failed check never touches an existing good install
$new = Join-Path $dir "dg-new-$PID.exe"
[IO.File]::WriteAllBytes($new, $files['dg.exe'])
[IO.File]::WriteAllBytes("$new.sig", $files['dg.exe.sig'])
& $new toolchain verify $new | Out-Null
if ($LASTEXITCODE -ne 0) {
    Wait-Unlocked { Remove-Item -LiteralPath $new -Force }
    Remove-Item -LiteralPath "$new.sig" -Force
    Fail "the downloaded binary failed 'dg toolchain verify'; it was deleted, nothing installed"
}
Wait-Unlocked { Move-Item -LiteralPath $new -Destination (Join-Path $dir 'dg.exe') -Force }
Move-Item -LiteralPath "$new.sig" -Destination (Join-Path $dir 'dg.exe.sig') -Force
Write-Host ("installed {0} ({1})" -f (Join-Path $dir 'dg.exe'), (& (Join-Path $dir 'dg.exe') --version))
if (($env:PATH -split ';') -notcontains $dir) {
    Write-Host 'add it to your PATH (this script does not edit it), e.g. for the current user:'
    Write-Host "  [Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path','User') + ';$dir', 'User')"
}
