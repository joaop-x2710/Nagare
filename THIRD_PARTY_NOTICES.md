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

## Anime4K (shaders embutidos no executável)

Quinze shaders do [Anime4K](https://github.com/bloc97/Anime4K) v4.0.1, sem modificação, em `assets/shaders/`. Cada arquivo mantém o aviso de licença no topo. Os dois `AutoDownscalePre` são de domínio público (Unlicense); os outros treze são MIT:

```
MIT License

Copyright (c) 2019 bloc97

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## gpui-pre-windows (cópia no repositório)

`vendor/gpui-pre-windows` é uma cópia da crate [`gpui-pre-windows`](https://crates.io/crates/gpui-pre-windows) 0.3.12, Apache-2.0 (a licença acompanha a cópia), com uma linha mudada para a interface do app ficar por cima do vídeo.

## Baixado na máquina do usuário (primeira abertura do app e `scripts/setup-mpv.ps1`)

O mpv não está neste repositório nem é redistribuído por ele. O app e o script baixam direto da origem (GitHub), em versão fixa, conferem o SHA-256 e deixam só o `mpv.exe` na pasta `mpv\`.

| Componente | Origem | Licença |
|---|---|---|
| mpv (build do shinchiro, `20261111`) | github.com/shinchiro/mpv-winbuild-cmake | GPL (o mpv é GPL-2.0-or-later; o build junta bibliotecas com licenças próprias) |

## Serviços de rede

- **AniList** (graphql.anilist.co): busca pública, login opcional e, com o login, o perfil e a leitura e edição da lista da própria conta. Respeite os termos de uso da API.
- **AniSkip** (api.aniskip.com): tempos de abertura e encerramento, dados sob a licença [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/). O app pergunta pelo id do anime no MyAnimeList, o número do episódio e a duração do arquivo. Dá para desligar em "Configurações".
- **api.ani.zip**: títulos, numeração e datas de episódios. API de terceiros sem contrato com o projeto.
- **Nyaa** (nyaa.si): feed RSS público.
- **IMDb** (datasets.imdbws.com): os arquivos `title.episode` e `title.ratings`, só para uso pessoal e não comercial, sem republicação. Baixados direto da origem pelo app, só quando se abre um anime. Information courtesy of IMDb (https://www.imdb.com). Used with permission.
- **Fribb/anime-lists** (github.com/Fribb/anime-lists): a correspondência entre o AniList, o IMDb e o AniDB, sob a licença ODbL 1.0. Também baixada direto da origem, nada dela vai no repositório nem no executável.

Os arquivos em `tests/fixtures/` são sintéticos: imitam só o formato das respostas desses serviços, com títulos, nomes de grupo e hashes inventados. Nenhum dado real deles está no repositório.
