# Avisos de terceiros

O código deste repositório é `GPL-3.0-only` (ver `LICENSE`). Este arquivo lista o que o Nagare usa de terceiros.

## Dependências Rust

Todas as crates vêm do crates.io, nas versões fixas do `Cargo.lock`. A licença de cada uma está no `Cargo.toml` e no código-fonte dela. Em 04/12/2026, as 880 crates do `Cargo.lock` (cargo metadata) usam licenças permissivas ou compatíveis com a GPL-3.0: MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unlicense, CC0-1.0, 0BSD, Unicode-3.0, CDLA-Permissive-2.0 e MPL-2.0 (`cbindgen`, `dwrote`, `option-ext`, sem modificação). Onde uma crate oferece mais de uma licença (por exemplo `self_cell`, `Apache-2.0 OR GPL-2.0-only`, e `r-efi`, com opção LGPL), o Nagare usa a opção permissiva. Principais: `gpui` e `gpui-component` (Apache-2.0), `librqbit` (Apache-2.0), `reqwest`, `tokio`, `rusqlite` (MIT).

Quem distribuir um binário compilado deve incluir os textos de licença e os avisos de copyright dessas crates (por exemplo gerados com `cargo about`).

## Fontes e ícones embutidos no executável

| Componente | Licença |
|---|---|
| Figtree (400, 500, 600 e 700) | SIL Open Font License 1.1, em `assets/fonts/Figtree-OFL.txt` |
| M PLUS Rounded 1c (800) | SIL Open Font License 1.1, em `assets/fonts/MPLUSRounded1c-OFL.txt` |
| Lucide (ícones, pela crate `gpui-kit-assets`) | ISC (lucide.dev) |

Quem distribuir um binário compilado deve incluir os dois textos da OFL e o aviso do Lucide.

## Baixado na máquina do usuário (primeira abertura do app e `scripts/setup-mpv.ps1`)

Nada abaixo está neste repositório nem é redistribuído por ele. O app e o script baixam direto da origem (GitHub), em versão fixa, e montam a pasta `mpv\`. O mpv tem o SHA-256 conferido. O mpv-anime-build é fixado pelo commit:

| Componente | Origem | Licença |
|---|---|---|
| mpv (build do shinchiro, `20261111`) | github.com/shinchiro/mpv-winbuild-cmake | GPL (o mpv é GPL-2.0-or-later; o build junta bibliotecas com licenças próprias) |
| mpv-anime-build (commit `dfaf7df`: `mpv.conf`, `input.conf`, scripts, shaders, fontes) | github.com/Chinna95P/mpv-anime-build | MIT para o repositório. Os componentes dentro dele mantêm a licença de origem: uosc (LGPL-2.1), thumbfast (MPL-2.0), Anime4K (MIT), entre outros |

O repositório do mpv-anime-build é MIT, mas reúne shaders, scripts e fontes de outros autores, cada um com a sua licença. Por isso o Nagare só baixa na máquina do usuário e nunca redistribui esse conjunto. Das fontes, o app e o script instalam apenas as de ícones e duas de licença aberta (uosc_icons, uosc_textures, Material-Design-Iconic-Font, fluent-system-icons, material-design-icons, Pacifico, Rosario). As demais, de licença incerta (por exemplo Microsoft Sans Serif e Anime Ace), ficam de fora. Quem empacotar o app com a pasta `mpv\` pronta deve conferir a licença de cada script e de cada shader antes de redistribuir.

## Arquivos próprios que configuram o mpv

`mpv-overlay/` (`nagare.conf`, `script-opts/anime-mode.conf`, `scripts/nagare-thumbs.lua`) é código do Nagare, `GPL-3.0-only`, e vai embutido no executável. O `nagare-thumbs.lua` só conversa com o thumbfast por `script-message`; não copia código dele.

## Serviços de rede

- **AniList** (graphql.anilist.co): busca pública, login opcional e, com o login, o perfil e a leitura e edição da lista da própria conta. Respeite os termos de uso da API.
- **api.ani.zip**: títulos, numeração e datas de episódios. API de terceiros sem contrato com o projeto.
- **Nyaa** (nyaa.si): feed RSS público.
- **IMDb** (datasets.imdbws.com): os arquivos `title.episode` e `title.ratings`, só para uso pessoal e não comercial, sem republicação. Baixados direto da origem pelo app, só quando se abre um anime. Information courtesy of IMDb (https://www.imdb.com). Used with permission.
- **Fribb/anime-lists** (github.com/Fribb/anime-lists): a correspondência entre o AniList, o IMDb e o AniDB, sob a licença ODbL 1.0. Também baixada direto da origem, nada dela vai no repositório nem no executável.

Os arquivos em `tests/fixtures/` são sintéticos: imitam só o formato das respostas desses serviços, com títulos, nomes de grupo e hashes inventados. Nenhum dado real deles está no repositório.
