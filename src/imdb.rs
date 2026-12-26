//! Notas do IMDb: baixa os arquivos públicos quando uma página de anime pede e guarda no PC só o que é de anime.
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use chrono::{DateTime, Utc};
use flate2::read::MultiGzDecoder;
use gpui::Context;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{app::Shared, meta::EpKey};

const MAP_URL: &str = "https://raw.githubusercontent.com/Fribb/anime-lists/master/anime-list-full.json";
const EPISODES_URL: &str = "https://datasets.imdbws.com/title.episode.tsv.gz";
const RATINGS_URL: &str = "https://datasets.imdbws.com/title.ratings.tsv.gz";
const MAP_FILE: &str = "imdb-mapa.json";
const RATINGS_FILE: &str = "imdb-notas.json";
const MAP_AGE: i64 = 7 * 24 * 3600;
const RECENT: i64 = 14 * 24 * 3600;
const CHECK: i64 = 6 * 3600;
const RETRY: Duration = Duration::from_secs(30 * 60);
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Menos que isso é arquivo mudado ou cortado, não dado novo.
const MIN_SERIES: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rating {
    /// De 0 a 100.
    pub tenths: u8,
    pub votes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Episode(u32, u32, u32);

impl Episode {
    fn season(self) -> u32 {
        self.0
    }
    fn number(self) -> u32 {
        self.1
    }
    fn id(self) -> u32 {
        self.2
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Map {
    built: i64,
    anime: HashMap<i64, u32>,
    anidb: HashMap<i64, u32>,
    series: HashMap<u32, Vec<Episode>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Ratings {
    etag: Option<String>,
    checked: i64,
    of: HashMap<u32, Rating>,
}

#[derive(Clone, Default)]
pub struct Data {
    map: Option<Arc<Map>>,
    ratings: Option<Arc<Ratings>>,
}

/// O que a página de um anime sabe, depois da resposta do ani.zip.
pub struct Page {
    pub id: i64,
    pub releasing: bool,
    /// Episódios que saíram nos últimos 14 dias.
    pub recent: Vec<EpKey>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Plan {
    All,
    Ratings,
    Nothing,
}

fn cooling(since_failure: Option<Duration>) -> bool {
    since_failure.is_some_and(|since| since < RETRY)
}

pub fn recent(dates: &HashMap<u32, String>, keys: &HashMap<u32, EpKey>, now: i64) -> Vec<EpKey> {
    dates
        .iter()
        .filter(|(_, d)| DateTime::parse_from_rfc3339(d).is_ok_and(|d| (now - RECENT..=now).contains(&d.timestamp())))
        .filter_map(|(n, _)| keys.get(n).copied())
        .collect()
}

impl Data {
    fn rating(&self, id: u32) -> Option<Rating> {
        self.ratings.as_ref()?.of.get(&id).copied()
    }

    pub fn anidb(&self, anilist_id: i64) -> Option<u32> {
        self.map.as_ref()?.anidb.get(&anilist_id).copied()
    }

    /// A nota da série é uma só para todas as temporadas.
    pub fn show(&self, anilist_id: i64) -> Option<Rating> {
        self.rating(*self.map.as_ref()?.anime.get(&anilist_id)?)
    }

    pub fn episode(&self, anilist_id: i64, key: EpKey) -> Option<Rating> {
        self.rating(self.pair(anilist_id, key)?)
    }

    // shortcut: temporada de mesmo número com outro conteúdo nos dois lados dá a nota errada; sem conserto só com estes arquivos
    fn pair(&self, anilist_id: i64, key: EpKey) -> Option<u32> {
        let map = self.map.as_ref()?;
        let episodes = map.series.get(map.anime.get(&anilist_id)?)?;
        let by_season = episodes.iter().find(|e| e.season() == key.season && e.number() == key.episode);
        let mut same = episodes.iter().filter(|e| key.absolute != 0 && e.number() == key.absolute);
        let by_absolute = same.next().filter(|first| same.all(|e| e.season() == first.season()));
        match (by_season, by_absolute) {
            (Some(s), Some(a)) if s.id() != a.id() && a.season() == 1 => None,
            (s, a) => s.or(a).map(|e| e.id()),
        }
    }

    fn plan(&self, page: &Page, now: i64) -> Plan {
        let Some(map) = &self.map else { return Plan::All };
        let missing = (page.releasing && !map.anime.contains_key(&page.id)) || page.recent.iter().any(|&k| self.pair(page.id, k).is_none());
        if now - map.built >= MAP_AGE && missing {
            Plan::All
        } else if now - self.ratings.as_ref().map_or(0, |r| r.checked) >= CHECK {
            Plan::Ratings
        } else {
            Plan::Nothing
        }
    }

    /// Arquivo ausente ou ilegível fica de fora.
    fn load(dir: &Path) -> Data {
        fn read<T: DeserializeOwned>(path: PathBuf) -> Option<Arc<T>> {
            serde_json::from_slice(&std::fs::read(path).ok()?).ok().map(Arc::new)
        }
        Data { map: read(dir.join(MAP_FILE)), ratings: read(dir.join(RATINGS_FILE)) }
    }
}

fn tconst(text: &str) -> Option<u32> {
    text.strip_prefix("tt")?.parse().ok()
}

/// Linha a linha: o `title.episode` aberto passa de 250 MB.
fn tsv(gz: &[u8], header: &str, mut row: impl FnMut(std::str::Split<char>)) -> Result<()> {
    let mut reader = BufReader::with_capacity(1 << 16, MultiGzDecoder::new(gz));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    ensure!(line.trim_end() == header, "cabeçalho inesperado");
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        row(line.trim_end().split('\t'));
    }
}

fn build_map(fribb: &[u8], episodes: &[u8], now: i64) -> Result<Map> {
    #[derive(Deserialize)]
    struct Entry {
        #[serde(default)]
        anilist_id: serde_json::Value,
        #[serde(default)]
        anidb_id: serde_json::Value,
        #[serde(default)]
        imdb_id: serde_json::Value,
    }
    let entries: Vec<Entry> = serde_json::from_slice(fribb).context("lista do Fribb inválida")?;
    let mut map = Map { built: now, ..Default::default() };
    for e in entries {
        if let (Some(anilist), Some(Ok(anidb))) = (e.anilist_id.as_i64(), e.anidb_id.as_u64().map(u32::try_from)) {
            map.anidb.insert(anilist, anidb);
        }
        let imdb = e.imdb_id.as_array().and_then(|ids| ids.iter().filter_map(|v| v.as_str()).find(|id| id.starts_with("tt")));
        if let (Some(anilist), Some(series)) = (e.anilist_id.as_i64(), imdb.and_then(tconst)) {
            map.anime.insert(anilist, series);
            map.series.entry(series).or_default();
        }
    }
    tsv(episodes, "tconst\tparentTconst\tseasonNumber\tepisodeNumber", |mut f| {
        let (Some(id), Some(parent), Some(season), Some(number)) = (f.next(), f.next(), f.next(), f.next()) else { return };
        let Some(list) = tconst(parent).and_then(|p| map.series.get_mut(&p)) else { return };
        if let (Some(id), Ok(season), Ok(number)) = (tconst(id), season.parse(), number.parse()) {
            list.push(Episode(season, number, id));
        }
    })?;
    for list in map.series.values_mut() {
        list.sort_by_key(|e| (e.season(), e.number(), e.id()));
    }
    ensure!(map.series.values().filter(|l| !l.is_empty()).count() >= MIN_SERIES, "poucas séries no resultado");
    Ok(map)
}

fn build_ratings(map: &Map, gz: &[u8], etag: Option<String>, now: i64) -> Result<Ratings> {
    let wanted: HashSet<u32> = map.series.iter().flat_map(|(&s, list)| list.iter().map(|e| e.id()).chain([s])).collect();
    let mut of = HashMap::new();
    tsv(gz, "tconst\taverageRating\tnumVotes", |mut f| {
        let (Some(id), Some(average), Some(votes)) = (f.next(), f.next(), f.next()) else { return };
        let Some(id) = tconst(id).filter(|id| wanted.contains(id)) else { return };
        if let (Ok(average), Ok(votes)) = (average.parse::<f32>(), votes.parse())
            && (0. ..=10.).contains(&average)
        {
            of.insert(id, Rating { tenths: (average * 10.).round() as u8, votes });
        }
    })?;
    ensure!(map.series.keys().filter(|s| of.contains_key(s)).count() >= MIN_SERIES, "poucas séries com nota");
    Ok(Ratings { etag, checked: now, of })
}

/// Grava ao lado e renomeia: falha no meio deixa o arquivo antigo inteiro.
fn save<T: Serialize>(dir: &Path, name: &str, value: &T) -> Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
    std::fs::rename(tmp, dir.join(name))?;
    Ok(())
}

enum Downloaded {
    All { fribb: Vec<u8>, episodes: Vec<u8>, ratings: Vec<u8>, etag: Option<String> },
    Ratings { gz: Vec<u8>, etag: Option<String> },
    /// 304: só a hora da checagem muda.
    Unchanged,
}

/// Monta tudo na memória antes de trocar qualquer arquivo.
fn apply(dir: &Path, old: &Data, downloaded: Downloaded, now: i64) -> Result<Data> {
    let mut data = old.clone();
    match downloaded {
        Downloaded::All { fribb, episodes, ratings, etag } => {
            let map = build_map(&fribb, &episodes, now)?;
            let ratings = build_ratings(&map, &ratings, etag, now)?;
            // as notas primeiro: mapa novo com o ETag antigo ficaria sem as notas novas
            save(dir, RATINGS_FILE, &ratings)?;
            save(dir, MAP_FILE, &map)?;
            data = Data { map: Some(Arc::new(map)), ratings: Some(Arc::new(ratings)) };
        }
        Downloaded::Ratings { gz, etag } => {
            let ratings = build_ratings(data.map.as_ref().context("sem mapa")?, &gz, etag, now)?;
            save(dir, RATINGS_FILE, &ratings)?;
            data.ratings = Some(Arc::new(ratings));
        }
        Downloaded::Unchanged => {
            let mut ratings = Ratings::clone(data.ratings.as_ref().context("sem notas")?);
            ratings.checked = now;
            save(dir, RATINGS_FILE, &ratings)?;
            data.ratings = Some(Arc::new(ratings));
        }
    }
    Ok(data)
}

/// `None` = 304.
async fn get(http: &reqwest::Client, url: &str, etag: Option<String>) -> Result<Option<(Vec<u8>, Option<String>)>> {
    let mut request = http.get(url).timeout(TIMEOUT);
    if let Some(etag) = etag {
        request = request.header("if-none-match", etag);
    }
    let response = request.send().await?.error_for_status()?;
    match response.status().as_u16() {
        304 => Ok(None),
        200 => {
            let etag = response.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
            Ok(Some((response.bytes().await?.to_vec(), etag)))
        }
        status => bail!("resposta {status}"),
    }
}

async fn download(http: &reqwest::Client, plan: Plan, etag: Option<String>) -> Result<Downloaded> {
    if plan == Plan::Ratings {
        return Ok(get(http, RATINGS_URL, etag).await?.map_or(Downloaded::Unchanged, |(gz, etag)| Downloaded::Ratings { gz, etag }));
    }
    let (fribb, _) = get(http, MAP_URL, None).await?.context("Fribb sem conteúdo")?;
    let (episodes, _) = get(http, EPISODES_URL, None).await?.context("episódios sem conteúdo")?;
    let (ratings, etag) = get(http, RATINGS_URL, None).await?.context("notas sem conteúdo")?;
    Ok(Downloaded::All { fribb, episodes, ratings, etag })
}

#[derive(Default)]
pub struct Imdb {
    data: Data,
    loaded: bool,
    /// Página que pediu antes de os arquivos serem lidos: sem eles tudo pareceria faltar.
    waiting: Option<Page>,
    busy: bool,
    failed: Option<Instant>,
}

impl Imdb {
    pub fn data(&self) -> &Data {
        &self.data
    }

    pub fn open(&mut self, shared: &Shared, cx: &mut Context<Self>) {
        let (shared, dir) = (shared.clone(), shared.dir.clone());
        let read = cx.background_executor().spawn(async move { Data::load(&dir) });
        cx.spawn(async move |this, cx| {
            let data = read.await;
            let _ = this.update(cx, |this, cx| {
                this.data = data;
                this.loaded = true;
                if let Some(page) = this.waiting.take() {
                    this.visit(&shared, page, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Só a página de um anime chama: nada baixa ao abrir o app.
    pub fn visit(&mut self, shared: &Shared, page: Page, cx: &mut Context<Self>) {
        if shared.demo {
            return;
        }
        if !self.loaded {
            self.waiting = Some(page);
            return;
        }
        let now = Utc::now().timestamp();
        let plan = self.data.plan(&page, now);
        if plan == Plan::Nothing || self.busy || cooling(self.failed.map(|at| at.elapsed())) {
            return;
        }
        self.busy = true;
        let (http, dir, old) = (shared.http.clone(), shared.dir.clone(), self.data.clone());
        let etag = old.ratings.as_ref().and_then(|r| r.etag.clone());
        let downloaded = shared.net(async move { download(&http, plan, etag).await });
        cx.spawn(async move |this, cx| {
            let fresh = match downloaded.await {
                Ok(files) => cx.background_executor().spawn(async move { apply(&dir, &old, files, now) }).await,
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match fresh {
                    Ok(data) => {
                        this.data = data;
                        cx.notify();
                    }
                    Err(_) => this.failed = Some(Instant::now()),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::Write as _;

    use super::*;

    fn gz(text: &str) -> Vec<u8> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(text.as_bytes()).unwrap();
        out.finish().unwrap()
    }

    fn key(season: u32, episode: u32, absolute: u32) -> EpKey {
        EpKey { season, episode, absolute }
    }

    /// Notas inventadas para os testes das telas: (anilist_id, décimos).
    pub fn with_shows(shows: &[(i64, u8)]) -> Data {
        let anime = shows.iter().map(|&(id, _)| (id, id as u32)).collect();
        let of = shows.iter().map(|&(id, tenths)| (id as u32, Rating { tenths, votes: 1 })).collect();
        Data { map: Some(Arc::new(Map { anime, ..Default::default() })), ratings: Some(Arc::new(Ratings { of, ..Default::default() })) }
    }

    /// `n` séries inventadas com um episódio cada: anilist i, série i, episódio 100000 + i.
    fn files(n: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let fribb: Vec<_> = (1..=n).map(|i| serde_json::json!({"anilist_id": i, "imdb_id": [format!("tt{i}")]})).collect();
        let mut episodes = String::from("tconst\tparentTconst\tseasonNumber\tepisodeNumber\n");
        let mut ratings = String::from("tconst\taverageRating\tnumVotes\n");
        for i in 1..=n {
            episodes += &format!("tt{}\ttt{i}\t1\t1\n", 100_000 + i);
            ratings += &format!("tt{i}\t7.5\t10\ntt{}\t8.6\t20\n", 100_000 + i);
        }
        (serde_json::to_vec(&fribb).unwrap(), gz(&episodes), gz(&ratings))
    }

    fn all(n: u32) -> Downloaded {
        let (fribb, episodes, ratings) = files(n);
        Downloaded::All { fribb, episodes, ratings, etag: Some("v1".into()) }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nagare-imdb-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn leitura_do_fribb_e_dos_episodios() {
        let mut fribb: Vec<serde_json::Value> = serde_json::from_slice(&files(1000).0).unwrap();
        fribb.extend([
            serde_json::json!({"anilist_id": 5001, "anidb_id": 77}),
            serde_json::json!({"anilist_id": 5002, "imdb_id": [""]}),
            serde_json::json!({"anilist_id": 5003, "imdb_id": []}),
            serde_json::json!({"anilist_id": 5004, "imdb_id": ["", "tt1", "tt2"]}),
            serde_json::json!({"imdb_id": ["tt3"]}),
        ]);
        let mut episodes = String::from("tconst\tparentTconst\tseasonNumber\tepisodeNumber\n");
        for i in 1..=1000 {
            episodes += &format!("tt{}\ttt{i}\t1\t1\n", 100_000 + i);
        }
        episodes += "tt9\ttt1\t\\N\t\\N\nlixo\ttt1\t1\t2\ntt10\ttt1\tx\t2\ncurta\n\ntt11\ttt99999\t1\t1\ntt12\ttt1\t2\t1\n";
        let map = build_map(&serde_json::to_vec(&fribb).unwrap(), &gz(&episodes), 7).unwrap();
        assert_eq!((map.built, map.anime.len(), map.anime[&5004]), (7, 1001, 1));
        assert!([5001, 5002, 5003].iter().all(|id| !map.anime.contains_key(id)));
        assert_eq!(map.anidb, HashMap::from([(5001, 77)]));
        assert_eq!(map.series[&1], [Episode(1, 1, 100_001), Episode(2, 1, 12)]);
    }

    #[test]
    fn notas_so_do_mapa_e_linha_ruim_pulada() {
        let (fribb, episodes, _) = files(1000);
        let map = build_map(&fribb, &episodes, 0).unwrap();
        let mut ratings = String::from("tconst\taverageRating\tnumVotes\n");
        for i in 1..=1000 {
            ratings += &format!("tt{i}\t7.5\t10\n");
        }
        ratings += "tt100001\t8.6\t1234\ntt100002\t\\N\t\\N\ntt100003\t99\t1\ntt100004\ntt555555\t9.0\t9\n";
        let r = build_ratings(&map, &gz(&ratings), None, 0).unwrap();
        assert_eq!((r.of.len(), r.of[&100_001]), (1001, Rating { tenths: 86, votes: 1234 }));
    }

    #[test]
    fn cabecalho_errado_arquivo_cortado_ou_pequeno_sao_recusados() {
        let (fribb, episodes, ratings) = files(1000);
        let map = build_map(&fribb, &episodes, 0).unwrap();
        assert!(build_map(&fribb, &gz("outro\tcabecalho\n"), 0).is_err());
        assert!(build_map(&fribb, &episodes[..episodes.len() / 2], 0).is_err());
        assert!(build_map(b"{", &episodes, 0).is_err());
        assert!(build_ratings(&map, &gz("tconst\tnota\n"), None, 0).is_err());
        assert!(build_ratings(&map, &ratings[..ratings.len() / 2], None, 0).is_err());
        let (fribb, episodes, ratings) = files(999);
        assert!(build_map(&fribb, &episodes, 0).is_err());
        assert!(build_ratings(&build_map(&files(1000).0, &files(1000).1, 0).unwrap(), &ratings, None, 0).is_err());
    }

    #[test]
    fn ida_e_volta_falha_mantem_o_antigo_e_304_so_atualiza_a_hora() {
        let dir = temp("disco");
        assert!(Data::load(&dir).map.is_none());
        let data = apply(&dir, &Data::default(), all(1000), 100).unwrap();
        assert_eq!(data.show(1), Some(Rating { tenths: 75, votes: 10 }));
        let read = Data::load(&dir);
        assert_eq!(read.episode(1, key(1, 1, 1)), Some(Rating { tenths: 86, votes: 20 }));
        assert_eq!((read.map.as_ref().unwrap().built, read.ratings.as_ref().unwrap().etag.as_deref()), (100, Some("v1")));

        let before = [MAP_FILE, RATINGS_FILE].map(|f| std::fs::read(dir.join(f)).unwrap());
        assert!(apply(&dir, &data, all(999), 200).is_err());
        assert!(apply(&dir, &data, Downloaded::Ratings { gz: gz("x\n"), etag: None }, 200).is_err());
        assert_eq!([MAP_FILE, RATINGS_FILE].map(|f| std::fs::read(dir.join(f)).unwrap()), before);

        apply(&dir, &data, Downloaded::Unchanged, 300).unwrap();
        let read = Data::load(&dir);
        let ratings = read.ratings.as_ref().unwrap();
        assert_eq!((ratings.checked, ratings.etag.as_deref(), ratings.of.len()), (300, Some("v1"), 2000));
        assert_eq!(read.map.as_ref().unwrap().built, 100);
        std::fs::write(dir.join(RATINGS_FILE), "{").unwrap();
        assert!(Data::load(&dir).ratings.is_none() && Data::load(&dir).map.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn data(episodes: &[(u32, u32, u32)], rated: &[u32], built: i64, checked: i64) -> Data {
        let episodes = episodes.iter().map(|&(s, n, id)| Episode(s, n, id)).collect();
        let map = Map { built, anime: HashMap::from([(1, 1)]), series: HashMap::from([(1, episodes)]), ..Default::default() };
        let of = rated.iter().map(|&id| (id, Rating { tenths: 80, votes: 1 })).collect();
        Data { map: Some(Arc::new(map)), ratings: Some(Arc::new(Ratings { etag: None, checked, of })) }
    }

    #[test]
    fn regra_do_episodio() {
        let d = data(&[(1, 1, 11), (1, 2, 12), (1, 27, 127), (2, 1, 21), (2, 2, 22), (3, 40, 340), (4, 40, 440), (5, 50, 550), (2, 3, 23)], &[], 0, 0);
        let pair = |k| d.pair(1, k);
        // temporada e número, sem absoluto ou com ele apontando o mesmo
        assert_eq!(pair(key(2, 1, 0)), Some(21));
        assert_eq!(pair(key(1, 2, 2)), Some(12));
        // só o absoluto acha, se o número estiver em uma única temporada
        assert_eq!(pair(key(9, 9, 50)), Some(550));
        assert_eq!(pair(key(9, 9, 40)), None);
        assert_eq!(pair(key(9, 9, 0)), None);
        // discordância: com a temporada 1 fica sem nota, fora dela vale a temporada
        assert_eq!(pair(key(2, 1, 27)), None);
        assert_eq!(pair(key(1, 2, 50)), Some(12));
        assert_eq!(pair(key(2, 2, 40)), Some(22));
        // par sem nota não cai no outro
        let d = data(&[(2, 1, 21), (5, 50, 550)], &[550], 0, 0);
        assert_eq!((d.pair(1, key(2, 1, 50)), d.episode(1, key(2, 1, 50))), (Some(21), None));
        assert_eq!(d.episode(1, key(9, 9, 50)), Some(Rating { tenths: 80, votes: 1 }));
        assert_eq!((d.show(1), d.show(2), Data::default().show(1)), (None, None, None));
    }

    #[test]
    fn o_que_baixar() {
        let now = 100 * MAP_AGE;
        let (old, young) = (now - MAP_AGE, now - MAP_AGE + 1);
        let page = |id, releasing, recent: &[EpKey]| Page { id, releasing, recent: recent.to_vec() };
        let (paired, unpaired) = (key(1, 1, 1), key(1, 2, 2));
        let d = |built, checked| data(&[(1, 1, 11)], &[], built, checked);
        assert_eq!(Data::default().plan(&page(1, false, &[]), now), Plan::All);
        assert_eq!(d(old, now).plan(&page(1, true, &[unpaired]), now), Plan::All);
        assert_eq!(d(old, now).plan(&page(1, true, &[paired]), now), Plan::Nothing);
        assert_eq!(d(young, now).plan(&page(1, true, &[unpaired]), now), Plan::Nothing);
        assert_eq!(d(young, now).plan(&page(2, true, &[]), now), Plan::Nothing);
        assert_eq!(d(old, now).plan(&page(2, true, &[]), now), Plan::All);
        // terminado há tempo e fora do mapa: nunca baixa o mapa de novo
        assert_eq!(d(old, now).plan(&page(2, false, &[]), now), Plan::Nothing);
        assert_eq!(d(old, now - CHECK).plan(&page(2, false, &[]), now), Plan::Ratings);
        assert_eq!(d(old, now - CHECK + 1).plan(&page(1, false, &[]), now), Plan::Nothing);
        let no_ratings = Data { ratings: None, ..d(young, 0) };
        assert_eq!(no_ratings.plan(&page(1, false, &[]), now), Plan::Ratings);
    }

    #[test]
    fn espera_depois_da_falha() {
        assert!(!cooling(None) && !cooling(Some(RETRY)));
        assert!(cooling(Some(Duration::ZERO)) && cooling(Some(RETRY - Duration::from_secs(1))));
    }

    #[test]
    fn saiu_nos_ultimos_14_dias() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T12:00:00Z").unwrap().timestamp();
        let dates = [(1, "2026-12-12T12:00:00Z"), (2, "2026-12-12T11:59:59Z"), (3, "2026-12-27T00:00:00Z"), (4, "em breve"), (5, "2026-12-26T12:00:00Z")];
        let dates = dates.into_iter().map(|(n, d)| (n, d.to_string())).collect();
        let keys = (1..=4).chain([5]).map(|n| (n, key(1, n, n))).collect();
        let mut got: Vec<u32> = recent(&dates, &keys, now).iter().map(|k| k.episode).collect();
        got.sort();
        assert_eq!(got, [1, 5]);
    }

    /// Baixa cerca de 72 MB da origem, com o mesmo cliente de 15 s do app.
    #[tokio::test]
    #[ignore]
    async fn download_real() {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap();
        let dir = temp("rede");
        let start = Instant::now();
        let files = download(&http, Plan::All, None).await.unwrap();
        println!("baixou em {:?}", start.elapsed());
        let data = apply(&dir, &Data::default(), files, 100).unwrap();
        println!("pronto em {:?}", start.elapsed());
        let etag = data.ratings.as_ref().unwrap().etag.clone();
        assert!(etag.is_some());
        let again = download(&http, Plan::Ratings, etag).await.unwrap();
        assert!(matches!(again, Downloaded::Unchanged));
        apply(&dir, &data, again, 200).unwrap();
        let read = Data::load(&dir);
        assert_eq!((read.map.as_ref().unwrap().built, read.ratings.as_ref().unwrap().checked), (100, 200));
        assert!(matches!(download(&http, Plan::Ratings, None).await.unwrap(), Downloaded::Ratings { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Monta os dois arquivos a partir dos baixados, pela mesma função do app.
    /// `NAGARE_IMDB_DIR` tem os três, `NAGARE_IMDB_OUT` recebe o resultado, `NAGARE_IMDB_PROBE` = "anilist temporada número absoluto".
    #[test]
    #[ignore]
    fn dados_reais() {
        let var = |name| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("falta {name}")));
        let (from, out) = (var("NAGARE_IMDB_DIR"), var("NAGARE_IMDB_OUT"));
        let start = Instant::now();
        let read = |name| std::fs::read(from.join(name)).unwrap();
        let files = Downloaded::All {
            fribb: read("anime-list-full.json"),
            episodes: read("title.episode.tsv.gz"),
            ratings: read("title.ratings.tsv.gz"),
            etag: None,
        };
        let data = apply(&out, &Data::default(), files, Utc::now().timestamp()).unwrap();
        let took = start.elapsed();
        let (map, ratings) = (data.map.as_ref().unwrap(), data.ratings.as_ref().unwrap());
        let shows = map.series.keys().filter(|s| ratings.of.contains_key(s)).count();
        println!("tempo {took:?}");
        println!("animes {} series {} series com nota {shows} episodios no mapa {}", map.anime.len(), map.series.len(), map.series.values().map(Vec::len).sum::<usize>());
        println!("episodios com nota {}", ratings.of.len() - shows);
        for name in [MAP_FILE, RATINGS_FILE] {
            println!("{name} {} bytes", std::fs::metadata(out.join(name)).unwrap().len());
        }
        if let Ok(probe) = std::env::var("NAGARE_IMDB_PROBE") {
            let n: Vec<u32> = probe.split_whitespace().map(|n| n.parse().unwrap()).collect();
            println!("probe {:?}", data.episode(n[0].into(), key(n[1], n[2], n[3])));
        }
    }
}
