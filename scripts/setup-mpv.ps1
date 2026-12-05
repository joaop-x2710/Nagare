# Monta mpv/ ao lado do exe: mpv.exe do shinchiro + portable_config do mpv-anime-build (so arquivos de texto, fontes e shaders) + overlay do Nagare.
# Windows PowerShell 5.1. Idempotente: o mpv.exe so e baixado se faltar; o portable_config e refeito a cada execucao.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$MpvUrl    = 'https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-x86_64-v3-20261111-git-bcde6b93cc.7z'
$MpvSha256 = '804e18a59dc556c00dacac17e2aa4e6ed9aedd6dd985783b22b62efabaab141e'
$AnimeRepo = 'https://github.com/Chinna95P/mpv-anime-build.git'
$AnimeSha  = 'dfaf7df1305ae881232302ac012efb24db0aa324' # HEAD de main em 25/11/2026 (commit de 13/10/2026)

$root    = Split-Path -Parent $PSScriptRoot
$mpvDir  = Join-Path $root 'mpv'
$config  = Join-Path $mpvDir 'portable_config'
$overlay = Join-Path $root 'mpv-overlay'
$tmp     = Join-Path ([IO.Path]::GetTempPath()) ('nagare-setup-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null

function Invoke-Native([string]$exe, [string[]]$arguments) {
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) { throw "$exe falhou (codigo $LASTEXITCODE): $($arguments -join ' ')" }
}

try {
    # 1. mpv.exe
    if (-not (Test-Path (Join-Path $mpvDir 'mpv.exe'))) {
        if (-not (Get-Command 7z -ErrorAction SilentlyContinue)) { throw '7z nao encontrado no PATH.' }
        $archive = Join-Path $tmp 'mpv.7z'
        Write-Host 'Baixando mpv...'
        Invoke-WebRequest -Uri $MpvUrl -OutFile $archive -UseBasicParsing
        $got = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
        if ($got -ne $MpvSha256) { throw "SHA-256 do mpv nao confere. Esperado $MpvSha256, veio $got." }
        New-Item -ItemType Directory -Force $mpvDir | Out-Null
        Invoke-Native '7z' @('x', '-y', "-o$mpvDir", $archive)
        if (-not (Test-Path (Join-Path $mpvDir 'mpv.exe'))) { throw 'mpv.exe nao apareceu depois de extrair.' }
    }

    # 2. mpv-anime-build no commit fixo
    $src = Join-Path $tmp 'anime'
    New-Item -ItemType Directory -Force $src | Out-Null
    Write-Host 'Baixando mpv-anime-build...'
    Invoke-Native 'git' @('-C', $src, 'init', '-q')
    Invoke-Native 'git' @('-C', $src, 'fetch', '-q', '--depth', '1', $AnimeRepo, $AnimeSha)
    Invoke-Native 'git' @('-C', $src, '-c', 'advice.detachedHead=false', 'checkout', '-q', 'FETCH_HEAD')
    $head = (& git -C $src rev-parse HEAD).Trim()
    if ($head -ne $AnimeSha) { throw "mpv-anime-build veio no commit $head, esperado $AnimeSha." }

    # 3. portable_config: so texto, fontes e shaders. Fora: binarios do uosc/bin (ziggy-*) e update_check.lua (chama o GitHub via powershell a cada start).
    if (Test-Path $config) { Remove-Item -Recurse -Force $config }
    New-Item -ItemType Directory -Force $config | Out-Null
    Copy-Item (Join-Path $src 'mpv.conf'), (Join-Path $src 'input.conf') $config
    foreach ($dir in 'scripts', 'script-opts', 'script-modules', 'shaders') {
        & robocopy (Join-Path $src $dir) (Join-Path $config $dir) /E /NFL /NDL /NJH /NJS /NP /XF '*.exe' 'ziggy-*' 'update_check.lua' | Out-Null
        if ($LASTEXITCODE -ge 8) { throw "robocopy falhou em $dir (codigo $LASTEXITCODE)" }
    }
    # Fontes: so as de licenca conhecida (as demais do repo de origem tem licenca incerta).
    New-Item -ItemType Directory -Force (Join-Path $config 'fonts') | Out-Null
    foreach ($font in 'uosc_icons.otf', 'uosc_textures.ttf', 'Material-Design-Iconic-Font.ttf', 'fluent-system-icons.ttf', 'material-design-icons.ttf', 'Pacifico.ttf', 'Rosario.OTF') {
        $from = Join-Path $src "fonts\$font"
        if (Test-Path $from) { Copy-Item $from (Join-Path $config 'fonts') }
    }

    # 4. overlay do Nagare. O mpv.conf termina dentro de um [perfil], entao reabrimos [default] (escopo global) antes do include.
    Copy-Item (Join-Path $overlay 'nagare.conf') $config
    Copy-Item (Join-Path $overlay 'script-opts\*') (Join-Path $config 'script-opts')
    Copy-Item (Join-Path $overlay 'scripts\*') (Join-Path $config 'scripts')
    [IO.File]::AppendAllText((Join-Path $config 'mpv.conf'), "`r`n[default]`r`ninclude=~~/nagare.conf`r`n", (New-Object Text.UTF8Encoding($false)))

    Write-Host "Pronto: $mpvDir"
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
