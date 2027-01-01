# Installs or updates easy-tui on Windows 10, 11 and Server, tools included. No administrator rights needed.
# Ставит или обновляет easy-tui в Windows 10, 11 и Server вместе с утилитами. Права администратора не нужны.
#
#   irm https://raw.githubusercontent.com/logonasa/easy-tui/main/install.ps1 | iex
#
# Another version / другая версия: $env:EASY_TUI_VERSION = '0.11.0'
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'  # с полоской загрузка в PowerShell 5 в разы медленнее
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $base = 'https://github.com/logonasa/easy-tui/releases'
    $v = "$env:EASY_TUI_VERSION".TrimStart('v')
    if ($v) { $url = "$base/download/v$v" } else { $url = "$base/latest/download" }
    $dir = Join-Path ([IO.Path]::GetTempPath()) ('easy-tui-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $dir | Out-Null
    try {
        Invoke-WebRequest -UseBasicParsing "$url/SHA256SUMS.txt" -OutFile "$dir\sums.txt"
        $line = Get-Content "$dir\sums.txt" | Where-Object { $_ -match '-windows-x86_64-setup\.exe$' } | Select-Object -First 1
        if (-not $line) { throw 'the release has no Windows installer' }
        $sum, $name = $line -split '\s+', 2
        $new = $name -replace '^easy-tui-(.+)-windows-.*$', '$1'
        $exe = Join-Path $env:LOCALAPPDATA 'Programs\easy-tui\easy-tui.exe'
        if ((Test-Path $exe) -and ((& $exe --version) -eq "easy-tui $new")) {
            Write-Output "==> easy-tui $new is already installed"
            return
        }
        Write-Output "==> Downloading $name"
        Invoke-WebRequest -UseBasicParsing "$url/$name" -OutFile "$dir\$name"
        if ((Get-FileHash "$dir\$name" -Algorithm SHA256).Hash -ne $sum) { throw 'checksum mismatch, nothing was installed' }
        Write-Output "==> Installing easy-tui $new"
        $p = Start-Process "$dir\$name" -ArgumentList '/S' -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "the installer failed with code $($p.ExitCode)" }
        if ((& $exe --version) -ne "easy-tui $new") { throw 'easy-tui does not start. Close it if it is running and try again' }
        Write-Output "==> Done: easy-tui $new. Open a new terminal and type: easy-tui"
    }
    finally { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}
