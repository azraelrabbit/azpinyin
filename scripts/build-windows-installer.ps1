#Requires -Version 5.1
<#
.SYNOPSIS
    一键打包 Windows x64 正规图形安装包（dist\azpinyin-Setup-<version>-x64.exe）。
.DESCRIPTION
    自动完成：
    1. 编译 azpinyin-daemon / azpinyin-settings / azpinyin-tsf（默认使用已开 opt-level=2 的 dev 产物，加 -Release 启用 LTO + strip）；
    2. 预置标准版与 uiAccess=true 清单版 azpinyin-daemon.exe（使用 Windows SDK mt.exe，用户电脑无需安装 SDK 或 PowerShell）；
    3. 调用 NSIS (makensis.exe) 使用 LZMA Solid 压缩产出单文件图形安装器。
.PARAMETER Release
    使用 cargo --release（LTO + strip）编译发布产物。
.PARAMETER SkipBuild
    跳过 cargo build，直接打包已有编译产物。
.PARAMETER IncludeGram
    将本地万象 .gram（366 MB）一并打入全量离线安装包（默认精简离线包，仅内置词典，.gram 可在设置中心一键下载）。
.PARAMETER Version
    指定安装包版本号（默认按 Cargo.toml 基础版本 + Git 提交数自动递增，如 0.1.0.8）。
.PARAMETER Bump
    将 Cargo.toml 与 macOS Info.plist 语义化版本号就地递增（patch / minor / major）后再打包。
