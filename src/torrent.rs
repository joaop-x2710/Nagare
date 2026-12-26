//! Motor de torrent: librqbit com o HTTP API em 127.0.0.1 servindo o vídeo (Range) pro mpv.
//! Os métodos são síncronos (`block_on` no runtime próprio): chame de thread de fundo
//! (`cx.background_executor()`), nunca da thread principal do GPUI.

use std::{
    path::PathBuf,
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, bail};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, Api, DhtSessionConfig, ManagedTorrent,
    Session, SessionOptions, SessionPersistenceConfig,
    api::TorrentIdOrHash,
    dht::DhtPersistenceConfig,
    http_api::{HttpApi, HttpApiOptions},
};
use librqbit_dualstack_sockets::TcpListener;
use tokio::runtime::Runtime;

use crate::{meta::EpKey, release};

pub struct Engine {
    rt: Runtime,
    session: Arc<Session>,
    port: u16,
    /// Senha do HTTP API desta sessão (usuário `nagare`), vai na URL do stream.
    pass: String,
    /// info_hashes que o mpv está tocando ou abrindo: o limite de seed e a limpeza do cache não mexem neles.
    /// Conjunto (não um só): um `play` atrasado não apaga a marca do que já está tocando.
    streaming: Arc<Mutex<HashSet<String>>>,
    allow_upload: bool,
}

pub struct Stream {
    pub url: String,
    pub info_hash: String,
    pub file_name: String,
    pub total_bytes: u64,
}

pub struct Stats {
    pub downloaded: u64,
    pub uploaded: u64,
    pub total: u64,
    pub peers: u32,
    pub down_bps: u64,
}

/// Com upload ligado, seed até ratio 1.0, contado só na sessão atual (o contador do librqbit zera ao pausar/reabrir);
/// desligado, o torrent completo pausa na hora. Nunca pausa o que está sendo tocado, senão o mpv trava.
fn should_pause(s: &Stats, complete: bool, streaming: bool, allow_upload: bool) -> bool {
    complete && !streaming && (!allow_upload || s.uploaded >= s.total)
}

/// Prazo pra baixar o .torrent e resolver o metadado.
const ADD_TIMEOUT: Duration = Duration::from_secs(30);

fn stats_of(h: &ManagedTorrent) -> (Stats, bool) {
    let t = h.stats();
    let live = t.live.as_ref();
    let stats = Stats {
        downloaded: t.progress_bytes,
        uploaded: t.uploaded_bytes,
        total: t.total_bytes,
        peers: live.map_or(0, |l| l.snapshot.peer_stats.live),
        down_bps: live.map_or(0, |l| l.download_speed.as_bytes()),
    };
    (stats, t.finished)
}

/// Vários ou nenhum arquivo bateram com o episódio: o usuário escolhe entre todos os vídeos (índice, nome, tamanho).
#[derive(Debug)]
pub struct NeedFile(pub Vec<(usize, String, u64)>);

impl std::fmt::Display for NeedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Escolha o arquivo do episódio")
    }
}

impl std::error::Error for NeedFile {}

/// O índice do único vídeo do episódio; senão `NeedFile` com todos, em ordem de nome.
/// Com `target` vale a temporada e o episódio (ou o absoluto, se o arquivo não tem temporada); sem ele, só o `episode`.
pub fn pick_file(videos: &[(usize, String, u64)], episode: u32, target: Option<EpKey>, ids: &[(String, u32)]) -> Result<usize, NeedFile> {
    let ep_of = |v: &(usize, String, u64)| release::episode_of_file(v.1.rsplit('/').next().unwrap_or(&v.1));
    let normal: Vec<_> = videos.iter().filter(|v| !release::extra_folder(&v.1)).collect();
    let mut hits: Vec<_> = normal
        .iter()
        .copied()
        .filter(|v| match (target, release::season_of_file(&v.1)) {
            (None, _) => ep_of(v) == Some(episode),
            (Some(t), Some(s)) => (s, ep_of(v)) == (t.season, Some(t.episode)),
            (Some(t), None) => ep_of(v) == Some(t.absolute),
        })
        .collect();
    if hits.is_empty() && target.is_some_and(|t| !ids.iter().any(|(_, s)| *s == t.season)) {
        hits = normal.iter().copied().filter(|v| release::season_of_file(&v.1).is_none() && ep_of(v) == Some(episode) && release::path_is_entry(&v.1, ids)).collect();
    }
    if hits.len() > 1 {
        let own: Vec<_> = hits.iter().copied().filter(|v| release::path_is_entry(&v.1, ids)).collect();
        if own.len() == 1 {
            hits = own;
        }
    }
    match hits[..] {
        [v] => Ok(v.0),
        _ => {
            let mut all = videos.to_vec();
            all.sort_by(|a, b| a.1.cmp(&b.1));
            Err(NeedFile(all))
        }
    }
}

