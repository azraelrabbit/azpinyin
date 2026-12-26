#Requires -Version 5.1
<#
.SYNOPSIS
    一键安装 azpinyin 中文拼音输入法到 C:\Program Files\azpinyin（含本机自签 uiAccess=true、开始菜单置顶、开机自启、UWP/LPAC 权限）。
.DESCRIPTION
    请以管理员身份运行：
      powershell -ExecutionPolicy Bypass -File d:\workroot\github-private\azpinyin\scripts\install-windows.ps1
#>
param(
    [string]$InstallDir = "C:\Program Files\azpinyin",
    [string]$SourceRoot = (Resolve-Path "$PSScriptRoot\..").Path,
    [switch]$SkipStartup,
    [switch]$SkipUiAccess
)

$ErrorActionPreference = "Stop"

# 1. 管理员权限检查
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)
if (-not $isAdmin) {
    Write-Error "请以管理员身份运行此脚本（右键 PowerShell -> 以管理员身份运行）。"
    exit 1
}

$binDir = Join-Path $SourceRoot "target\debug"
$srcDaemon = Join-Path $binDir "azpinyin-daemon.exe"
$srcSettings = Join-Path $binDir "azpinyin-settings.exe"
$srcTsf = Join-Path $binDir "azpinyin_tsf.dll"
$srcDict = Join-Path $SourceRoot "data\azpinyin.azdict"
$srcWanxiangGram = Join-Path $SourceRoot "data\raw\wanxiang-lts-zh-hans.gram"
$srcGram = Join-Path $SourceRoot "data\raw\zh-hans-t-essay-bgw.gram"

foreach ($req in @($srcDaemon, $srcSettings, $srcTsf)) {
    if (-not (Test-Path $req)) {
        Write-Error "缺少编译产物: $req`n请先在项目根目录完成 cargo build。"
        exit 1
    }
}

Write-Host "=== [1/7] 停止旧进程并清理旧路径 TSF 注册 ===" -ForegroundColor Cyan
Get-Process -Name "azpinyin-daemon", "azpinyin-settings" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

