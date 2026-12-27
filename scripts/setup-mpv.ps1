# Monta mpv/ na raiz do repositorio: so o mpv.exe do build do shinchiro.
# Windows PowerShell 5.1. Idempotente: o mpv.exe so e baixado se faltar.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$MpvUrl    = 'https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-x86_64-v3-20261111-git-bcde6b93cc.7z'
$MpvSha256 = '804e18a59dc556c00dacac17e2aa4e6ed9aedd6dd985783b22b62efabaab141e'

$mpvDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'mpv'
$mpvExe = Join-Path $mpvDir 'mpv.exe'
$tmp    = Join-Path ([IO.Path]::GetTempPath()) ('nagare-setup-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null

try {
    if (-not (Test-Path $mpvExe)) {
        $archive = Join-Path $tmp 'mpv.7z'
        Write-Host 'Baixando mpv...'
        Invoke-WebRequest -Uri $MpvUrl -OutFile $archive -UseBasicParsing
        $got = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
        if ($got -ne $MpvSha256) { throw "SHA-256 do mpv nao confere. Esperado $MpvSha256, veio $got." }
        New-Item -ItemType Directory -Force $mpvDir | Out-Null
        & "$env:SystemRoot\System32\tar.exe" -xf $archive -C $mpvDir mpv.exe
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $mpvExe)) { throw 'Nao consegui extrair o mpv.exe.' }
    }

    # sobras da instalacao antiga, so depois de o mpv.exe estar no lugar
    foreach ($old in 'portable_config', 'doc', 'installer', 'mpv', 'mpv.com', 'd3dcompiler_43.dll', 'mpv-register.bat', 'mpv-unregister.bat', 'updater.bat', '.nagare-mpv') {
        $path = Join-Path $mpvDir $old
        if (Test-Path $path) { Remove-Item -Recurse -Force $path }
    }

    Write-Host "Pronto: $mpvDir"
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
