# Release build for nogoji (Windows x64, NSIS installer, per-user, unsigned).
#
#   powershell -ExecutionPolicy Bypass -File tools\release_build.ps1
#   ... -AllowDirty           # allow uncommitted changes / untracked files
#   ... -ModelsDir <folder>   # the three files for the launch check's
#                             # `present` (else NOGOJI_TEST_MODELS_DIR)
#   ... -TargetDir <folder>   # its own CARGO_TARGET_DIR (default:
#                             # \nogoji-build on the system drive; at most
#                             # 40 characters, see below)
#
# Needs: Visual Studio Build Tools (C++ x64), the Vulkan SDK (VULKAN_SDK),
# CMake and Ninja, LLVM (libclang), Rust, Node and pnpm, Python 3.9+ (py.exe
# or python.exe; tools\run_python.mjs picks it). Run it from a plain
# PowerShell: it loads the Visual Studio environment itself when cl.exe is
# not on PATH.
#
# What it checks after the build, and fails on:
#   (a) the exe imports only the DLLs in $AllowedDlls and Windows API sets
#       (no C/C++ runtime DLL by name), vulkan-1.dll only as a delay import,
#       and its Dependent Load Flag is 0x800 (System32 only);
#   (b) the functions it delay-imports from vulkan-1.dll are exactly
#       VULKAN_IMPORTS in src\platform\windows\dll_search.rs;
#   (c) the rendered installer.nsi still has every template line that
#       windows\installer-hooks.nsh relies on (the list at the top of it);
#   (d) the WebView2 bootstrapper the installer embeds has a valid
#       Microsoft Authenticode signature;
#   (e) the third-party notices files are current, and the exe's version is
#       the one in tauri.conf.json.
# Then it runs tools\launch_check.py on the built exe and writes
# SHA256SUMS-windows.txt next to the installer.

#Requires -Version 5.1
[CmdletBinding()]
param(
    [switch]$AllowDirty,
    [string]$ModelsDir,
    [string]$TargetDir,
    # Internal: set when the script has restarted itself in a child process.
    [switch]$InChild
)

Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'

