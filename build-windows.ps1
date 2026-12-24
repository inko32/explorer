# explorer - native Windows build script (PowerShell 5.1+, ASCII only).
# Windows counterpart of the Makefile: same pinned iced rev / patches, same
# "everything in tmp" rule. See build-windows.bat for usage.

param(
    [Parameter(Position = 0)][string]$Command = 'build',
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest
)

$ErrorActionPreference = 'Stop'
$ScriptRev = 'v6 (GNU dlltool from w64devkit)'
Write-Host "==> build-windows.ps1 $ScriptRev" -ForegroundColor Cyan
$ProgressPreference    = 'SilentlyContinue'   # IWR progress bar is very slow
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch {}
# system proxy with the logged-on user's credentials (corporate proxies)
try { [Net.WebRequest]::DefaultWebProxy.Credentials = [Net.CredentialCache]::DefaultNetworkCredentials } catch {}

# --- configuration (keep in sync with Makefile) -----------------------------
$Repo       = $PSScriptRoot
$Bin        = 'explorer'
$Target     = 'x86_64-pc-windows-gnu'          # same as Makefile TARGET_WINE
$IcedRev    = '2603a80a0cf376d22d1475fb9da548607d0580ac'   # Makefile ICED_REV
$SbVer      = '0.4.8'                                      # Makefile SB_VER
$SevenZVer  = '26.05-v1.5.7-R1'                            # Makefile 7Z_VER
$SevenZExe  = '7z26.05-zstd-x64.exe'                       # Makefile 7Z_EXE
$SevenZUrl  = "https://github.com/mcmilk/7-Zip-zstd/releases/download/v$SevenZVer/$SevenZExe"
$RustDist   = 'https://static.rust-lang.org/dist'

