# 以管理员身份运行此脚本卸载 azpinyin Windows TSF 输入法
param(
    [string]$DllPath = "$PSScriptRoot\..\target\debug\azpinyin_tsf.dll"
)

$resolved = Resolve-Path $DllPath -ErrorAction Stop
Write-Host "Unregistering TSF DLL: $resolved"
regsvr32.exe /u "$resolved"
Write-Host "Unregistered successfully."
