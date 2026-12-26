#Requires -Version 5.1
<#
.SYNOPSIS
    一键彻底卸载 azpinyin 中文拼音输入法（注销 TSF、移除开机自启/快捷方式/自签证书与安装目录）。
.PARAMETER PurgeUserData
    同时删除 %APPDATA%\azpinyin 下的个人配置与自学习词库（默认保留用户数据）。
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File d:\workroot\github-private\azpinyin\scripts\uninstall-windows.ps1
    powershell -ExecutionPolicy Bypass -File d:\workroot\github-private\azpinyin\scripts\uninstall-windows.ps1 -PurgeUserData
#>
param(
    [string]$InstallDir = "C:\Program Files\azpinyin",
    [switch]$PurgeUserData
)

$ErrorActionPreference = "Continue"

# 1. 管理员权限检查
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)
if (-not $isAdmin) {
    Write-Error "请以管理员身份运行此脚本（右键 PowerShell -> 以管理员身份运行）。"
    exit 1
}

Write-Host "=== [1/6] 停止运行中的 azpinyin 进程 ===" -ForegroundColor Cyan
Get-Process -Name "azpinyin-daemon", "azpinyin-settings" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

Write-Host "=== [2/6] 注销 Windows TSF 输入法 ===" -ForegroundColor Cyan
$tsfPaths = @()
$regPath = (Get-ItemProperty "HKLM:\SOFTWARE\Classes\CLSID\{A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}\InprocServer32" -ErrorAction SilentlyContinue)."(default)"
if ($regPath) { $tsfPaths += $regPath }
$installedTsf = Join-Path $InstallDir "azpinyin_tsf.dll"
if ($tsfPaths -notcontains $installedTsf) { $tsfPaths += $installedTsf }

foreach ($dll in $tsfPaths) {
    if ($dll -and (Test-Path $dll)) {
        Write-Host "  注销 TSF DLL: $dll"
        Start-Process -FilePath "regsvr32.exe" -ArgumentList "/u", "/s", "`"$dll`"" -Wait
    }
}

# 兜底清理残留 CLSID 与 CTF 注册表项
Remove-Item "HKLM:\SOFTWARE\Classes\CLSID\{A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}" -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item "HKLM:\SOFTWARE\Microsoft\CTF\TIP\{A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}" -Recurse -Force -ErrorAction SilentlyContinue

Write-Host "=== [3/6] 移除开机自启与开始菜单快捷方式 ===" -ForegroundColor Cyan
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "azpinyin" -ErrorAction SilentlyContinue
$startMenuDir = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\azpinyin"
if (Test-Path $startMenuDir) {
    Remove-Item $startMenuDir -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "  已移除开始菜单快捷方式"
}

Write-Host "=== [4/6] 移除本机自签代码签名证书 ===" -ForegroundColor Cyan
$certSubject = "CN=azpinyin Local Code Signing"
foreach ($store in @("Cert:\LocalMachine\Root", "Cert:\LocalMachine\TrustedPublisher", "Cert:\LocalMachine\My")) {
    Get-ChildItem $store -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq $certSubject } |
        ForEach-Object {
            Remove-Item $_.PSPath -Force -ErrorAction SilentlyContinue
            Write-Host "  已移除证书 ($store): $($_.Thumbprint)"
        }
}

Write-Host "=== [5/6] 删除安装目录 $InstallDir ===" -ForegroundColor Cyan
$needsReboot = $false
if (Test-Path $InstallDir) {
    try {
        Remove-Item $InstallDir -Recurse -Force -ErrorAction Stop
        Write-Host "  已彻底删除: $InstallDir"
    } catch {
        # 部分正在运行的应用可能仍占用 azpinyin_tsf.dll，登记重启后自动删除
        $needsReboot = $true
        $remaining = Get-ChildItem $InstallDir -Recurse -Force -ErrorAction SilentlyContinue | Sort-Object { $_.FullName.Length } -Descending
        $moveFileCode = @'
using System;
using System.Runtime.InteropServices;
public class PendingDelete {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool MoveFileExW(string lpExistingFileName, string lpNewFileName, int dwFlags);
}
'@
        Add-Type -TypeDefinition $moveFileCode -ErrorAction SilentlyContinue
        foreach ($item in $remaining) {
            [PendingDelete]::MoveFileExW($item.FullName, $null, 4) | Out-Null
        }
        [PendingDelete]::MoveFileExW($InstallDir, $null, 4) | Out-Null
        Write-Warning "  部分 DLL 正被已打开的程序占用，已登记在下次重启/注销时自动删除剩余文件。"
    }
}

Write-Host "=== [6/6] 用户数据目录处理 ===" -ForegroundColor Cyan
$userDataDir = Join-Path $env:APPDATA "azpinyin"
if ($PurgeUserData) {
    if (Test-Path $userDataDir) {
        Remove-Item $userDataDir -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host "  已删除用户配置与自学习词库: $userDataDir"
    }
} else {
    Write-Host "  已保留用户配置与自学习词库: $userDataDir（如需连同清除，请附加 -PurgeUserData 参数）"
}

Write-Host ""
if ($needsReboot) {
    Write-Host "卸载完成（注销或重启电脑后将自动清除最后残留的被占用 DLL）。" -ForegroundColor Yellow
} else {
    Write-Host "azpinyin 已完全卸载干净！" -ForegroundColor Green
}