if ($env:EXPLORER_TMPROOT) { $TmpRoot = $env:EXPLORER_TMPROOT }
else { $TmpRoot = Join-Path ([IO.Path]::GetTempPath()) 'explorer-rs-build' }
$TmpRoot     = [IO.Path]::GetFullPath($TmpRoot).TrimEnd('\')
$DlDir       = Join-Path $TmpRoot 'dl'
$ToolsDir    = Join-Path $TmpRoot 'tools'
$TargetDir   = Join-Path $TmpRoot 'target'
$CargoHome   = Join-Path $TmpRoot 'cargo'
$IcedOverlay = Join-Path $TargetDir 'iced-overlay'
$SbOverlay   = Join-Path $TargetDir 'softbuffer-overlay'
$Tar         = Join-Path $env:SystemRoot 'System32\tar.exe'   # bsdtar; NOT git's GNU tar

function Say($msg)  { Write-Host "==> $msg" -ForegroundColor Cyan }
function Warn($msg) { Write-Host "==> WARNING: $msg" -ForegroundColor Yellow }
function Die($msg)  { Write-Host "==> ERROR: $msg" -ForegroundColor Red; exit 1 }

function Ensure-Dir($p) { if (-not (Test-Path $p)) { New-Item -ItemType Directory -Force -Path $p | Out-Null } }

function Download($url, $out) {
    # Invoke-WebRequest (.NET) instead of curl.exe: curl's schannel backend
    # hard-fails with CRYPT_E_NO_REVOCATION_CHECK behind corporate proxies.
    Ensure-Dir (Split-Path $out)
    $part = "$out.part"
    for ($i = 1; $i -le 3; $i++) {
        try {
            Say "downloading $url"
            Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $part -UserAgent 'explorer-build-windows'
            Move-Item -Force $part $out
            return
        } catch {
            Warn "download failed ($i/3): $_"
            Start-Sleep -Seconds 2
        }
    }
    Die "could not download $url (proxy? set HTTPS_PROXY=http://host:port)"
}

function Get-Text($url) {
    $tmp = Join-Path $DlDir ("txt-" + [Guid]::NewGuid().ToString('N'))
    Download $url $tmp
    $t = [IO.File]::ReadAllText($tmp); Remove-Item $tmp -Force; return $t
}

function Untar($archive, $dest, [string[]]$extra = @()) {
    Ensure-Dir $dest
    if (-not (Test-Path $Tar)) { Die "$Tar not found (needs Windows 10 1803+)" }
    & $Tar -xf $archive -C $dest @extra
    if ($LASTEXITCODE -ne 0) { throw "tar failed on $archive (exit $LASTEXITCODE)" }
}

function Github-LatestAsset($repo, $pattern, $exclude) {
    $json = Get-Text "https://api.github.com/repos/$repo/releases/latest" | ConvertFrom-Json
    foreach ($a in $json.assets) {
        if ($a.name -match $pattern -and (-not $exclude -or $a.name -notmatch $exclude)) {
            return $a.browser_download_url
        }
    }
    return $null
}

# 7-Zip CLI: installed 7z.exe if present, else the standalone 7zr.exe
# (7z archives / 7z SFX only - enough for the installers used here).
function Get-7z {
    foreach ($p in @("$env:ProgramFiles\7-Zip\7z.exe", "$env:ProgramFiles\7-Zip-Zstandard\7z.exe")) {
        if (Test-Path $p) { return $p }
    }
    $z = Join-Path $ToolsDir '7zr.exe'
    if (-not (Test-Path $z)) { Download 'https://www.7-zip.org/a/7zr.exe' $z }
    return $z
}

# --- 1. portable Rust (latest stable, no rustup) -----------------------------
# Reads channel-rust-stable.toml, downloads the full rust-<ver>-<target>
# tarball (sha256-verified) and merges its components into one folder - the
# same thing the tarball's install.sh does, minus the docs.
function Setup-Rust {
    Ensure-Dir $DlDir
    $marker = Join-Path $ToolsDir 'rust-current.txt'
    $cached = $null
    if (Test-Path $marker) {
        $cached = (Get-Content $marker -Raw).Trim()
        if (-not (Test-Path (Join-Path $cached 'bin\cargo.exe'))) { $cached = $null }
    }
    if ($cached -and $env:RUST_UPDATE -eq '0') { return $cached }

    try {
        $toml = Get-Text "$RustDist/channel-rust-stable.toml"
    } catch {
        if ($cached) { Warn "cannot reach $RustDist, using cached $cached"; return $cached }
        throw
    }
    $ver = [regex]::Match($toml, '(?ms)^\[pkg\.rust\]\s*\r?\nversion\s*=\s*"([0-9.]+)').Groups[1].Value
    if (-not $ver) { Die 'cannot parse rust version from channel-rust-stable.toml' }
    $dir = Join-Path $ToolsDir "rust-$ver-$Target"
    if (Test-Path (Join-Path $dir 'bin\cargo.exe')) {
        Set-Content -Path $marker -Value $dir -Encoding ASCII
        Say "rust $ver (cached)"
        return $dir
    }

    $sec = [regex]::Match($toml, "(?ms)^\[pkg\.rust\.target\.$([regex]::Escape($Target))\]\s*\r?\n(.*?)(?=^\[)")
    if (-not $sec.Success) { Die "no [pkg.rust.target.$Target] in channel manifest" }
    $body = $sec.Groups[1].Value
    $url  = [regex]::Match($body, '(?m)^url\s*=\s*"([^"]+)"').Groups[1].Value
    $hash = [regex]::Match($body, '(?m)^hash\s*=\s*"([^"]+)"').Groups[1].Value
    if (-not $url) {   # manifest without .tar.gz: fall back to xz (Win11 tar reads it)
        $url  = [regex]::Match($body, '(?m)^xz_url\s*=\s*"([^"]+)"').Groups[1].Value
        $hash = [regex]::Match($body, '(?m)^xz_hash\s*=\s*"([^"]+)"').Groups[1].Value
    }
    if (-not $url) { Die 'no download url in channel manifest' }

    $file = Join-Path $DlDir ($url.Split('/')[-1])
    if (-not (Test-Path $file)) { Download $url $file }
    if ($hash) {
        $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower()
        if ($got -ne $hash.ToLower()) { Remove-Item $file -Force; Die "sha256 mismatch for $file" }
    }

    Say "installing portable rust $ver into $dir"
    $stage = Join-Path $TmpRoot 'rust-stage'
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    # docs are ~40k small files and not needed for building
    Untar $file $stage @('--exclude', '*/rust-docs/*', '--exclude', '*/rust-docs-json*')
    $top = Get-ChildItem $stage -Directory | Select-Object -First 1
    $components = Get-Content (Join-Path $top.FullName 'components') | Where-Object { $_ -and $_ -notmatch '^rust-docs' }
    Ensure-Dir $dir
    foreach ($c in $components) {
        $src = Join-Path $top.FullName $c
        if (-not (Test-Path $src)) { continue }
        Say "  component $c"
        & robocopy $src $dir /E /NFL /NDL /NJH /NJS /NP /XF manifest.in | Out-Null
        if ($LASTEXITCODE -ge 8) { Die "robocopy failed for component $c" }
    }
    Remove-Item -Recurse -Force $stage
    Remove-Item -Force $file          # keep %TEMP% small; re-downloaded only on a new release
    if (-not (Test-Path (Join-Path $dir 'bin\cargo.exe'))) { Die 'cargo.exe missing after install' }
    Set-Content -Path $marker -Value $dir -Encoding ASCII
    return $dir
}

# --- 2. git (system git, else portable MinGit) -------------------------------
# Needed for `git apply` of deps/*.patch and for cargo's git dependencies
# (CARGO_NET_GIT_FETCH_WITH_CLI honours the system proxy/cert config).
function Setup-Git {
    $g = Get-Command git.exe -ErrorAction SilentlyContinue
    if ($g) { return }
    $mg = Join-Path $ToolsDir 'mingit'
    if (-not (Test-Path (Join-Path $mg 'cmd\git.exe'))) {
        Say 'git not found; fetching portable MinGit'
        $url = Github-LatestAsset 'git-for-windows/git' '^MinGit-.*-64-bit\.zip$' 'busybox'
        if (-not $url) { Die 'could not find MinGit release asset' }
        $zip = Join-Path $DlDir 'mingit.zip'
        Download $url $zip
        Untar $zip $mg
        Remove-Item $zip -Force
    }
    $env:PATH = (Join-Path $mg 'cmd') + ';' + $env:PATH
}

# --- 3. C toolchain check ----------------------------------------------------
# Rust's windows-gnu dist ships a self-contained mingw linker (rust-mingw),
# and no crate in Cargo.lock compiles C on Windows, so normally nothing is
# needed. Only if neither gcc on PATH nor the self-contained one exists do
# we fetch a portable WinLibs mingw-w64.
function Setup-Linker($rustDir) {
    if (Get-Command gcc.exe -ErrorAction SilentlyContinue) { return }
    $sc = Join-Path $rustDir "lib\rustlib\$Target\bin\self-contained"
    if (Test-Path (Join-Path $sc '*gcc*.exe')) { return }
    $wl = Join-Path $ToolsDir 'winlibs'
    if (-not (Test-Path (Join-Path $wl 'mingw64\bin\gcc.exe'))) {
        Say 'no mingw linker found; fetching portable WinLibs mingw-w64'
        $url = Github-LatestAsset 'brechtsanders/winlibs_mingw' 'x86_64-posix-seh.*ucrt.*\.zip$' 'llvm'
        if (-not $url) { $url = Github-LatestAsset 'brechtsanders/winlibs_mingw' 'x86_64-posix-seh.*\.zip$' $null }
        if (-not $url) { Die 'could not find WinLibs release asset' }
        $zip = Join-Path $DlDir 'winlibs.zip'
        Download $url $zip
        Untar $zip $wl
        Remove-Item $zip -Force
    }
    $env:PATH = (Join-Path $wl 'mingw64\bin') + ';' + $env:PATH
}

# --- 3b. dlltool (windows-sys / windows-link use raw-dylib) -------------------
# On windows-gnu rustc builds raw-dylib import libraries by calling
# `dlltool.exe` from PATH; rust-mingw ships none that works (its GNU
# dlltool has no `as.exe` assembler next to it -> "CreateProcess").
#
# Default (v6): GNU binutils dlltool + as, the same tool family the
# Makefile's working mingw-w64 build uses. Taken from w64devkit (static
# binaries, no DLL deps); only dlltool.exe and as.exe are kept.
# DLLTOOL=llvm selects the previous llvm-ar-as-llvm-dlltool variant.
#
# Changing the dlltool invalidates every import library already baked
# into the target dir, so a change forces a clean of target\<triple>.
function Setup-Dlltool($rustDir) {
    $old = Join-Path $ToolsDir 'dlltool'     # v4 leftover: GNU copy without as.exe
    if (Test-Path $old) { Remove-Item -Recurse -Force $old }
    # drop unusable dlltools (GNU without as.exe, or our own tool dirs) from PATH
    $keep = @()
    foreach ($p in ($env:PATH -split ';')) {
        if (-not $p) { continue }
        if ($p -like "$ToolsDir*dlltool*") { continue }
        $d = Join-Path $p 'dlltool.exe'
        if ((Test-Path $d) -and -not (Test-Path (Join-Path $p 'as.exe'))) {
            Warn "ignoring unusable dlltool on PATH: $d"
            continue
        }
        $keep += $p
    }
    $env:PATH = $keep -join ';'

    $kind = 'gnu'
    if ($env:DLLTOOL -eq 'llvm') { $kind = 'llvm' }
    $dir = $null
    $onPath = Get-Command dlltool.exe -ErrorAction SilentlyContinue
    if ($kind -eq 'gnu' -and $onPath) {
        $dir = Split-Path $onPath.Source; $kind = "gnu:$dir"
    } elseif ($kind -eq 'gnu') {
        $dir = Join-Path $ToolsDir 'gnu-dlltool'
        if (-not ((Test-Path (Join-Path $dir 'dlltool.exe')) -and (Test-Path (Join-Path $dir 'as.exe')))) {
            Say 'fetching w64devkit (only dlltool.exe + as.exe are kept)'
            $url = Github-LatestAsset 'skeeto/w64devkit' '^w64devkit-(x64-)?[0-9][0-9.]*\.(7z\.exe|zip)$' $null
            if (-not $url) { Die 'could not find a w64devkit release asset' }
            $file = Join-Path $DlDir ($url.Split('/')[-1])
            if (-not (Test-Path $file)) { Download $url $file }
            $stage = Join-Path $TmpRoot 'w64dk-stage'
            if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
            Ensure-Dir $stage
            if ($file -like '*.zip') {
                Untar $file $stage
            } else {
                $z = Get-7z
                & $z x -y "-o$stage" $file 'dlltool.exe' 'as.exe' -r | Out-Null
                if ($LASTEXITCODE -ne 0) { Die "7-Zip could not extract $file" }
            }
            Ensure-Dir $dir
            foreach ($n in @('dlltool.exe', 'as.exe')) {
                $f = Get-ChildItem -Path $stage -Recurse -Filter $n | Where-Object { $_.DirectoryName -like '*\bin' } | Select-Object -First 1
                if (-not $f) { $f = Get-ChildItem -Path $stage -Recurse -Filter $n | Select-Object -First 1 }
                if (-not $f) { Die "$n not found in w64devkit" }
                Copy-Item -Force $f.FullName (Join-Path $dir $n)
            }
            Remove-Item -Recurse -Force $stage
            Remove-Item -Force $file
        }
    } else {
        $dir = Join-Path $ToolsDir 'llvm-dlltool'
        $exe = Join-Path $dir 'dlltool.exe'
        if (-not (Test-Path $exe)) {
            # llvm-ar is multi-call: named *dlltool* it runs as llvm-dlltool
            $toml = Get-Text "$RustDist/channel-rust-stable.toml"
            $sec = [regex]::Match($toml, "(?ms)^\[pkg\.llvm-tools(?:-preview)?\.target\.$([regex]::Escape($Target))\]\s*\r?\n(.*?)(?=^\[)")
            if (-not $sec.Success) { Die "no llvm-tools for $Target in channel manifest" }
            $body = $sec.Groups[1].Value
            $url  = [regex]::Match($body, '(?m)^url\s*=\s*"([^"]+)"').Groups[1].Value
            $hash = [regex]::Match($body, '(?m)^hash\s*=\s*"([^"]+)"').Groups[1].Value
            if (-not $url) {
                $url  = [regex]::Match($body, '(?m)^xz_url\s*=\s*"([^"]+)"').Groups[1].Value
                $hash = [regex]::Match($body, '(?m)^xz_hash\s*=\s*"([^"]+)"').Groups[1].Value
            }
            if (-not $url) { Die 'no llvm-tools download url in channel manifest' }
            $file = Join-Path $DlDir ($url.Split('/')[-1])
            if (-not (Test-Path $file)) { Download $url $file }
            if ($hash) {
                $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower()
                if ($got -ne $hash.ToLower()) { Remove-Item $file -Force; Die "sha256 mismatch for $file" }
            }
            $stage = Join-Path $TmpRoot 'llvm-stage'
            if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
            try { Untar $file $stage @('*/llvm-ar.exe') } catch { Untar $file $stage }
            $ar = Get-ChildItem -Path $stage -Recurse -Filter 'llvm-ar.exe' | Select-Object -First 1
            if (-not $ar) { Die 'llvm-ar.exe not found in llvm-tools' }
            Ensure-Dir $dir; Copy-Item $ar.FullName $exe
            Remove-Item -Recurse -Force $stage
            Remove-Item -Force $file
        }
    }
    $env:PATH = $dir + ';' + $env:PATH
    Say "dlltool: $(Join-Path $dir 'dlltool.exe') [$kind]"

    # import libs built with another dlltool must not be reused
    $mark = Join-Path $TargetDir "dlltool-kind.txt"
    $prev = $null
    if (Test-Path $mark) { $prev = (Get-Content $mark -Raw).Trim() }
    if ($prev -ne $kind) {
        $t = Join-Path $TargetDir $Target
        if (Test-Path $t) {
            Say "dlltool changed ($prev -> $kind): cleaning $t"
            Remove-Item -Recurse -Force $t
        }
        Ensure-Dir $TargetDir
        Set-Content -Path $mark -Value $kind -Encoding ASCII
    }
}

# --- 4. overlays (Makefile: seed-iced / patch-iced / setup-softbuffer) ------
function Apply-Patch($dir, $patch, $name) {
    Push-Location $dir
    $oldEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'   # PS 5.1 turns redirected native stderr into errors
    try {
        foreach ($ws in @($null, '--ignore-whitespace')) {
            $a = @('apply'); if ($ws) { $a += $ws }
            & git @a --check $patch 2>$null
            if ($LASTEXITCODE -eq 0) { & git @a $patch; Say "applied $name"; return $true }
            & git @a --reverse --check $patch 2>$null
            if ($LASTEXITCODE -eq 0) { Say "$name already applied"; return $true }
        }
        return $false
    } finally { $ErrorActionPreference = $oldEap; Pop-Location }
}

function Setup-Overlays {
    Ensure-Dir $TargetDir
    # iced @ ICED_REV + deps/iced-raw-handle.patch
    if (-not (Test-Path (Join-Path $IcedOverlay 'Cargo.toml'))) {
        $zip = Join-Path $DlDir "iced-$IcedRev.zip"
        if (-not (Test-Path $zip)) { Download "https://github.com/iced-rs/iced/archive/$IcedRev.zip" $zip }
        $stage = Join-Path $TmpRoot 'iced-stage'
        if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
        Untar $zip $stage
        $top = Get-ChildItem $stage -Directory | Select-Object -First 1
        if (Test-Path $IcedOverlay) { Remove-Item -Recurse -Force $IcedOverlay }
        Move-Item $top.FullName $IcedOverlay
        Remove-Item -Recurse -Force $stage
        Say "iced overlay seeded at $IcedRev"
    }
    if (-not (Apply-Patch $IcedOverlay (Join-Path $Repo 'deps\iced-raw-handle.patch') 'iced-raw-handle.patch')) {
        Die "iced patch does not apply; delete $IcedOverlay and retry, or refresh the patch"
    }

    # softbuffer 0.4.8 (+ Wayland-only argb patch; irrelevant on Windows but
    # Cargo.toml's [patch.crates-io] needs the path to exist)
    if (-not (Test-Path (Join-Path $SbOverlay 'Cargo.toml'))) {
        $crate = Join-Path $DlDir "softbuffer-$SbVer.crate"
        if (-not (Test-Path $crate)) { Download "https://static.crates.io/crates/softbuffer/softbuffer-$SbVer.crate" $crate }
        Untar $crate $SbOverlay @('--strip-components', '1')
    }
    $buf = Join-Path $SbOverlay 'src\backends\wayland\buffer.rs'
    if (-not ((Test-Path $buf) -and (Select-String -Quiet -Path $buf -Pattern 'wl_shm::Format::Argb8888'))) {
        if (-not (Apply-Patch $SbOverlay (Join-Path $Repo 'deps\softbuffer-argb.patch') 'softbuffer-argb.patch')) {
            Warn 'softbuffer patch did not apply (Wayland-only, harmless on Windows)'
        }
    }

    # repo-root `target` -> build root (junction: no admin / dev mode needed)
    $link = Join-Path $Repo 'target'
    if (Test-Path $link) {
        $item = Get-Item $link -Force
        if (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Die "$link is a real directory; move it away (Cargo.toml reaches the overlays through target\)"
        }
        cmd /c rmdir "$link" | Out-Null     # removes the junction only, not its content
    }
    cmd /c mklink /J "$link" "$TargetDir" | Out-Null
    if ($LASTEXITCODE -ne 0) { Die "mklink /J $link failed" }
}

# --- 5. 7z.dll next to the exe (archive backend; optional) -------------------
function Setup-7zDll($outDir) {
    Ensure-Dir $outDir
    $dst = Join-Path $outDir '7z.dll'
    if (Test-Path $dst) { return }
    foreach ($p in @("$env:ProgramFiles\7-Zip-Zstandard\7z.dll", "$env:ProgramFiles\7-Zip\7z.dll")) {
        if (Test-Path $p) { Copy-Item $p $dst; Say "7z.dll copied from $p"; return }
    }
    try {
        $stage = Join-Path $TmpRoot '7z-installer'
        Ensure-Dir $stage
        $inst = Join-Path $stage $SevenZExe
        if (-not (Test-Path $inst)) { Download $SevenZUrl $inst }
        $z = Get-7z
        & $z x -y "-o$stage\x" $inst 7z.dll | Out-Null
        if (Test-Path "$stage\x\7z.dll") { Copy-Item "$stage\x\7z.dll" $dst; Say "7z.dll from $SevenZExe ready" }
        else { throw '7z.dll not found in installer' }
    } catch {
        Warn "no 7z.dll ($_) - archives fall back to tar/CLI backends"
    }
}

# --- environment ---------------------------------------------------------------
function Setup-Env {
    Ensure-Dir $TmpRoot; Ensure-Dir $ToolsDir; Ensure-Dir $DlDir
    $rust = Setup-Rust
    Setup-Git
    Setup-Linker $rust
    Setup-Dlltool $rust
    $env:PATH = (Join-Path $rust 'bin') + ';' + $env:PATH
    $env:CARGO_HOME        = $CargoHome
    $env:CARGO_TARGET_DIR  = $TargetDir
    $env:CARGO_INCREMENTAL = '0'
    $env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'
    # cargo and git use schannel too: skip the CRL/OCSP revocation check that
    # the corporate network blocks (CRYPT_E_NO_REVOCATION_CHECK)
    $env:CARGO_HTTP_CHECK_REVOKE = 'false'
    $env:GIT_CONFIG_COUNT   = '1'
    $env:GIT_CONFIG_KEY_0   = 'http.schannelCheckRevoke'
    $env:GIT_CONFIG_VALUE_0 = 'false'
    $env:RUSTC = Join-Path $rust 'bin\rustc.exe'
    Remove-Item Env:RUSTUP_TOOLCHAIN -ErrorAction SilentlyContinue   # never route through a local rustup
    Remove-Item Env:RUSTFLAGS        -ErrorAction SilentlyContinue
    Setup-Overlays | Out-Null
    Say ((& $env:RUSTC --version) + ' / ' + (& (Join-Path $rust 'bin\cargo.exe') --version))
    return $rust
}

function Invoke-Cargo([string[]]$cargoArgs) {
    $a = $cargoArgs + @('--target', $Target)
    if ($env:FEATURES) { $a += @('--features', $env:FEATURES) }
    Push-Location $Repo
    try {
        Say ("cargo " + ($a -join ' '))
        & (Join-Path $script:RustDir 'bin\cargo.exe') @a
        if ($LASTEXITCODE -ne 0) { Die "cargo exited with $LASTEXITCODE" }
    } finally { Pop-Location }
}

$ReleaseDir = Join-Path $TargetDir "$Target\release"
$DebugDir   = Join-Path $TargetDir "$Target\debug"
$Exe        = Join-Path $ReleaseDir "$Bin.exe"
$DistDir    = Join-Path $Repo 'dist\windows'

# every release build lands in dist\windows (exe + 7z.dll when available)
function Publish-Dist {
    Setup-7zDll $ReleaseDir
    Ensure-Dir $DistDir
    Copy-Item -Force $Exe $DistDir
    $dll = Join-Path $ReleaseDir '7z.dll'
    if (Test-Path $dll) { Copy-Item -Force $dll $DistDir }
    Say "dist: $DistDir"
    Get-ChildItem $DistDir -File | Format-Table Name, Length, LastWriteTime -AutoSize | Out-Host
}

# Runs an exe in THIS console with backtraces + app tracing on and tees
# stdout/stderr into a log; reports the exit code as unsigned hex and
# appends any Windows crash record.
function Run-Logged($exePath, [string[]]$exeArgs, $log) {
    Ensure-Dir (Split-Path $log)
    $env:RUST_BACKTRACE = 'full'
    $env:RUST_LOG       = 'info,wgpu_core=warn,wgpu_hal=warn,naga=warn'
    $env:EXPLORER_DEBUG = '1'
    Say "running $exePath $exeArgs"
    Say "log: $log"
    $started = Get-Date
    $oldEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'      # native stderr must not abort PS 5.1
    try {
        & $exePath @exeArgs 2>&1 | ForEach-Object { "$_" } | Tee-Object -FilePath $log | Out-Host
        $code = $LASTEXITCODE
    } finally { $ErrorActionPreference = $oldEap }
    $hex = '0x{0:X8}' -f [BitConverter]::ToUInt32([BitConverter]::GetBytes([int32]$code), 0)
    if ($code -eq 0) { Say 'exit code 0' } else { Warn "exit code $code ($hex)" }
    Add-Content -Path $log -Value "`r`n[exit code $code ($hex)]"
    if ($code -ne 0) {
        try {
            $ev = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $started.AddSeconds(-5) } -ErrorAction Stop |
                Where-Object { $_.ProviderName -in @('Application Error', 'Windows Error Reporting', '.NET Runtime') } |
                Select-Object -First 3
            foreach ($e in $ev) {
                $txt = "[$($e.TimeCreated) $($e.ProviderName) id=$($e.Id)]`r`n$($e.Message)"
                Write-Host $txt -ForegroundColor DarkYellow
                Add-Content -Path $log -Value "`r`n$txt"
            }
            if (-not $ev) { Add-Content -Path $log -Value "`r`n[no Application Error event recorded]" }
        } catch {
            Add-Content -Path $log -Value "`r`n[event log not readable: $_]"
        }
    }
    return $code
}

