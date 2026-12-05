<div align="center">

# Nagare

**A Windows anime client in Rust: find an episode on a torrent index and watch it in mpv while it downloads.**

[![License: GPL v3](https://img.shields.io/badge/license-GPLv3-E8FF2A?style=flat-square&labelColor=111)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-E8FF2A?style=flat-square&labelColor=111)](https://www.rust-lang.org)
[![Windows](https://img.shields.io/badge/platform-Windows-E8FF2A?style=flat-square&labelColor=111)](#build-from-source)

</div>

> [!WARNING]
> Nagare is a client. It does not provide, host or distribute any content, and it ships with no content sources preconfigured. You are responsible for getting content by legal means and for following the laws where you live. Unofficial personal project, not affiliated with AniList, Nyaa, ani.zip, mpv or any release group. Copyright requests: open an issue in this repository. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Status: personal project, no stable release yet. Windows only.

## What it does

- **Search and metadata:** AniList (public search, no login) and api.ani.zip (episode titles and numbering).
- **Releases:** Nyaa RSS feed. No release group comes built in. On the "Grupos" screen you pick which groups Nagare may download automatically; anything else needs a click from you.
- **Torrent:** [librqbit](https://github.com/ikatson/rqbit) with byte-range streaming. Upload is **off** by default: Nagare downloads but does not send data to other peers unless you turn it on in "Configurações". The disk cache has a configurable cap (2 GB by default).
- **Player:** `mpv.exe` embedded in the window with `--wid` and driven over IPC, using the [mpv-anime-build](https://github.com/Chinna95P/mpv-anime-build) config (Anime4K and friends). Fullscreen stays in sync between the window and mpv.
- **First run:** Nagare downloads mpv and the mpv-anime-build config straight from their original sources (about 70 MB) into `%LOCALAPPDATA%\Nagare\mpv`. Nothing from them is redistributed by this repository.

## Build from source

You need [Rust](https://rustup.rs) (edition 2024) and Windows 10 1803 or newer (the app uses the system `tar.exe` to extract mpv).

```powershell
cargo build --release
cargo test
```

To set up the `mpv\` folder by hand (for example, without internet inside the app), run `scripts\setup-mpv.ps1` (needs Git and 7-Zip on PATH) and keep the `mpv\` folder next to `nagare.exe`. When it exists, the app downloads nothing.

## Roadmap

- Installer (`.msi`) and a code-signed build
- More languages

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Vulnerabilities: [SECURITY.md](SECURITY.md). Conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Credits

[mpv](https://mpv.io) and [mpv-anime-build](https://github.com/Chinna95P/mpv-anime-build) (Anime4K, uosc, thumbfast and others, each under its own license). Metadata from [AniList](https://anilist.co) and [ani.zip](https://ani.zip). Names, covers and other works shown in the app belong to their owners.

## License

[GPL-3.0-only](LICENSE). Copyright (C) 2026 yFarofa. Third-party components and their licenses are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

<details>
<summary><b>Português</b></summary>

App de desktop para Windows que mostra a biblioteca de animes, acha o episódio num índice de torrents e toca no mpv enquanto baixa. Interface em Rust com GPUI; o player é o mpv com a configuração do mpv-anime-build.

O Nagare é um cliente: não fornece, não hospeda e não distribui conteúdo, e não vem com fontes pré-configuradas. Você escolhe de quais grupos ele pode baixar sozinho. O upload vem desligado. Na primeira abertura ele baixa o mpv (cerca de 70 MB) direto da origem. Você é responsável por obter conteúdo por meios legais e por cumprir as leis do lugar onde mora. Pedidos de direitos autorais: abra uma issue.

Para compilar: `cargo build --release`. Projeto pessoal, sem versão estável, só Windows.

</details>