/// Qual vídeo tocar: o `file` escolhido na mão, o do `episode` (um vídeo só no torrent vale direto) ou o maior.
fn choose(videos: &[(usize, String, u64)], episode: Option<u32>, target: Option<EpKey>, ids: &[(String, u32)], file: Option<usize>) -> anyhow::Result<(usize, String, u64)> {
    let by_index = |i| videos.iter().find(|v| v.0 == i).cloned().context("esse arquivo não está no torrent");
    match (file, episode) {
        (Some(i), _) => by_index(i),
        (None, Some(_)) if videos.len() == 1 && !target.is_some_and(|t| release::season_of_file(&videos[0].1).is_some_and(|s| s != t.season)) => {
            Ok(videos[0].clone())
        }
        (None, Some(ep)) => by_index(pick_file(videos, ep, target, ids)?),
        (None, None) => videos.iter().max_by_key(|f| f.2).cloned().context("o torrent não tem .mkv nem .mp4"),
    }
}

impl Engine {
    /// `dir` = `%LOCALAPPDATA%\Nagare\anime-cache`. Torrents restaurados voltam pausados:
    /// não há seed entre sessões.
    pub fn start(dir: PathBuf, allow_upload: bool) -> anyhow::Result<Engine> {
        let rt = Runtime::new()?;
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|e| anyhow::anyhow!("sem aleatório do sistema: {e}"))?;
        let pass: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let (session, port) = rt.block_on(async {
            let session = Session::new_with_opts(
                dir.clone(),
                SessionOptions {
                    // Estado do DHT (com a porta) dentro do `dir`, não no cache global do rqbit: duas engines
                    // em pastas diferentes (testes em paralelo) não disputam a mesma porta UDP.
                    dht: Some(DhtSessionConfig {
                        persistence: Some(DhtPersistenceConfig {
                            config_filename: Some(dir.join(".session").join("dht.json")),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    persistence: Some(SessionPersistenceConfig::Json {
                        folder: Some(dir.join(".session")),
                    }),
                    disable_upload: !allow_upload,
                    ..Default::default()
                },
            )
            .await?;
            let listener = TcpListener::bind_tcp("127.0.0.1:0".parse()?, Default::default())?;
            let port = listener.bind_addr().port();
            // O HTTP API do librqbit é de gerência (add com output_folder, delete...): só leitura
            // e com senha aleatória, pra nenhum outro processo ou página web mexer nele.
            let http = HttpApi::new(
                Api::new(session.clone(), None, None),
                Some(HttpApiOptions {
                    read_only: true,
                    basic_auth: Some(("nagare".into(), pass.clone())),
                    ..Default::default()
                }),
            );
            tokio::spawn(http.make_http_api_and_run(listener, None));
            anyhow::Ok((session, port))
        })?;
        let streaming = Arc::default();
        let engine = Engine { rt, session, port, pass, streaming, allow_upload };
        engine.rt.block_on(engine.pause_all());
        let s = engine.session.clone();
        let playing = engine.streaming.clone();
        let allow_upload = engine.allow_upload;
        engine.rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                let playing = playing.lock().unwrap().clone();
                for h in handles(&s) {
                    let (st, complete) = stats_of(&h);
                    let streaming = playing.contains(h.info_hash().as_string().as_str());
                    if should_pause(&st, complete, streaming, allow_upload) {
                        let _ = s.pause(&h).await;
                    }
                }
            }
        });
        Ok(engine)
    }