switch ($Command.ToLower()) {
    'build' { $script:RustDir = Setup-Env; Invoke-Cargo @('build', '--release'); Publish-Dist }
    'check' { $script:RustDir = Setup-Env; Invoke-Cargo @('check') }
    'test'  { $script:RustDir = Setup-Env; Invoke-Cargo @('test') }
    'dist'  { $script:RustDir = Setup-Env; Invoke-Cargo @('build', '--release'); Publish-Dist }
    'run'   {
        $script:RustDir = Setup-Env; Invoke-Cargo @('build', '--release'); Publish-Dist
        $code = Run-Logged (Join-Path $DistDir "$Bin.exe") $Rest (Join-Path $DistDir 'explorer-run.log')
        exit $code
    }
    'selftest' {
        # control experiment: hello-world with and without a raw-dylib
        # (windows-sys) import, built by the same toolchain + dlltool
        $script:RustDir = Setup-Env
        $h = Join-Path $TmpRoot 'hello'
        Ensure-Dir (Join-Path $h 'src')
        Set-Content -Encoding ASCII (Join-Path $h 'Cargo.toml') "[package]`r`nname = `"hello`"`r`nversion = `"0.1.0`"`r`nedition = `"2021`"`r`n[dependencies]`r`nwindows-sys = { version = `"0.61`", features = [`"Win32_System_SystemInformation`"] }`r`n[workspace]`r`n"
        Set-Content -Encoding ASCII (Join-Path $h 'src\main.rs') 'fn main() { println!("hello from rust {}", std::env::consts::ARCH); let t = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }; println!("raw-dylib import ok: GetTickCount64 = {t}"); }'
        Push-Location $h
        try {
            & (Join-Path $script:RustDir 'bin\cargo.exe') build --target $Target
            if ($LASTEXITCODE -ne 0) { Die 'hello build failed' }
        } finally { Pop-Location }
        $null = Run-Logged (Join-Path $TargetDir "$Target\debug\hello.exe") @() (Join-Path $DistDir 'selftest.log')
        exit 0
    }
    'debug' {
        # unoptimised build with symbols and unwinding panics: readable
        # backtraces (the release profile strips symbols and aborts on panic)
        $script:RustDir = Setup-Env; Invoke-Cargo @('build')
        Setup-7zDll $DebugDir
        $code = Run-Logged (Join-Path $DebugDir "$Bin.exe") $Rest (Join-Path $DistDir 'explorer-debug.log')
        exit $code
    }
    'env'   {
        $script:RustDir = Setup-Env
        Say 'environment ready; type exit to leave'
        Push-Location $Repo; cmd /k "prompt [explorer-rs] `$P`$G"; Pop-Location
    }
    'clean' {
        $t = Join-Path $TargetDir $Target
        if (Test-Path $t) { Remove-Item -Recurse -Force $t }
        Say "removed $t (toolchain and overlays kept)"
    }
    'clean-all' {
        $link = Join-Path $Repo 'target'
        if (Test-Path $link) { cmd /c rmdir "$link" | Out-Null }
        if (Test-Path $TmpRoot) { Remove-Item -Recurse -Force $TmpRoot }
        Say "removed $TmpRoot"
    }
    default { Die "unknown command '$Command' (build|run|debug|selftest|check|test|dist|env|clean|clean-all)" }
}
exit 0