# 如果之前注册过开发目录里的 DLL，先优雅注销
$oldRegPath = (Get-ItemProperty "HKLM:\SOFTWARE\Classes\CLSID\{A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}\InprocServer32" -ErrorAction SilentlyContinue)."(default)"
if ($oldRegPath -and (Test-Path $oldRegPath)) {
    Write-Host "  注销旧 TSF DLL: $oldRegPath"
    Start-Process -FilePath "regsvr32.exe" -ArgumentList "/u", "/s", "`"$oldRegPath`"" -Wait
}

Write-Host "=== [2/7] 复制程序与词库到 $InstallDir ===" -ForegroundColor Cyan
$dstDataDir = Join-Path $InstallDir "data"
$dstRawDir = Join-Path $dstDataDir "raw"
New-Item -ItemType Directory -Path $dstRawDir -Force | Out-Null

# 若目标 DLL 被旧进程占用，先原地改名再写入新文件
$dstDaemon = Join-Path $InstallDir "azpinyin-daemon.exe"
$dstSettings = Join-Path $InstallDir "azpinyin-settings.exe"
$dstTsf = Join-Path $InstallDir "azpinyin_tsf.dll"

Get-ChildItem $InstallDir -Filter "*.old.*" -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
$ts = Get-Date -Format "yyyyMMddHHmmss"
foreach ($target in @($dstTsf, $dstDaemon, $dstSettings)) {
    if (Test-Path $target) {
        try {
            Remove-Item $target -Force -ErrorAction Stop
        } catch {
            Move-Item $target "$target.old.$ts" -Force -ErrorAction SilentlyContinue
        }
    }
}

Copy-Item $srcDaemon $dstDaemon -Force
Copy-Item $srcSettings $dstSettings -Force
Copy-Item $srcTsf $dstTsf -Force

if (Test-Path $srcDict) {
    Copy-Item $srcDict (Join-Path $dstDataDir "azpinyin.azdict") -Force
    Write-Host "  已安装词典: azpinyin.azdict"
} else {
    Write-Warning "  未找到 $srcDict，将回退使用内置小词库。"
}
if (Test-Path $srcWanxiangGram) {
    Copy-Item $srcWanxiangGram (Join-Path $dstRawDir "wanxiang-lts-zh-hans.gram") -Force
    Write-Host "  已安装万象增强语言模型: wanxiang-lts-zh-hans.gram (零拷贝 mmap)"
} elseif (Test-Path $srcGram) {
    Copy-Item $srcGram (Join-Path $dstRawDir "zh-hans-t-essay-bgw.gram") -Force
    Write-Host "  已安装语言模型: zh-hans-t-essay-bgw.gram"
}

# 迁移已有用户配置与自学习词库到 %APPDATA%\azpinyin
$userDataDir = Join-Path $env:APPDATA "azpinyin"
New-Item -ItemType Directory -Path $userDataDir -Force | Out-Null
foreach ($uf in @("config.toml", "user_dict.tsv")) {
    $srcUserFile = Join-Path $SourceRoot "data\$uf"
    $dstUserFile = Join-Path $userDataDir $uf
    if ((Test-Path $srcUserFile) -and (-not (Test-Path $dstUserFile))) {
        Copy-Item $srcUserFile $dstUserFile -Force
        Write-Host "  已迁移用户文件: $dstUserFile"
    }
}

Write-Host "=== [3/7] 配置 UWP / Windows 终端 / 开始菜单 LPAC 权限 ===" -ForegroundColor Cyan
& icacls.exe "$InstallDir" /grant "*S-1-15-2-1:(OI)(CI)(RX)" "*S-1-15-2-2:(OI)(CI)(RX)" /Q | Out-Null
& icacls.exe "$dstTsf" /grant "*S-1-15-2-1:(RX)" "*S-1-15-2-2:(RX)" /Q | Out-Null

Write-Host "=== [4/7] 注入 uiAccess=true 清单并配置本机代码签名（支持开始菜单置顶） ===" -ForegroundColor Cyan
$certSubject = "CN=azpinyin Local Code Signing"
$cert = Get-ChildItem "Cert:\LocalMachine\My" | Where-Object { $_.Subject -eq $certSubject -and $_.NotAfter -gt (Get-Date).AddDays(7) } | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate `
        -Type CodeSigningCert `
        -Subject $certSubject `
        -CertStoreLocation "Cert:\LocalMachine\My" `
        -NotAfter (Get-Date).AddYears(10)
    Write-Host "  已生成 10 年期本机代码签名证书: $($cert.Thumbprint)"
} else {
    Write-Host "  复用已有本机代码签名证书: $($cert.Thumbprint)"
}

# 导入到本机受信任根证书 & 受信任发布者（uiAccess=true 必需）
$tmpCer = Join-Path $env:TEMP "azpinyin_local_codesign.cer"
Export-Certificate -Cert $cert -FilePath $tmpCer -Force | Out-Null
Import-Certificate -FilePath $tmpCer -CertStoreLocation "Cert:\LocalMachine\Root" | Out-Null
Import-Certificate -FilePath $tmpCer -CertStoreLocation "Cert:\LocalMachine\TrustedPublisher" | Out-Null
Remove-Item $tmpCer -Force -ErrorAction SilentlyContinue

if (-not $SkipUiAccess) {
    # 查找 Windows SDK mt.exe
    $mtExe = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\mt.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending |
        Select-Object -First 1 -ExpandProperty FullName
    if ($mtExe) {
        $manifestPath = Join-Path $env:TEMP "azpinyin_daemon_uiaccess.manifest"
        $manifestXml = @'
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="true"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
'@
        [System.IO.File]::WriteAllText($manifestPath, $manifestXml, [System.Text.UTF8Encoding]::new($false))
        & "$mtExe" -nologo -manifest "$manifestPath" "-outputresource:$dstDaemon;#1"
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "  mt.exe 注入 uiAccess 清单失败（退出码 $LASTEXITCODE），将回退为普通模式运行。"
        } else {
            Write-Host "  已成功为 azpinyin-daemon.exe 注入 uiAccess=true 清单"
        }
        Remove-Item $manifestPath -Force -ErrorAction SilentlyContinue
    } else {
        Write-Warning "  未找到 Windows SDK mt.exe，跳过 uiAccess=true 注入（常规应用不受影响，仅开始菜单置顶需 mt.exe）。"
    }
}

# 对 3 个二进制签名
foreach ($bin in @($dstDaemon, $dstSettings, $dstTsf)) {
    $sig = Set-AuthenticodeSignature -FilePath $bin -Certificate $cert -HashAlgorithm SHA256
    if ($sig.Status -ne "Valid") {
        Write-Warning "  签名状态异常 ($bin): $($sig.Status)"
    } else {
        Write-Host "  已签名: $(Split-Path $bin -Leaf)"
    }
}

Write-Host "=== [5/7] 注册 Windows TSF 输入法 ===" -ForegroundColor Cyan
$regProc = Start-Process -FilePath "regsvr32.exe" -ArgumentList "/s", "`"$dstTsf`"" -Wait -PassThru
if ($regProc.ExitCode -ne 0) {
    Write-Error "regsvr32 注册失败，退出码: $($regProc.ExitCode)"
    exit $regProc.ExitCode
}
Write-Host "  已注册: $dstTsf"

Write-Host "=== [6/7] 配置开机自启与开始菜单快捷方式 ===" -ForegroundColor Cyan
if (-not $SkipStartup) {
    $runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    Set-ItemProperty -Path $runKey -Name "azpinyin" -Value "`"$dstDaemon`""
    Write-Host "  已配置开机静默自启: $runKey\azpinyin"
}

$startMenuDir = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\azpinyin"
New-Item -ItemType Directory -Path $startMenuDir -Force | Out-Null
$wsh = New-Object -ComObject WScript.Shell
$lnkSettings = $wsh.CreateShortcut((Join-Path $startMenuDir "azpinyin 设置中心.lnk"))
$lnkSettings.TargetPath = $dstSettings
$lnkSettings.WorkingDirectory = $InstallDir
$lnkSettings.Description = "打开 azpinyin 中文拼音设置中心"
$lnkSettings.Save()

$lnkDaemon = $wsh.CreateShortcut((Join-Path $startMenuDir "启动 azpinyin 输入法引擎.lnk"))
$lnkDaemon.TargetPath = $dstDaemon
$lnkDaemon.WorkingDirectory = $InstallDir
$lnkDaemon.Description = "启动 azpinyin 后台输入法引擎"
$lnkDaemon.Save()
Write-Host "  已创建开始菜单快捷方式: $startMenuDir"

Write-Host "=== [7/7] 启动 azpinyin 后台引擎 ===" -ForegroundColor Cyan
Start-Process -FilePath $dstDaemon -WorkingDirectory $InstallDir

Write-Host ""
Write-Host "安装完成！" -ForegroundColor Green
Write-Host "  安装目录 : $InstallDir"
Write-Host "  用户数据 : $userDataDir (config.toml / user_dict.tsv)"
Write-Host "  切换输入法: 按 Win + Space 选择「azpinyin 中文拼音」"
Write-Host "  提示: 如之前有旧窗口挂载着开发目录的旧 DLL，重开该窗口或注销重登后所有系统界面（含开始菜单搜索框）将全面生效。" -ForegroundColor Yellow