    /// Adiciona o .torrent e devolve a URL de streaming (com senha) de um só arquivo: o `file` escolhido,
    /// o do `episode` (erro `NeedFile` se não achar exatamente um) ou, sem nenhum dos dois, o maior .mkv/.mp4.
    /// Marca o torrent como "tocando" (fora do limite de seed e da limpeza do cache) até `stop_streaming`.
    pub fn play(&self, torrent_url: &str, episode: Option<u32>, target: Option<EpKey>, ids: &[(String, u32)], file: Option<usize>) -> anyhow::Result<Stream> {
        self.rt.block_on(async {
            // 1ª passada só lê o metadado, pra escolher o arquivo antes de baixar qualquer coisa.
            let AddTorrentResponse::ListOnly(info) = self
                .add(
                    torrent_url,
                    AddTorrentOptions { list_only: true, ..Default::default() },
                    "Não consegui baixar o .torrent",
                )
                .await?
            else {
                bail!("resposta inesperada do librqbit");
            };
            let videos: Vec<(usize, String, u64)> = info
                .info
                .iter_file_details()
                .enumerate()
                .filter_map(|(i, f)| {
                    let name = f.filename.to_vec().join("/");
                    let ext = name.rsplit('.').next()?.to_ascii_lowercase();
                    (ext == "mkv" || ext == "mp4").then_some((i, name, f.len))
                })
                .collect();
            let (idx, name, _) = choose(&videos, episode, target, ids, file)?;
            let (id, handle) = match self
                .add(
                    torrent_url,
                    AddTorrentOptions {
                        only_files: Some(vec![idx]),
                        overwrite: true,
                        ..Default::default()
                    },
                    "Não consegui iniciar o download",
                )
                .await?
            {
                AddTorrentResponse::Added(id, h) => (id, h),
                // restaurado (pausado) ou já em andamento
                AddTorrentResponse::AlreadyManaged(id, h) => {
                    if let Some(mut only) = h.only_files().filter(|o| !o.contains(&idx)) {
                        only.push(idx);
                        self.session
                            .update_only_files(&h, &only.into_iter().collect())
                            .await
                            .context("Não consegui selecionar o arquivo do episódio")?;
                    }
                    let _ = self.session.unpause(&h).await;
                    (id, h)
                }
                AddTorrentResponse::ListOnly(_) => bail!("resposta inesperada do librqbit"),
            };
            let info_hash = handle.info_hash().as_string();
            self.streaming.lock().unwrap().insert(info_hash.clone());
            let only = handle.only_files().unwrap_or_else(|| vec![idx]);
            let selected: u64 = videos.iter().filter(|v| only.contains(&v.0)).map(|v| v.2).sum();
            Ok(Stream {
                url: format!(
                    "http://nagare:{}@127.0.0.1:{}/torrents/{id}/stream/{idx}",
                    self.pass, self.port
                ),
                info_hash,
                file_name: name,
                total_bytes: selected,
            })
        })
    }

    async fn add(
        &self,
        url: &str,
        opts: AddTorrentOptions,
        erro: &'static str,
    ) -> anyhow::Result<AddTorrentResponse> {
        tokio::time::timeout(ADD_TIMEOUT, self.session.add_torrent(AddTorrent::from_url(url), Some(opts)))
            .await
            .map_err(|_| anyhow::anyhow!("O .torrent demorou demais pra responder"))?
            .context(erro)
    }

    /// O mpv parou de tocar esse torrent: ele volta a valer pro limite de seed.
    pub fn stop_streaming(&self, info_hash: &str) {
        self.streaming.lock().unwrap().remove(info_hash);
    }

    /// O que está tocando ou abrindo agora.
    pub fn streaming(&self) -> Vec<String> {
        self.streaming.lock().unwrap().iter().cloned().collect()
    }

    pub fn stats(&self, info_hash: &str) -> Option<Stats> {
        let h = self.session.get(TorrentIdOrHash::try_from(info_hash).ok()?)?;
        Some(stats_of(&h).0)
    }

    pub fn remove(&self, info_hash: &str, delete_files: bool) -> anyhow::Result<()> {
        let id = TorrentIdOrHash::try_from(info_hash)?;
        // shortcut: torrent fora da sessão conta como removido, os arquivos podem ficar órfãos no disco; guardar o caminho no cache se isso aparecer
        if self.session.get(id).is_none() {
            return Ok(());
        }
        self.rt.block_on(self.session.delete(id, delete_files)).context("Não consegui apagar o torrent")
    }

    /// Pausa tudo (parar o seed ao sair do app). Também roda no `Drop`.
    pub fn shutdown(&self) {
        self.rt.block_on(self.pause_all());
    }

