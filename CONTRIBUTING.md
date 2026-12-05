# Contributing

Personal project, Windows only. Small, focused PRs are welcome. The app UI is in Portuguese (PT-BR); keep user-facing text natural and concise.

## Before opening a PR

```powershell
cargo clippy --all-targets -- -D warnings
cargo test
```

## Project rules

- Nagare is a client. No PR may add preconfigured content sources, default release group names, torrent links, media files or anything that facilitates piracy. Test fixtures are synthetic.
- New code is `GPL-3.0-only`. By sending a PR you agree to license your contribution that way.
- Dependencies: exact version in `Cargo.toml`, preferably published more than 7 days ago, with a license compatible with GPL-3.0. Update `THIRD_PARTY_NOTICES.md` if third-party material changes.
- No comments that describe what the code does.

Copyright removal requests: open an issue in this repository.
