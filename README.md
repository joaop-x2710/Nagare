<div align="center">

# Nagare

**Cliente de anime para Windows em Rust: acha o episódio num índice de torrents e toca no mpv enquanto baixa.**

[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-E8FF2A?style=flat-square&labelColor=111)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-E8FF2A?style=flat-square&labelColor=111)](https://www.rust-lang.org)
[![Windows](https://img.shields.io/badge/platform-Windows-E8FF2A?style=flat-square&labelColor=111)](#compilar)

</div>

> [!WARNING]
> O Nagare é um cliente: não fornece, não hospeda e não distribui nenhum conteúdo, e não vem com fontes de conteúdo pré-configuradas. Você é responsável por obter conteúdo por meios legais e por cumprir as leis do lugar onde mora. Projeto pessoal e não oficial, sem vínculo com AniList, AniSkip, Nyaa, ani.zip, IMDb, Fribb/anime-lists, Anime4K, mpv ou qualquer grupo de release. Pedidos sobre direitos autorais: abra uma issue neste repositório. Veja [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Status: projeto pessoal, sem versão estável. Só Windows. Interface em português.

## O que faz

- **Busca e metadados:** AniList (busca pública; o login é opcional e fica guardado no Gerenciador de Credenciais do Windows) e api.ani.zip (títulos e numeração de episódios). As notas vêm do IMDb, baixadas só quando se abre um anime. Com o login, o app mostra o seu perfil, as suas listas e as datas dos episódios, e dá para marcar episódios como vistos, mudar o status e dar nota na sua conta, sempre por um clique seu.
- **Releases:** feed RSS do Nyaa. O app não vem com nenhum grupo de release. Na tela "Grupos" você escolhe de quais grupos o Nagare pode baixar sozinho; de qualquer outro ele só baixa com um clique seu.
- **Torrent:** [librqbit](https://github.com/ikatson/rqbit), com streaming por faixa de bytes. O upload vem **desligado**: o Nagare baixa, mas não envia dados a outros usuários, a menos que você ligue em "Configurações". O cache em disco tem teto configurável (padrão 2 GB).
- **Player:** `mpv.exe` embutido na janela por `--wid` e controlado por IPC, com a barra do próprio Nagare. A qualidade da imagem tem quatro opções (Automático, Original, Suave e Nítido), com os shaders do [Anime4K](https://github.com/bloc97/Anime4K). Dá para pular a abertura usando os capítulos do arquivo ou o [AniSkip](https://aniskip.com), que fica sabendo qual episódio você abriu; a consulta pela internet pode ser desligada em "Configurações".
- **Primeira abertura:** o Nagare baixa o mpv direto da fonte original (cerca de 35 MB) para `%LOCALAPPDATA%\Nagare\mpv`. Este repositório não redistribui o mpv.

## Compilar

Requisitos: [Rust](https://rustup.rs) (edition 2024) e Windows 10 1803 ou mais novo (o app usa o `tar.exe` do sistema para extrair o mpv).

```powershell
cargo build --release
cargo test
```

Para montar a pasta `mpv\` na mão (por exemplo, sem internet no app), rode `scripts\setup-mpv.ps1` e deixe a pasta `mpv\` ao lado de `nagare.exe`. Quando ela existe, o app não baixa nada.

## Roadmap

- Instalador (`.msi`) e build assinado
- Mais idiomas

## Contribuir

Issues e pull requests são bem-vindos. Leia o [CONTRIBUTING.md](CONTRIBUTING.md) antes (em inglês). Vulnerabilidades: [SECURITY.md](SECURITY.md). Conduta: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Créditos

[mpv](https://mpv.io) e [Anime4K](https://github.com/bloc97/Anime4K). Tempos de abertura e encerramento do [AniSkip](https://aniskip.com) (ODbL 1.0). Metadados do [AniList](https://anilist.co), do [ani.zip](https://ani.zip), do [IMDb](https://www.imdb.com) e do [Fribb/anime-lists](https://github.com/Fribb/anime-lists). Nomes, capas e demais obras que aparecem no app pertencem aos seus donos.

## Licença

[GPL-3.0-only](LICENSE). Copyright (C) 2026 yFarofa. Componentes de terceiros e suas licenças: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

<details>
<summary><b>English</b></summary>

> [!WARNING]
> Nagare is a client. It does not provide, host or distribute any content, and it ships with no content sources preconfigured. You are responsible for getting content by legal means and for following the laws where you live. Unofficial personal project, not affiliated with AniList, AniSkip, Nyaa, ani.zip, IMDb, Fribb/anime-lists, Anime4K, mpv or any release group. Copyright requests: open an issue in this repository. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Status: personal project, no stable release yet. Windows only.

## What it does

- **Search and metadata:** AniList (public search; signing in is optional and the login is stored in Windows Credential Manager) and api.ani.zip (episode titles and numbering). Ratings come from IMDb, downloaded only when you open an anime. When signed in, the app shows your profile, your lists and episode dates, and you can mark episodes as watched, change the status and set a score on your account, always with a click of your own.
- **Releases:** Nyaa RSS feed. No release group comes built in. On the "Grupos" screen you pick which groups Nagare may download automatically; anything else needs a click from you.
- **Torrent:** [librqbit](https://github.com/ikatson/rqbit) with byte-range streaming. Upload is **off** by default: Nagare downloads but does not send data to other peers unless you turn it on in "Configurações". The disk cache has a configurable cap (2 GB by default).
- **Player:** `mpv.exe` embedded in the window with `--wid` and driven over IPC, with Nagare's own control bar. Picture quality has four choices ("Automático", "Original", "Suave" and "Nítido", that is automatic, original, soft and sharp) built on the [Anime4K](https://github.com/bloc97/Anime4K) shaders. The opening can be skipped using the file's chapters or [AniSkip](https://aniskip.com), which learns which episode you opened; the online lookup can be turned off in "Configurações".
- **First run:** Nagare downloads mpv straight from its original source (about 35 MB) into `%LOCALAPPDATA%\Nagare\mpv`. This repository does not redistribute mpv.

## Build from source

You need [Rust](https://rustup.rs) (edition 2024) and Windows 10 1803 or newer (the app uses the system `tar.exe` to extract mpv).

```powershell
cargo build --release
cargo test
```

To set up the `mpv\` folder by hand (for example, without internet inside the app), run `scripts\setup-mpv.ps1` and keep the `mpv\` folder next to `nagare.exe`. When it exists, the app downloads nothing.

## Roadmap

- Installer (`.msi`) and a code-signed build
- More languages

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Vulnerabilities: [SECURITY.md](SECURITY.md). Conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Credits

[mpv](https://mpv.io) and [Anime4K](https://github.com/bloc97/Anime4K). Opening and ending times from [AniSkip](https://aniskip.com) (ODbL 1.0). Metadata from [AniList](https://anilist.co), [ani.zip](https://ani.zip), [IMDb](https://www.imdb.com) and [Fribb/anime-lists](https://github.com/Fribb/anime-lists). Names, covers and other works shown in the app belong to their owners.

## License

[GPL-3.0-only](LICENSE). Copyright (C) 2026 yFarofa. Third-party components and their licenses are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

</details>