#>
param(
    [switch]$Release,
    [switch]$SkipBuild,
    [switch]$IncludeGram,
    [string]$Version = "",
    [ValidateSet("", "patch", "minor", "major")]
    [string]$Bump = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path

# 1. 自动计算或递增版本号
$cargoTomlPath = Join-Path $RepoRoot "Cargo.toml"
$cargoToml = Get-Content $cargoTomlPath -Raw
$baseVersion = if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') { $Matches[1] } else { "0.1.0" }

if ($Bump -and ($baseVersion -match '^(\d+)\.(\d+)\.(\d+)')) {
    $maj = [int]$Matches[1]; $min = [int]$Matches[2]; $pat = [int]$Matches[3]
    switch ($Bump) {
        "major" { $maj++; $min = 0; $pat = 0 }
        "minor" { $min++; $pat = 0 }
        "patch" { $pat++ }
    }
    $newVer = "$maj.$min.$pat"
    $updatedToml = [regex]::Replace($cargoToml, '(?m)^(version\s*=\s*")[^"]+(")', "`${1}$newVer`${2}", 1)
    [System.IO.File]::WriteAllText($cargoTomlPath, $updatedToml, [System.Text.UTF8Encoding]::new($false))
    foreach ($plistRel in @("frontends\macos-imkit\Info.plist", "frontends\macos-imkit\SettingsInfo.plist")) {
        $plistFull = Join-Path $RepoRoot $plistRel
        if (Test-Path $plistFull) {
            $plistTxt = Get-Content $plistFull -Raw
            $plistTxt = [regex]::Replace($plistTxt, '(<key>CFBundleShortVersionString</key>\s*<string>)[^<]+(</string>)', "`${1}$newVer`${2}")
            [System.IO.File]::WriteAllText($plistFull, $plistTxt, [System.Text.UTF8Encoding]::new($false))
        }
    }
    $baseVersion = $newVer
    if (-not $Version) { $Version = $newVer }
    Write-Host "已递增语义化版本号 -> $newVer" -ForegroundColor Green
}

if (-not $Version) {
    $gitRev = (& git -C $RepoRoot rev-list --count HEAD 2>$null)
    if ($LASTEXITCODE -eq 0 -and $gitRev -match '^\d+$') {
        $Version = "$baseVersion.$($gitRev.Trim())"
    } else {
        $Version = $baseVersion
    }
}

# 生成严格 4 段纯数字 VIProductVersion (X.Y.Z.W)，兼容预发布后缀（如 0.2.0-beta.1 -> 0.2.0.0）
$cleanNumeric = ($Version -split '-')[0]
$verParts = @($cleanNumeric -split '\.' | Where-Object { $_ -match '^\d+$' })
while ($verParts.Count -lt 4) { $verParts += "0" }
$ViVersion = ($verParts[0..3]) -join "."
Write-Host "打包版本号: $Version (PE VIProductVersion: $ViVersion)" -ForegroundColor Cyan

# 2. 查找 MSVC / Windows SDK / NSIS 工具链
$msvc = Get-ChildItem 'C:\Program Files*\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*' -ErrorAction SilentlyContinue |
    Where-Object { Test-Path (Join-Path $_.FullName 'lib\x64\msvcrt.lib') } |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName
$mtExe = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\mt.exe' -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending |
    Select-Object -First 1 -ExpandProperty FullName
$sdkBin = if ($mtExe) { Split-Path $mtExe -Parent } else { $null }

$makensis = @(
    (Get-Command makensis.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source),
    'C:\Program Files (x86)\NSIS\makensis.exe',
    'C:\Program Files\NSIS\makensis.exe'
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1

if (-not $makensis) {
    Write-Error "未找到 NSIS (makensis.exe)。请先安装 NSIS 3.x：winget install NSIS.NSIS"
    exit 1
}

# 3. 编译 Rust 产物
$profileSubdir = if ($Release) { "release" } else { "debug" }
if (-not $SkipBuild) {
    Write-Host "=== [1/4] 编译 Rust 组件 ($profileSubdir) ===" -ForegroundColor Cyan
    if ($msvc -and $sdkBin) {
        $sdkLibRoot = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Lib\*' -ErrorAction SilentlyContinue |
            Where-Object { Test-Path (Join-Path $_.FullName 'um\x64\kernel32.lib') } |
            Sort-Object FullName -Descending |
            Select-Object -First 1 -ExpandProperty FullName
        $env:PATH = "$msvc\bin\Hostx64\x64;$sdkBin;$env:PATH"
        if ($sdkLibRoot) {
            $env:LIB = "$msvc\lib\x64;$sdkLibRoot\um\x64;$sdkLibRoot\ucrt\x64"
        }
    }
    $env:AZPINYIN_VERSION = $Version
    $gitCommit = (git -C $RepoRoot rev-parse --short HEAD 2>$null)
    if ($gitCommit) { $env:AZPINYIN_GIT_COMMIT = $gitCommit.Trim() }
    $cargoArgs = @("build", "--manifest-path", (Join-Path $RepoRoot "Cargo.toml"), "-p", "azpinyin-daemon", "-p", "azpinyin-settings", "-p", "azpinyin-tsf")
    if ($Release) { $cargoArgs += "--release" }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$binDir = Join-Path $RepoRoot "target\$profileSubdir"
foreach ($req in @("azpinyin-daemon.exe", "azpinyin-settings.exe", "azpinyin_tsf.dll")) {
    $p = Join-Path $binDir $req
    if (-not (Test-Path $p)) {
        Write-Error "缺少编译产物: $p"
        exit 1
    }
}

# 4. 准备打包暂存目录并预注入 uiAccess=true 清单
Write-Host "=== [2/4] 准备暂存目录并注入 uiAccess=true 清单 ===" -ForegroundColor Cyan
$stageDir = Join-Path $RepoRoot "target\installer-stage"
if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $stageDir "data\raw") -Force | Out-Null

Copy-Item (Join-Path $binDir "azpinyin-daemon.exe") (Join-Path $stageDir "azpinyin-daemon.exe") -Force
Copy-Item (Join-Path $binDir "azpinyin-settings.exe") (Join-Path $stageDir "azpinyin-settings.exe") -Force
Copy-Item (Join-Path $binDir "azpinyin_tsf.dll") (Join-Path $stageDir "azpinyin_tsf.dll") -Force

$nsiDefs = @(
    "/DAPP_VERSION=$Version",
    "/DVI_VERSION=$ViVersion",
    "/DSTAGE_DIR=$stageDir",
    "/DREPO_ROOT=$RepoRoot"
)

$manifestFile = Join-Path $RepoRoot "packaging\windows\azpinyin-daemon-uiaccess.manifest"
if ($mtExe -and (Test-Path $manifestFile)) {
    $uiAccessBin = Join-Path $stageDir "azpinyin-daemon-uiaccess.exe"
    Copy-Item (Join-Path $stageDir "azpinyin-daemon.exe") $uiAccessBin -Force
    & $mtExe -nologo -manifest $manifestFile "-outputresource:$uiAccessBin;#1"
    if ($LASTEXITCODE -eq 0) {
        $nsiDefs += "/DHAS_UIACCESS_DAEMON=1"
        Write-Host "  已预置 uiAccess=true 清单版 azpinyin-daemon-uiaccess.exe"
    } else {
        Write-Warning "  mt.exe 注入失败（退出码 $LASTEXITCODE），将仅打包标准版引擎。"
    }
} else {
    Write-Warning "  未找到 mt.exe，将仅打包标准版引擎。"
}

$srcDict = Join-Path $RepoRoot "data\azpinyin.azdict"
if (Test-Path $srcDict) {
    Copy-Item $srcDict (Join-Path $stageDir "data\azpinyin.azdict") -Force
    $nsiDefs += "/DHAS_AZDICT=1"
    $dictMb = [math]::Round((Get-Item $srcDict).Length / 1MB, 1)
    Write-Host "  已纳入词典: azpinyin.azdict ($dictMb MB)"
} else {
    Write-Warning "  未找到 data\azpinyin.azdict，安装包将仅含内置精简词库。"
}

$suffix = if ($IncludeGram) { "-full" } else { "" }
if ($IncludeGram) {
    $gramCandidates = @(
        (Join-Path $RepoRoot "data\raw\wanxiang-lts-zh-hans.gram"),
        (Join-Path $RepoRoot "data\raw\zh-hans-t-essay-bgw.gram")
    )
    $gramSrc = $gramCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($gramSrc) {
        $gramName = Split-Path $gramSrc -Leaf
        Copy-Item $gramSrc (Join-Path $stageDir "data\raw\$gramName") -Force
        $nsiDefs += "/DINCLUDE_GRAM=1"
        $nsiDefs += "/DGRAM_BASENAME=$gramName"
        $gramMb = [math]::Round((Get-Item $gramSrc).Length / 1MB, 1)
        Write-Host "  已纳入全量语言模型: $gramName ($gramMb MB)"
    } else {
        Write-Warning "  指定了 -IncludeGram 但未在 data\raw\ 中找到 .gram 文件，已跳过。"
        $suffix = ""
    }
}

# 5. 生成 NSIS 单文件安装包
Write-Host "=== [3/4] 调用 NSIS (LZMA Solid) 生成安装包 ===" -ForegroundColor Cyan
$distDir = Join-Path $RepoRoot "dist"
New-Item -ItemType Directory -Path $distDir -Force | Out-Null
$outFile = Join-Path $distDir "azpinyin-Setup-$Version-x64$suffix.exe"
$nsiDefs += "/DOUT_FILE=$outFile"

$nsiScript = Join-Path $RepoRoot "packaging\windows\azpinyin.nsi"
& $makensis /INPUTCHARSET UTF8 /V2 @nsiDefs $nsiScript
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 6. 输出产物校验信息
Write-Host "=== [4/4] 打包完成 ===" -ForegroundColor Green
$item = Get-Item $outFile
$sizeMb = [math]::Round($item.Length / 1MB, 2)
$sha256 = (Get-FileHash $outFile -Algorithm SHA256).Hash
Write-Host "  安装包路径 : $outFile"
Write-Host "  压缩后体积 : $sizeMb MB"
Write-Host "  SHA-256   : $sha256"
