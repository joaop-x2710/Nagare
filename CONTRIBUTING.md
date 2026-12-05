# Contribuindo

Projeto pessoal, só Windows. PRs pequenos e focados são bem-vindos.

## Antes de abrir o PR

```powershell
cargo clippy --all-targets -- -D warnings
cargo test
```

## Regras do projeto

- O Nagare é um cliente. Nenhum PR pode adicionar fontes de conteúdo pré-configuradas, nomes de release groups como padrão, links de torrent, arquivos de mídia ou qualquer coisa que facilite pirataria. Fixtures de teste são sintéticos.
- Código novo é `GPL-3.0-only`. Ao enviar um PR você concorda em licenciar sua contribuição assim.
- Dependências: versão exata no `Cargo.toml`, de preferência publicada há mais de 7 dias, com licença compatível com a GPL-3.0. Atualize o `THIRD_PARTY_NOTICES.md` se mudar algo de terceiros.
- Sem comentários que descrevem o que o código faz. Mensagens de erro e textos de UI em português natural.

Pedidos de remoção por direitos autorais: abra uma issue neste repositório.