# The build changes this process's environment (vcvars, RUSTFLAGS, the
# C runtime and CMake variables, CARGO_TARGET_DIR). Run in a child
# PowerShell so none of it stays in the caller's session (for example when
# the script is started as .\tools\release_build.ps1). Do not dot-source
# it: its exit would end the caller's session.
if (-not $InChild) {
    $childArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-InChild')
    if ($AllowDirty) { $childArgs += '-AllowDirty' }
    # Relative paths are resolved here, against the caller's location.
    # A trailing \ is trimmed: Windows PowerShell would pass `"C:\a b\"` with
    # the closing quote escaped.
    if ($ModelsDir) { $childArgs += @('-ModelsDir', $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ModelsDir).TrimEnd('\')) }
    if ($TargetDir) { $childArgs += @('-TargetDir', $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir).TrimEnd('\')) }
    $powershell = Join-Path $PSHOME 'powershell.exe'
    # The child's FAIL line also goes to stderr; when the caller redirects
    # output, Windows PowerShell turns that into an error record, which must
    # not stop this wrapper before it passes the exit code on.
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    & $powershell @childArgs
    if ($null -eq $LASTEXITCODE) {
        Write-Host 'FAIL: the build could not start a child powershell.exe' -ForegroundColor Red
        exit 1
    }
    exit $LASTEXITCODE
}

$Root = Split-Path -Parent $PSScriptRoot
$App = Join-Path $Root 'app'
$Tauri = Join-Path $App 'src-tauri'
$Hooks = Join-Path $Tauri 'windows\installer-hooks.nsh'
$DllSearch = Join-Path $Tauri 'src\platform\windows\dll_search.rs'
$Conf = Join-Path $Tauri 'tauri.conf.json'
function Fail([string]$Text) {
    Write-Host "FAIL: $Text" -ForegroundColor Red
    [Console]::Error.WriteLine("FAIL: $Text")
    exit 1
}

if (-not $TargetDir) { $TargetDir = "$($env:SystemDrive)\nogoji-build" }
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir).TrimEnd('\')
if ($TargetDir -notmatch '^[A-Za-z]:\\[^\\]' -or [IO.Path]::GetPathRoot($TargetDir).TrimEnd('\') -eq $TargetDir) {
    Fail "-TargetDir must be a folder on a local drive, not a drive root or a network path: $TargetDir"
}
# The folder must be new, empty, or a cargo target folder this user owns:
# cargo writes into it and trusts what is there, and step 4 deletes
# release\bundle\nsis inside it.
if (Test-Path -LiteralPath $TargetDir) {
    $item = Get-Item -LiteralPath $TargetDir -Force
    if (-not $item.PSIsContainer) { Fail "-TargetDir is a file: $TargetDir" }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { Fail "-TargetDir is a junction or symbolic link: $TargetDir" }
    $isCargoTarget = Test-Path -LiteralPath (Join-Path $TargetDir 'CACHEDIR.TAG')
    $isEmpty = -not (Get-ChildItem -LiteralPath $TargetDir -Force | Select-Object -First 1)
    if (-not $isCargoTarget -and -not $isEmpty) {
        Fail "-TargetDir $TargetDir holds other files (no CACHEDIR.TAG); give a new or empty folder"
    }
    $owner = (Get-Acl -LiteralPath $TargetDir).Owner
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    if ($owner -ne $me) { Fail "-TargetDir $TargetDir is owned by $owner, not $me; give a new folder" }
}
# llama.cpp's Vulkan shader tool is configured 211 characters below the
# target folder, and MSVC cannot open a path of 260 or more (error C1041,
# measured on 2026-12-10 with llama-cpp-sys-2 0.1.161): 48 is the limit,
# 40 leaves room for longer temporary names.
$MaxTargetDirLength = 40
if ($TargetDir.Length -gt $MaxTargetDirLength) {
    Fail "-TargetDir $TargetDir is $($TargetDir.Length) characters; at most $MaxTargetDirLength (llama.cpp's build goes past Windows' 260-character path limit). Use a short folder such as C:\nb."
}
$Release = Join-Path $TargetDir 'release'
$NsisOut = Join-Path $Release 'bundle\nsis'

# The DLLs the exe may import by name (lower case). Each one ships in
# System32 with every supported Windows. A new one fails check (a): add it
# here only after checking where it comes from. Windows API sets
# (api-ms-win-*) are allowed by pattern; the C runtime comes through
# api-ms-win-crt-* (the UCRT in Windows). ext-ms-win-* sets are not on
# every edition and are refused.
$AllowedDlls = @(
    'advapi32.dll', 'bcryptprimitives.dll', 'cldapi.dll', 'combase.dll',
    'comctl32.dll', 'crypt32.dll', 'dwmapi.dll', 'gdi32.dll', 'imm32.dll',
    'kernel32.dll', 'ntdll.dll', 'ole32.dll', 'oleaut32.dll', 'secur32.dll',
    'shell32.dll', 'shlwapi.dll', 'user32.dll', 'ws2_32.dll'
)
# Never imported by name: the Visual C++ runtime DLLs (not part of Windows;
# the release build links it statically) and the CUDA ones.
$DeniedDllPattern = '^(msvcp|vcruntime|ucrtbase|concrt|vccorlib|msvcr|cudart|cublas|nvcuda)'
$DelayDlls = @('vulkan-1.dll')
$LoadFlagSystem32 = 0x800

function Step([string]$Text) { Write-Host ''; Write-Host "== $Text" }

# Runs a program; fails the script when it exits with an error. Native
# programs write progress to stderr, so errors are judged by the exit code
# only.
# $LASTEXITCODE is cleared first: a command that never started (a blocked
# pnpm.ps1, a missing program) must not pass on an earlier exit code.
function Invoke-Checked([string]$What, [scriptblock]$Command) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $errorsBefore = $Error.Count
    try { & $Command } catch { Fail "$What could not run: $_" } finally { $ErrorActionPreference = $previous }
    Assert-NativeExit $What $errorsBefore
}

function Assert-NativeExit([string]$What, [int]$ErrorsBefore) {
    if ($null -eq $LASTEXITCODE) {
        $reason = if ($Error.Count -gt $ErrorsBefore) { ": $($Error[0])" } else { '' }
        Fail "$What did not run a program$reason"
    }
    if ($LASTEXITCODE -ne 0) { Fail "$What failed (exit code $LASTEXITCODE)" }
}

# Output lines of a program, failing on an error exit code.
function Get-Output([string]$What, [scriptblock]$Command) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $errorsBefore = $Error.Count
    try { $lines = @(& $Command 2>$null) } catch { Fail "$What could not run: $_" } finally { $ErrorActionPreference = $previous }
    Assert-NativeExit $What $errorsBefore
    # The comma keeps a one-line result an array (PowerShell unrolls it).
    return ,$lines
}

function Test-Command([string]$Name) { [bool](Get-Command $Name -ErrorAction SilentlyContinue) }

# Loads the x64 Visual C++ environment (vcvars64.bat) into this session.
function Import-VsEnvironment {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path -LiteralPath $vswhere)) { Fail "vswhere.exe not found: install Visual Studio Build Tools with C++" }
    $install = Get-Output 'vswhere' { & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath }
    if (-not $install) { Fail "no Visual Studio with the x64 C++ tools found" }
    $vcvars = Join-Path $install[0] 'VC\Auxiliary\Build\vcvars64.bat'
    if (-not (Test-Path -LiteralPath $vcvars)) { Fail "$vcvars not found" }
    $lines = Get-Output 'vcvars64.bat' { cmd /c "`"$vcvars`" >nul 2>&1 && set" }
    foreach ($line in $lines) {
        if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process') }
    }
}

# ---- 1. Preflight: tools ------------------------------------------------------
Step 'Tools'
if (-not (Test-Command 'cl.exe')) { Import-VsEnvironment }
if (-not (Test-Command 'cl.exe')) { Fail 'cl.exe not found after loading vcvars64.bat' }
if (-not $env:VULKAN_SDK) { $env:VULKAN_SDK = [Environment]::GetEnvironmentVariable('VULKAN_SDK', 'Machine') }
if (-not $env:VULKAN_SDK -or -not (Test-Path (Join-Path $env:VULKAN_SDK 'Bin\glslc.exe'))) {
    Fail 'the Vulkan SDK was not found (VULKAN_SDK with Bin\glslc.exe)'
}
$env:PATH = (Join-Path $env:VULKAN_SDK 'Bin') + ';' + $env:PATH
if (-not $env:LIBCLANG_PATH -and (Test-Path 'C:\Program Files\LLVM\bin\libclang.dll')) {
    $env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
}
foreach ($tool in 'cargo', 'cmake', 'ninja', 'node', 'pnpm', 'git', 'dumpbin') {
    if (-not (Test-Command $tool)) { Fail "$tool not found on PATH" }
}
Write-Host "Vulkan SDK: $(Split-Path -Leaf $env:VULKAN_SDK)"

# ---- 2. Clean worktree (everything except spikes/) ---------------------------
Step 'Git worktree'
$status = Get-Output 'git status' { git -C $Root status --porcelain -- . ':(exclude)spikes' }
$Dirty = $status.Count -gt 0
if ($Dirty) {
    if ($AllowDirty) { Write-Warning 'uncommitted changes or untracked files outside spikes/ (-AllowDirty)' }
    else { Fail 'uncommitted changes or untracked files outside spikes/. Commit them, or pass -AllowDirty.' }
} else {
    Write-Host 'clean'
}
# Taken once, so the printed commit is the one that was built.
$Commit = (Get-Output 'git rev-parse' { git -C $Root rev-parse HEAD })[0]
Write-Host "commit: $($Commit.Substring(0, 7))"

# ---- 3. Preflight: no running nogoji, no cuda ---------------------------------
Step 'Running nogoji'
$running = Get-Output 'tasklist' { tasklist /FI 'IMAGENAME eq nogoji.exe' /FO CSV /NH }
if (($running -join "`n") -match '"nogoji\.exe"') { Fail 'quit nogoji first (the launch check needs it stopped)' }
Write-Host 'not running'

Step 'Features'
# The build passes exactly `--features vulkan`; cuda must not come in
# through another feature either, default included (DLL search, build.rs).
# Only the `cuda = [...]` line itself may name cuda.
$cargoToml = Get-Content -Raw -Encoding UTF8 (Join-Path $Tauri 'Cargo.toml')
if ($cargoToml -notmatch '(?ms)^\[features\]\s*$(?<body>.*?)(?=^\[|\z)') { Fail 'no [features] table in Cargo.toml' }
$featureLines = @($Matches['body'] -split "`n" | ForEach-Object { ($_ -replace '#.*$', '').Trim() } | Where-Object { $_ })
$cudaChain = @($featureLines | Where-Object { $_ -match 'cuda' -and $_ -notmatch '^cuda\s*=' })
if ($cudaChain.Count -gt 0) { Fail ("a feature other than cuda turns cuda on, which the release build refuses:`n  " + ($cudaChain -join "`n  ")) }
Write-Host 'vulkan (no cuda)'

# ---- 3b. Preflight: files for the launch check -------------------------------
# Checked now, so a missing file fails in seconds instead of after the build.
Step 'Launch check files'
$launchArgs = @()
if ($ModelsDir) { $launchArgs = @('--models-dir', $ModelsDir) }
Invoke-Checked 'launch_check --check-sources' { node (Join-Path $Root 'tools\run_python.mjs') (Join-Path $Root 'tools\launch_check.py') --check-sources @launchArgs }

# (e), first half: the notices files are current. Checked before the build
# too, so a stale file fails in seconds.
Step 'Notices'
Invoke-Checked 'third_party_notices --check' { node (Join-Path $Root 'tools\run_python.mjs') (Join-Path $Root 'tools\third_party_notices.py') --check }

# ---- 4. Build ---------------------------------------------------------------
Step 'Build'
$env:CARGO_TARGET_DIR = $TargetDir
# The C runtime: the Rust side and llama.cpp both link it statically
# (Tauri's build keeps the UCRT from Windows); see put_crt_env in
# dll_search.rs.
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:LLAMA_STATIC_CRT = '1'
$env:CMAKE_MSVC_RUNTIME_LIBRARY = 'MultiThreaded'
$env:CMAKE_GENERATOR = 'Ninja'
# A debug C runtime in llama.cpp would be a second copy of the environment.
Remove-Item Env:LLAMA_LIB_PROFILE -ErrorAction SilentlyContinue
# Inherited settings that would change the build; this script sets its own.
foreach ($name in 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_TARGET', 'CARGO_BUILD_RUSTFLAGS',
    'CMAKE_ARGS', 'CMAKE_TOOLCHAIN_FILE', 'CMAKE_BUILD_TYPE', 'CMAKE_GENERATOR_PLATFORM',
    'CMAKE_GENERATOR_TOOLSET', 'CFLAGS', 'CXXFLAGS', 'LDFLAGS', 'CL', '_CL_', 'LINK', '_LINK_') {
    Remove-Item "Env:$name" -ErrorAction SilentlyContinue
}
foreach ($name in @(Get-ChildItem Env: | Where-Object { $_.Name -like 'GGML_*' -or ($_.Name -like 'LLAMA_*' -and $_.Name -ne 'LLAMA_STATIC_CRT') } | ForEach-Object Name)) {
    Remove-Item "Env:$name"
}
Write-Host "target: $TargetDir"
# Drop old outputs so a stale installer can never be picked up.
foreach ($folder in $Release, (Join-Path $Release 'bundle'), $NsisOut) {
    if ((Test-Path -LiteralPath $folder) -and ((Get-Item -LiteralPath $folder -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Fail "$folder is a junction or symbolic link"
    }
}
if (Test-Path -LiteralPath $NsisOut) { Remove-Item -LiteralPath $NsisOut -Recurse -Force }
Push-Location $App
try {
    Invoke-Checked 'pnpm install' { pnpm install --frozen-lockfile }
    # '--' quoted: Windows PowerShell drops a bare -- instead of passing it.
    Invoke-Checked 'pnpm tauri build' { pnpm tauri build '--' --features vulkan --locked }
} finally {
    Pop-Location
}

# The build must not have changed the tree or the commit (a generated file,
# a lockfile touched by pnpm).
$statusAfter = Get-Output 'git status' { git -C $Root status --porcelain -- . ':(exclude)spikes' }
$commitAfter = (Get-Output 'git rev-parse' { git -C $Root rev-parse HEAD })[0]
if ($commitAfter -ne $Commit) { Fail "HEAD moved during the build ($Commit -> $commitAfter)" }
if (($statusAfter -join "`n") -ne ($status -join "`n")) {
    Fail ("the build changed the worktree:`n  " + ($statusAfter -join "`n  "))
}

# ---- 5. Locate outputs ------------------------------------------------------
Step 'Outputs'
$Exe = Join-Path $Release 'nogoji.exe'
if (-not (Test-Path -LiteralPath $Exe)) { Fail "$Exe not found" }
$installers = @(Get-ChildItem -LiteralPath $NsisOut -Filter '*-setup.exe' -File -ErrorAction SilentlyContinue)
if ($installers.Count -ne 1) { Fail "expected exactly one *-setup.exe in $NsisOut" }
$Installer = $installers[0].FullName
$Nsi = Join-Path $Release 'nsis\x64\installer.nsi'
if (-not (Test-Path -LiteralPath $Nsi)) { Fail "$Nsi not found" }
Write-Host "exe:       $Exe"
Write-Host "installer: $Installer"

# ---- 6a. Imports --------------------------------------------------------------
Step '(a) Imports'
$deps = Get-Output 'dumpbin /dependents' { dumpbin /nologo /dependents $Exe }
$section = ''
$normal = @()
$delay = @()
foreach ($line in $deps) {
    if ($line -match 'Image has the following dependencies') { $section = 'normal'; continue }
    if ($line -match 'Image has the following delay load dependencies') { $section = 'delay'; continue }
    if ($line -match '^\s*Summary') { $section = ''; continue }
    $name = $line.Trim().ToLowerInvariant()
    if (-not $name -or -not $section) { continue }
    if ($section -eq 'normal') { $normal += $name } else { $delay += $name }
}
if ($normal.Count -eq 0) { Fail 'dumpbin listed no dependencies' }
$problems = @()
foreach ($dll in ($normal | Sort-Object -Unique)) {
    if ($dll -match $DeniedDllPattern) { $problems += "$dll (a runtime DLL that must not be imported by name)" }
    elseif ($dll -match '^api-ms-win-[a-z0-9-]+-l\d+-\d+-\d+\.dll$') { continue }
    elseif ($DelayDlls -contains $dll) { $problems += "$dll (must be a delay import only)" }
    elseif ($AllowedDlls -notcontains $dll) { $problems += "$dll (not in the allow-list)" }
}
$delaySorted = @($delay | Sort-Object -Unique)
if (($delaySorted -join ',') -ne (($DelayDlls | Sort-Object) -join ',')) {
    $problems += "delay imports are [$($delaySorted -join ', ')], expected [$($DelayDlls -join ', ')]"
}
$loadConfig = Get-Output 'dumpbin /loadconfig' { dumpbin /nologo /loadconfig $Exe }
$flagLine = @($loadConfig | Where-Object { $_ -match '^\s*([0-9A-Fa-f]+)\s+Dependent Load Flag' })
if ($flagLine.Count -ne 1) { $problems += 'no Dependent Load Flag in the load config' }
else {
    $null = $flagLine[0] -match '^\s*([0-9A-Fa-f]+)\s+Dependent Load Flag'
    $flag = [Convert]::ToUInt32($Matches[1], 16)
    if ($flag -ne $LoadFlagSystem32) { $problems += ('Dependent Load Flag is 0x{0:X}, expected 0x{1:X}' -f $flag, $LoadFlagSystem32) }
}
if ($problems.Count -gt 0) { Fail ("imports:`n  " + ($problems -join "`n  ")) }
Write-Host "ok: $($normal.Count) DLLs (allow-list and API sets), delay: $($delaySorted -join ', '), Dependent Load Flag 0x800"

# ---- 6b. Vulkan delay imports ---------------------------------------------------
Step '(b) Vulkan delay imports'
$imports = Get-Output 'dumpbin /imports' { dumpbin /nologo /imports $Exe }
$inDelay = $false
$inVulkan = $false
$delayFunctions = @()
foreach ($line in $imports) {
    if ($line -match 'following delay load imports') { $inDelay = $true; continue }
    if (-not $inDelay) { continue }
    if ($line -match '^\s*Summary') { break }
    if ($line -match '^\s{4}(\S+\.dll)\s*$') { $inVulkan = ($Matches[1].ToLowerInvariant() -eq 'vulkan-1.dll'); continue }
    if ($inVulkan -and $line -match '^\s+[0-9A-Fa-f]{8,16}\s+[0-9A-Fa-f]+\s+(\w+)\s*$') { $delayFunctions += $Matches[1] }
}
$listed = @([regex]::Matches((Get-Content -Raw -Encoding UTF8 $DllSearch), 'const\s+VULKAN_IMPORTS[^=]*=\s*\[(?<body>[^\]]*)\]'))
if ($listed.Count -ne 1) { Fail "VULKAN_IMPORTS not found in $DllSearch" }
$listedBody = ($listed[0].Groups['body'].Value -split "`n" | ForEach-Object { $_ -replace '//.*$', '' }) -join "`n"
$expected = @([regex]::Matches($listedBody, 'c"(\w+)"') | ForEach-Object { $_.Groups[1].Value } | Sort-Object)
$actual = @($delayFunctions | Sort-Object -Unique)
if ($expected.Count -eq 0) { Fail 'VULKAN_IMPORTS is empty' }
if (($expected -join ',') -cne ($actual -join ',')) {
    Fail "the exe delay-imports [$($actual -join ', ')] from vulkan-1.dll, VULKAN_IMPORTS lists [$($expected -join ', ')]. Update VULKAN_IMPORTS in dll_search.rs."
}
Write-Host "ok: $($actual -join ', ')"

# ---- 6c. Template guard -----------------------------------------------------
Step '(c) NSIS template'
$nsiLines = @(Get-Content -Encoding UTF8 $Nsi | ForEach-Object { $_.Trim() })
function Find-Line([string]$Text) { [array]::IndexOf($nsiLines, $Text) }
function Find-First([string]$Pattern) {
    for ($i = 0; $i -lt $nsiLines.Count; $i++) { if ($nsiLines[$i] -match $Pattern) { return $i } }
    return -1
}
# The trimmed lines of one Function or Section, without its first and last
# line; empty when it is not there.
function Get-Block([string]$Open, [string]$Close) {
    $from = Find-Line $Open
    if ($from -lt 0) { return ,@() }
    for ($i = $from + 1; $i -lt $nsiLines.Count; $i++) {
        if ($nsiLines[$i] -eq $Close) {
            if ($i -eq $from + 1) { return ,@() }
            return ,@($nsiLines[($from + 1)..($i - 1)])
        }
    }
    return ,@()
}
$missing = @()
$hooksInclude = Find-First ('^!include\s+"' + [regex]::Escape($Hooks) + '"$')
$firstSection = Find-First '^Section\s'
$firstPage = Find-First '^!insertmacro\s+MUI_PAGE_'
$utils = Find-Line '!include "utils.nsh"'
$fileFunc = Find-Line '!include FileFunc.nsh'
if ($hooksInclude -lt 0) { $missing += 'the !include of installer-hooks.nsh' }
elseif ($firstSection -lt $hooksInclude -or $firstPage -lt $hooksInclude) { $missing += 'installer-hooks.nsh included before every Section and MUI page' }
elseif ($utils -lt 0 -or $fileFunc -lt 0 -or $utils -gt $hooksInclude -or $fileFunc -gt $hooksInclude) { $missing += 'utils.nsh and FileFunc.nsh included before installer-hooks.nsh' }
foreach ($line in @(
        'Var UpdateMode',
        'Var DeleteAppDataCheckboxState',
        '!define INSTALLMODE "currentUser"',
        '!define MANUKEY "Software\${MANUFACTURER}"',
        '!define MANUPRODUCTKEY "${MANUKEY}\${PRODUCTNAME}"'
    )) {
    if ((Find-Line $line) -lt 0) { $missing += $line }
}
# Where the two variables are set: a template that keeps the Var lines but
# stops setting them would leave the hooks reading 0.
$assignments = @(
    @('Function .onInit', 'StrCpy $UpdateMode 1'),
    @('Function un.onInit', 'StrCpy $UpdateMode 1'),
    @('Function un.ConfirmLeave', 'SendMessage $DeleteAppDataCheckbox ${BM_GETCHECK} 0 0 $DeleteAppDataCheckboxState')
)
foreach ($pair in $assignments) {
    $body = Get-Block $pair[0] 'FunctionEnd'
    if ($body -notcontains $pair[1]) { $missing += "$($pair[1]) in $($pair[0])" }
}
# Section WebView2: the registry check the hooks repeat, and the unquoted
# ExecWait, inside that Section.
$webView2Section = Get-Block 'Section WebView2' 'SectionEnd'
foreach ($line in @(
        'ExecWait "$6 ${WEBVIEW2INSTALLERARGS} /install" $1',
        'ReadRegStr $4 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"',
        'ReadRegStr $4 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"',
        'ReadRegStr $4 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"'
    )) {
    if ($webView2Section -notcontains $line) { $missing += "$line in Section WebView2" }
}
# The hooks repeat the template's WebView2 GUID; the two must agree.
$templateGuid = @($nsiLines | Where-Object { $_ -match '^!define\s+WEBVIEW2APPGUID\s+"(\{[0-9A-Fa-f-]+\})"$' } | ForEach-Object { $Matches[1] })
$hooksCode = @(Get-Content -Encoding UTF8 $Hooks | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith(';') -and -not $_.StartsWith('#') })
$hooksGuid = @($hooksCode | Where-Object { $_ -match '^!define\s+NOGOJI_WEBVIEW2_CLIENT_REG\s+"[^"]*(\{[0-9A-Fa-f-]+\})"$' } | ForEach-Object { $Matches[1] })
if ($templateGuid.Count -ne 1 -or $hooksGuid.Count -ne 1 -or $templateGuid[0] -ne $hooksGuid[0]) {
    $missing += "WEBVIEW2APPGUID [$($templateGuid -join ', ')] and the GUID in NOGOJI_WEBVIEW2_CLIENT_REG [$($hooksGuid -join ', ')] must be one and the same"
}
foreach ($name in 'BUNDLEID', 'MAINBINARYNAME', 'PRODUCTNAME') {
    if ((Find-First ('^!define\s+' + $name + '\s+"[^"]+"$')) -lt 0) { $missing += "!define $name" }
}
if ((Find-First 'MUI_CUSTOMFUNCTION_GUIINIT') -ge 0) { $missing += 'the template must not define MUI_CUSTOMFUNCTION_GUIINIT' }
# The "delete app data" block, line for line, through its ${EndIf}: so the
# two RmDir /r lines are known to be inside it. Lines 3-7 are copied in the
# hooks' NSIS_HOOK_POSTUNINSTALL.
$appDataBlock = @(
    '${If} $DeleteAppDataCheckboxState = 1',
    '${AndIf} $UpdateMode <> 1',
    'DeleteRegKey SHCTX "${MANUPRODUCTKEY}"',
    'DeleteRegKey /ifempty SHCTX "${MANUKEY}"',
    'DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"',
    'DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"',
    'DeleteRegKey /ifempty HKCU "${MANUKEY}"',
    'SetShellVarContext current',
    'RmDir /r "$APPDATA\${BUNDLEID}"',
    'RmDir /r "$LOCALAPPDATA\${BUNDLEID}"',
    '${EndIf}'
)
$code = @($nsiLines | Where-Object { $_ -and -not $_.StartsWith(';') })
$start = [array]::IndexOf($code, $appDataBlock[0])
if ($start -lt 0 -or $start + $appDataBlock.Count -gt $code.Count) { $missing += 'the "delete app data" block' }
else {
    for ($i = 1; $i -lt $appDataBlock.Count; $i++) {
        if ($code[$start + $i] -ne $appDataBlock[$i]) { $missing += "the ""delete app data"" block: expected '$($appDataBlock[$i])', found '$($code[$start + $i])'"; break }
    }
}
foreach ($line in $appDataBlock[2..6]) {
    if ($hooksCode -notcontains $line) { $missing += "installer-hooks.nsh no longer copies (outside a comment): $line" }
}
$rmdirs = @($nsiLines | Where-Object { $_ -match '^RmDir\s+/r\s' })
$expectedRmdirs = @('RmDir /r "$APPDATA\${BUNDLEID}"', 'RmDir /r "$LOCALAPPDATA\${BUNDLEID}"')
if ((($rmdirs | Sort-Object) -join '|') -ne (($expectedRmdirs | Sort-Object) -join '|')) {
    $missing += "RmDir /r lines are [$($rmdirs -join '; ')], expected only [$($expectedRmdirs -join '; ')]"
}
# What goes into the installer: the exe checked above, the notices, and the
# WebView2 bootstrapper. Another file (a DLL, a sidecar) would not be checked.
$mainBinary = @($nsiLines | Where-Object { $_ -match '^!define\s+MAINBINARYSRCPATH\s+"([^"]+)"$' } | ForEach-Object { $Matches[1] })
if ($mainBinary.Count -ne 1 -or $mainBinary[0] -ne $Exe) { $missing += "MAINBINARYSRCPATH is [$($mainBinary -join ', ')], expected $Exe" }
$packed = @($nsiLines | Where-Object { $_ -match '^File\s' })
$packedOk = @(
    '^File "\$\{MAINBINARYSRCPATH\}"$',
    '^File /a "/oname=THIRD_PARTY_NOTICES\.txt" "[^"]+\\THIRD_PARTY_NOTICES\.windows\.txt"$',
    '^File "/oname=\$TEMP\\MicrosoftEdgeWebview2Setup\.exe" "\$\{WEBVIEW2BOOTSTRAPPERPATH\}"$'
)
# The template always has the offline runtime installer's File line, in a
# branch makensis compiles only for webviewInstallMode offlineInstaller. It
# is accepted only while its path is empty: an embedded offline installer
# would not be signature-checked by (d).
if ((Find-Line '!define WEBVIEW2INSTALLERPATH ""') -ge 0) {
    $packedOk += '^File "/oname=\$TEMP\\MicrosoftEdgeWebView2RuntimeInstaller\.exe" "\$\{WEBVIEW2INSTALLERPATH\}"$'
}
foreach ($line in $packed) {
    if (-not ($packedOk | Where-Object { $line -cmatch $_ })) { $missing += "the installer packs a file this script does not check: $line" }
}
if ($missing.Count -gt 0) {
    Fail ("the rendered installer.nsi no longer matches what installer-hooks.nsh relies on (re-check the hooks against the new tauri-cli template):`n  " + ($missing -join "`n  "))
}
Write-Host 'ok: every template line the hooks rely on is there'

# ---- 6d. WebView2 bootstrapper -----------------------------------------------
Step '(d) WebView2 bootstrapper'
$bootstrapperLine = @($nsiLines | Where-Object { $_ -match '^!define\s+WEBVIEW2BOOTSTRAPPERPATH\s+"([^"]+)"$' })
if ($bootstrapperLine.Count -ne 1) { Fail 'installer.nsi does not embed a WebView2 bootstrapper (webviewInstallMode embedBootstrapper)' }
$null = $bootstrapperLine[0] -match '"([^"]+)"'
$bootstrapper = $Matches[1]
if (-not (Test-Path -LiteralPath $bootstrapper)) { Fail "$bootstrapper not found" }
# Valid: the file is unchanged and the chain ends at a trusted root.
$signature = Get-AuthenticodeSignature -LiteralPath $bootstrapper
if ($signature.Status -ne 'Valid') { Fail "the WebView2 bootstrapper's signature is $($signature.Status)" }
$signer = $signature.SignerCertificate
if ($signer.Subject -notmatch '(^|,\s*)O=Microsoft Corporation(,|$)') {
    Fail "the WebView2 bootstrapper is signed by $($signer.Subject), not Microsoft Corporation"
}
if (-not ($signer.EnhancedKeyUsageList | Where-Object { $_.ObjectId -eq '1.3.6.1.5.5.7.3.3' })) {
    Fail 'the WebView2 bootstrapper is not signed with a code-signing certificate'
}
if (-not $signature.TimeStamperCertificate) { Fail 'the WebView2 bootstrapper signature has no timestamp' }
Write-Host "ok: signed by Microsoft Corporation ($($signature.SignerCertificate.Thumbprint))"

# ---- 6e. Notices and version ---------------------------------------------------
Step '(e) Notices and version'
Invoke-Checked 'third_party_notices --check' { node (Join-Path $Root 'tools\run_python.mjs') (Join-Path $Root 'tools\third_party_notices.py') --check }
$conf = Get-Content -Raw -Encoding UTF8 $Conf | ConvertFrom-Json
if (-not ($conf.PSObject.Properties.Name -contains 'version') -or -not $conf.version) { Fail 'tauri.conf.json has no version' }
$confVersion = $conf.version
$exeVersion = (Get-Item -LiteralPath $Exe).VersionInfo.ProductVersion
if ($exeVersion -ne $confVersion) { Fail "version mismatch: tauri.conf.json=$confVersion nogoji.exe=$exeVersion" }
Write-Host "ok: version $exeVersion"

# ---- 7. Launch check on the release binary ---------------------------------
Step 'Launch check'
Invoke-Checked 'launch_check' { node (Join-Path $Root 'tools\run_python.mjs') (Join-Path $Root 'tools\launch_check.py') --no-build --binary $Exe @launchArgs }

# ---- 8. Checksum ------------------------------------------------------------
Step 'Checksum'
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Installer).Hash.ToLowerInvariant()
$sums = Join-Path $NsisOut 'SHA256SUMS-windows.txt'
# `sha256sum -c` format; LF so it reads the same on every OS.
[IO.File]::WriteAllText($sums, "$hash  $(Split-Path -Leaf $Installer)`n", (New-Object Text.UTF8Encoding $false))
$size = (Get-Item -LiteralPath $Installer).Length
if ($Dirty) { $Commit = "$Commit (dirty)" }
Write-Host "commit:    $Commit"
Write-Host "installer: $Installer"
Write-Host ('size:      {0} bytes ({1} MiB)' -f $size, [math]::Floor($size / 1MB))
Write-Host "sha256:    $hash"
Write-Host "sums:      $sums"
