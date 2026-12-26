# 以管理员身份运行此脚本注册 azpinyin Windows TSF 输入法
param(
    [string]$DllPath = "$PSScriptRoot\..\target\debug\azpinyin_tsf.dll"
)

$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)
if (-not $isAdmin) {
    Write-Error "请以管理员身份运行此脚本（右键 PowerShell -> 以管理员身份运行）。"
    exit 1
}

$resolved = (Resolve-Path $DllPath -ErrorAction Stop).Path
$dllDir = Split-Path -Path $resolved -Parent
Write-Host "Granting UWP / AppContainer & LPAC (Win11 StartMenu/SearchHost) inheritable read+execute permission..."
# 给目录加可继承权限 (OI)(CI)(RX)：*S-1-15-2-1 (ALL APPLICATION PACKAGES) + *S-1-15-2-2 (ALL RESTRICTED APPLICATION PACKAGES / LPAC)
& icacls.exe "$dllDir" /grant "*S-1-15-2-1:(OI)(CI)(RX)" "*S-1-15-2-2:(OI)(CI)(RX)" /Q
& icacls.exe "$resolved" /grant "*S-1-15-2-1:(RX)" "*S-1-15-2-2:(RX)" /Q

Write-Host "Registering TSF DLL: $resolved"
$proc = Start-Process -FilePath "regsvr32.exe" -ArgumentList "/s", "`"$resolved`"" -Wait -PassThru
if ($proc.ExitCode -ne 0) {
    Write-Error "regsvr32 注册失败，退出码: $($proc.ExitCode)"
    exit $proc.ExitCode
}

Write-Host "注册成功！现在可以启动 target\debug\azpinyin-daemon.exe，并按 Win+Space 切换到「azpinyin 中文拼音」。"