    async fn pause_all(&self) {
        for h in handles(&self.session) {
            let _ = self.session.pause(&h).await; // já pausado devolve erro, ok
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn handles(s: &Session) -> Vec<Arc<ManagedTorrent>> {
    s.with_torrents(|it| it.map(|(_, h)| h.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(uploaded: u64, total: u64) -> Stats {
        Stats { downloaded: total, uploaded, total, peers: 0, down_bps: 0 }
    }

    #[test]
    fn seed_para_so_com_ratio_1_e_completo() {
        assert!(!should_pause(&st(999, 1000), true, false, true));
        assert!(should_pause(&st(1000, 1000), true, false, true));
        assert!(!should_pause(&st(5000, 1000), false, false, true));
    }

    #[test]
    fn sem_upload_completo_pausa_na_hora() {
        assert!(should_pause(&st(0, 1000), true, false, false));
        assert!(!should_pause(&st(0, 1000), false, false, false));
        assert!(!should_pause(&st(0, 1000), true, true, false));
    }

    fn files(names: &[&str]) -> Vec<(usize, String, u64)> {
        names.iter().enumerate().map(|(i, n)| (i, n.to_string(), 100)).collect()
    }

    #[test]
    fn escolhe_o_arquivo_do_episodio_no_batch() {
        let names: Vec<String> = (1..=12).rev().map(|n| format!("[Grp] Show - {n:02} (BD 1080p FLAC 2.0+5.1).mkv")).collect();
        let list = files(&names.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(pick_file(&list, 5, None, &[]).unwrap(), 7);
        assert_eq!(pick_file(&list, 12, None, &[]).unwrap(), 0);
    }

    #[test]
    fn episodio_ausente_ou_repetido_pede_o_arquivo() {
        let list = files(&["Show - 02.mkv", "Show - 01.mkv", "Show - 02v2.mkv"]);
        for ep in [2, 7] {
            let NeedFile(all) = pick_file(&list, ep, None, &[]).unwrap_err();
            let names: Vec<&str> = all.iter().map(|v| v.1.as_str()).collect();
            assert_eq!(names, ["Show - 01.mkv", "Show - 02.mkv", "Show - 02v2.mkv"]);
        }
        assert_eq!(pick_file(&list, 1, None, &[]).unwrap(), 1);
    }

    #[test]
    fn choose_cobre_os_casos_do_pacote() {
        let un = |v: &[(usize, String, u64)], ep, f| choose(v, ep, None, &[], f).map(|c| c.0).map_err(|e| e.to_string());
        assert_eq!(un(&files(&["Show Especial.mkv"]), Some(5), None), Ok(0));
        let doze: Vec<String> = (1..=12).map(|n| format!("Show - {n:02} [1080p].mkv")).collect();
        let doze = files(&doze.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(un(&doze, Some(5), None), Ok(4));
        assert_eq!(un(&doze, Some(5), Some(9)), Ok(9));
        assert_eq!(un(&files(&["a.mkv"]), Some(5), Some(0)), Ok(0));
        assert!(un(&doze, Some(20), None).unwrap_err().contains("Escolha o arquivo"));
        assert!(un(&doze, None, None).is_ok());
    }

    fn key(season: u32, episode: u32, absolute: u32) -> Option<EpKey> {
        Some(EpKey { season, episode, absolute })
    }

    #[test]
    fn temporada_do_arquivo_decide() {
        let list = files(&["Show - S03E01v2.mkv", "Show - S04E01v2.mkv"]);
        assert_eq!(pick_file(&list, 1, key(4, 1, 60), &[]).unwrap(), 1);
        assert_eq!(pick_file(&list, 1, key(3, 1, 40), &[]).unwrap(), 0);
        assert_eq!(choose(&list, Some(1), key(4, 1, 60), &[], None).unwrap().0, 1);
        assert!(pick_file(&list, 1, key(1, 1, 1), &[]).is_err());
        assert_eq!(pick_file(&list, 1, None, &[]).unwrap_err().0.len(), 2);
    }

    #[test]
    fn alvo_acha_o_episodio_no_pacote_da_temporada() {
        let names: Vec<String> = (1..=13).rev().map(|n| format!("[GroupC] Demo Test 2020 - S01E{n:02}.mkv")).collect();
        let list = files(&names.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(pick_file(&list, 1, key(1, 1, 1), &[]).unwrap(), 12);
        assert_eq!(choose(&list, Some(1), key(1, 1, 1), &[], None).unwrap().0, 12);
    }

    #[test]
    fn release_de_outra_temporada_pede_o_arquivo() {
        let list = files(&["[GroupE] Demo Test - S03E01.mkv", "[GroupE] Demo Test - S03E02.mkv"]);
        assert!(choose(&list, Some(1), key(1, 1, 1), &[], None).unwrap_err().downcast_ref::<NeedFile>().is_some());
        let um = files(&["[GroupE] Demo Test - S03E01.mkv"]);
        assert!(choose(&um, Some(1), key(1, 1, 1), &[], None).unwrap_err().downcast_ref::<NeedFile>().is_some());
        assert_eq!(choose(&um, Some(1), key(3, 1, 40), &[], None).unwrap().0, 0);
        assert_eq!(choose(&um, Some(1), None, &[], None).unwrap().0, 0);
    }

    #[test]
    fn pasta_da_temporada_conta() {
        let list = files(&["Pack/Season 01/[X] - 14.mkv", "Pack/Season 02/[X] - 14.mkv", "Pack/Season 02/[X] - 13.mkv"]);
        assert_eq!(pick_file(&list, 1, key(2, 14, 39), &[]).unwrap(), 1);
        assert_eq!(pick_file(&list, 1, key(1, 14, 14), &[]).unwrap(), 0);
        let solto = files(&["Pack [Season 01 + Season 02]/[X] - 14.mkv"]);
        assert_eq!(pick_file(&solto, 1, key(1, 14, 14), &[]).unwrap(), 0);
        assert!(pick_file(&solto, 1, key(2, 14, 39), &[]).is_err());
    }

    #[test]
    fn pacote_com_pasta_por_entrada_desempata_pelo_caminho() {
        let list = files(&[
            "[GroupD] High School DxD Complete Series/[GroupD] High School DxD Born/[GroupD] High School DxD Born - 01.mkv",
            "[GroupD] High School DxD Complete Series/[GroupD] High School DxD Hero/[GroupD] High School DxD Hero - 00.mkv",
            "[GroupD] High School DxD Complete Series/[GroupD] High School DxD Hero/[GroupD] High School DxD Hero - 01.mkv",
            "[GroupD] High School DxD Complete Series/[GroupD] High School DxD New/[GroupD] High School DxD New - 01.mkv",
            "[GroupD] High School DxD Complete Series/[GroupD] High School DxD/[GroupD] High School DxD - 01.mkv",
            "[GroupD] High School DxD Complete Series/NC/[GroupD] High School DxD - 01.mkv",
            "[GroupD] High School DxD Complete Series/Specials/[GroupD] High School DxD - 01.mkv",
        ]);
        let ids = |t| vec![release::season_split(t)];
        assert_eq!(pick_file(&list, 1, key(1, 1, 1), &ids("High School DxD")).unwrap(), 4);
        assert_eq!(pick_file(&list, 1, key(0, 18, 41), &ids("High School DxD HERO")).unwrap(), 2);
        assert_eq!(pick_file(&list, 1, key(2, 1, 15), &ids("High School DxD NEW")).unwrap(), 3);
        assert_eq!(pick_file(&list, 1, key(3, 1, 28), &ids("High School DxD BorN")).unwrap(), 0);
        assert!(pick_file(&list, 1, key(1, 1, 1), &[]).is_err());
        assert!(pick_file(&list, 1, key(1, 1, 1), &ids("Outro Anime")).is_err());
    }

    #[test]
    fn need_file_volta_pelo_downcast() {
        let e: anyhow::Error = NeedFile(vec![(3, "a.mkv".into(), 1)]).into();
        assert_eq!(e.downcast_ref::<NeedFile>().unwrap().0[0].0, 3);
        assert_eq!(e.to_string(), "Escolha o arquivo do episódio");
    }

    #[test]
    fn seed_nao_pausa_o_que_esta_tocando() {
        assert!(!should_pause(&st(5000, 1000), true, true, true));
    }

    #[test]
    fn marcas_de_streaming_sao_independentes() {
        let dir = std::env::temp_dir().join(format!("nagare-torrent-streaming-{}", std::process::id()));
        let engine = Engine::start(dir.clone(), false).unwrap();
        engine.streaming.lock().unwrap().extend(["a".to_string(), "b".to_string()]);
        engine.stop_streaming("a");
        assert_eq!(engine.streaming(), ["b"]);
        engine.stop_streaming("nao-marcado");
        assert_eq!(engine.streaming(), ["b"]);
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Manda uma requisição crua e devolve a linha de status.
    fn status(port: u16, req: &str) -> String {
        use std::io::{Read, Write};
        let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(sock, "{req}\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
        let mut buf = [0u8; 64];
        let n = sock.read(&mut buf).unwrap();
        String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string()
    }

    #[test]
    fn remove_de_hash_fora_da_sessao_e_ok() {
        let dir = std::env::temp_dir().join(format!("nagare-torrent-remove-{}", std::process::id()));
        let engine = Engine::start(dir.clone(), false).unwrap();
        assert!(engine.remove("0123456789abcdef0123456789abcdef01234567", true).is_ok());
        assert!(engine.remove("nao-e-hash", true).is_err());
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn api_local_exige_senha_e_nao_aceita_escrita() {
        let dir = std::env::temp_dir().join(format!("nagare-torrent-auth-{}", std::process::id()));
        let engine = Engine::start(dir.clone(), false).unwrap();
        let port = engine.port;
        // sem senha: 401, até pra leitura
        assert!(status(port, "GET /torrents HTTP/1.1").contains("401"));
        assert!(status(port, "POST /torrents HTTP/1.1").contains("401"));
        // com a senha certa, a escrita (add/delete) nem existe: 404 ou 405
        let auth = format!("Authorization: Basic {}", b64(&format!("nagare:{}", engine.pass)));
        for req in ["POST /torrents", "POST /torrents/0/delete", "POST /torrents/0/forget"] {
            let st = status(port, &format!("{req} HTTP/1.1\r\n{auth}"));
            assert!(st.contains("404") || st.contains("405"), "{req}: {st}");
        }
        assert!(status(port, &format!("GET /torrents HTTP/1.1\r\n{auth}")).contains("200"));
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn b64(s: &str) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.as_bytes().chunks(3) {
            let n = c.iter().enumerate().fold(0u32, |a, (i, b)| a | (*b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= c.len() {
                    out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    #[ignore = "rede: baixa o Sintel (CC) de webtorrent.io"]
    fn torrent_play_serve_range() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("nagare-torrent-test-{}", std::process::id()));
        let engine = Engine::start(dir.clone(), false).unwrap();
        let s = engine.play("https://webtorrent.io/torrents/sintel.torrent", None, None, &[], None).unwrap();
        println!("stream: {} ({}, {} bytes)", s.url, s.file_name, s.total_bytes);
        let addr = s.url.strip_prefix("http://").unwrap();
        let (cred, addr) = addr.split_once('@').unwrap();
        let (host, path) = addr.split_once('/').unwrap();
        let mut sock = std::net::TcpStream::connect(host).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        write!(
            sock,
            "GET /{path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic {}\r\nRange: bytes=0-1023\r\nConnection: close\r\n\r\n",
            b64(cred)
        )
        .unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let sep = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            let n = sock.read(&mut chunk).expect("sem resposta em 60 s");
            assert!(n > 0, "conexão fechada antes do cabeçalho");
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..sep]).to_string();
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        while buf.len() - sep < 1024 {
            let n = sock.read(&mut chunk).expect("sem corpo em 60 s");
            assert!(n > 0, "conexão fechada antes dos 1024 bytes");
            buf.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(buf.len() - sep, 1024);
        // o mpv aceita a senha na URL e decodifica alguns quadros
        let mpv = std::env::var("NAGARE_TEST_MPV").unwrap_or_default();
        if std::path::Path::new(&mpv).exists() {
            let out = std::process::Command::new(&mpv)
                .args(["--no-config", "--no-audio", "--vo=null", "--length=5", &s.url])
                .output()
                .unwrap();
            println!("mpv: {} {}", out.status, String::from_utf8_lossy(&out.stdout));
            assert!(out.status.success());
        }
        assert!(engine.stats(&s.info_hash).is_some());
        engine.remove(&s.info_hash, true).unwrap();
        assert!(engine.stats(&s.info_hash).is_none());
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }
}
