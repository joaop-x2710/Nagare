use anyhow::{Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};

#[derive(Debug, Clone, Default)]
pub struct Anime {
    pub id: i64,
    /// Título pra mostrar: inglês, ou romaji se não houver.
    pub title: String,
    /// Os grupos de release nomeiam os arquivos em romaji: é ele que vai pra busca no Nyaa.
    pub romaji: String,
    pub english: Option<String>,
    /// Capa grande (460 px).
    pub cover: String,
    /// Capa média (230 px).
    pub cover_medium: String,
    /// Cor média da capa, `#rrggbb`.
    pub color: Option<String>,
    pub synonyms: Vec<String>,
    pub format: Option<String>,
    pub status: Option<String>,
    /// Minutos por episódio.
    pub duration: Option<u32>,
    pub genres: Vec<String>,
    pub tags: Vec<Tag>,
    pub country: Option<String>,
    pub start: Option<FuzzyDate>,
    pub studio: Option<String>,
    pub episodes: Option<u32>,
    pub next_airing: Option<Airing>,
    /// Ainda não estreou: o total de episódios é só o previsto.
    pub upcoming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub name: String,
    pub rank: u32,
    pub spoiler: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct FuzzyDate {
    pub year: Option<i32>,
    pub month: Option<u32>,
    pub day: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Airing {
    pub episode: u32,
    /// Segundo Unix, em UTC.
    #[serde(rename = "airingAt")]
    pub airing_at: i64,
}

impl Anime {
    /// Episódios que já saíram.
    pub fn aired(&self, progress: u32, now: i64) -> u32 {
        match self.next_airing {
            _ if self.upcoming => 0,
            Some(n) if n.airing_at <= now => n.episode,
            Some(n) => n.episode.saturating_sub(1),
            None => self.episodes.unwrap_or(progress),
        }
    }
}

macro_rules! media_fields {
    () => {
        "id title{romaji english} synonyms format status episodes duration genres tags{name rank isMediaSpoiler isGeneralSpoiler isAdult} countryOfOrigin startDate{year month day} nextAiringEpisode{episode airingAt} coverImage{extraLarge large color} studios(isMain:true){nodes{name}}"
    };
}
pub(crate) use media_fields;

const SEARCH_QUERY: &str = concat!(
    "query($q:String){Page:Page(perPage:12){media(search:$q,type:ANIME,isAdult:false,sort:SEARCH_MATCH){",
    media_fields!(),
    "}}rec:Page(perPage:1){media(search:$q,type:ANIME,isAdult:false,sort:SEARCH_MATCH){id recommendations(sort:RATING_DESC,perPage:9){nodes{mediaRecommendation{type isAdult ",
    media_fields!(),
    "}}}}}}"
);

const TRENDING_QUERY: &str = concat!(
    "query($s:MediaSeason,$y:Int){Page(perPage:30){media(season:$s,seasonYear:$y,type:ANIME,isAdult:false,sort:TRENDING_DESC){",
    media_fields!(),
    "}}}"
);

const AIRING_QUERY: &str = "query($ids:[Int],$de:Int,$ate:Int,$p:Int){Page(page:$p,perPage:50){pageInfo{hasNextPage} airingSchedules(mediaId_in:$ids,airingAt_greater:$de,airingAt_lesser:$ate,sort:TIME){episode airingAt mediaId}}}";
/// Passo entre páginas da agenda: o AniList aceita 30 pedidos por minuto e recusa rajada.
const PAGE_GAP: Duration = Duration::from_millis(2500);

#[derive(Deserialize)]
struct SearchResponse {
    data: SearchData,
}
#[derive(Deserialize)]
struct SearchData {
    #[serde(rename = "Page")]
    page: Page,
    rec: Option<RecPage>,
}
#[derive(Deserialize)]
struct RecPage {
    media: Vec<RecOf>,
}
#[derive(Deserialize)]
struct RecOf {
    id: i64,
    recommendations: Option<Recommendations>,
}
#[derive(Deserialize)]
struct Recommendations {
    nodes: Option<Vec<Option<Node>>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    media_recommendation: Option<Recommended>,
}
#[derive(Deserialize)]
struct Recommended {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "isAdult")]
    is_adult: Option<bool>,
    #[serde(flatten)]
    media: Media,
}
#[derive(Deserialize)]
struct Page {
    media: Vec<Media>,
}
/// Tudo opcional: um campo ausente ou `null` nunca derruba a lista inteira.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    id: i64,
    title: Option<MediaTitle>,
    synonyms: Option<Vec<Option<String>>>,
    format: Option<String>,
    status: Option<String>,
    episodes: Option<u32>,
    duration: Option<u32>,
    genres: Option<Vec<Option<String>>>,
    tags: Option<Vec<Option<MediaTag>>>,
    country_of_origin: Option<String>,
    start_date: Option<FuzzyDate>,
    next_airing_episode: Option<Airing>,
    cover_image: Option<Cover>,
    studios: Option<Studios>,
}
#[derive(Deserialize)]
struct MediaTitle {
    romaji: Option<String>,
    english: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediaTag {
    name: Option<String>,
    rank: Option<u32>,
    is_media_spoiler: Option<bool>,
    is_general_spoiler: Option<bool>,
    is_adult: Option<bool>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Cover {
    extra_large: Option<String>,
    large: Option<String>,
    color: Option<String>,
}
#[derive(Deserialize)]
struct Studios {
    nodes: Option<Vec<Option<Studio>>>,
}
#[derive(Deserialize)]
struct Studio {
    name: Option<String>,
}

#[derive(Default)]
pub struct Search {
    pub found: Vec<Anime>,
    pub similar: Vec<Anime>,
    pub similar_to: Option<i64>,
}

pub fn parse_search(json: &str) -> Result<Search> {
    let r: SearchResponse = serde_json::from_str(json).context("resposta do AniList inválida")?;
    let found = r.data.page.media.into_iter().map(Anime::from).collect();
    let top = r.data.rec.and_then(|p| p.media.into_iter().next());
    let similar_to = top.as_ref().map(|t| t.id);
    let similar = top
        .and_then(|t| t.recommendations?.nodes)
        .into_iter()
        .flatten()
        .filter_map(|n| n?.media_recommendation)
        .filter(|r| r.kind.as_deref() == Some("ANIME") && r.is_adult != Some(true))
        .map(|r| Anime::from(r.media))
        .collect();
    Ok(Search { found, similar, similar_to })
}

impl From<Media> for Anime {
    fn from(m: Media) -> Self {
        let (romaji, english) = m.title.map_or((None, None), |t| (t.romaji, t.english));
        let romaji = romaji.unwrap_or_default();
        let cover = m.cover_image.unwrap_or_default();
        let large = cover.extra_large.clone().or_else(|| cover.large.clone()).unwrap_or_default();
        let tags = m.tags.into_iter().flatten().flatten().filter(|t| t.is_adult != Some(true)).filter_map(|t| {
            Some(Tag {
                name: t.name?,
                rank: t.rank.unwrap_or(0),
                spoiler: t.is_media_spoiler == Some(true) || t.is_general_spoiler == Some(true),
            })
        });
        Anime {
            id: m.id,
            title: english.clone().unwrap_or_else(|| romaji.clone()),
            romaji,
            english,
            cover_medium: cover.large.unwrap_or_else(|| large.clone()),
            cover: large,
            color: cover.color,
            synonyms: m.synonyms.into_iter().flatten().flatten().collect(),
            format: m.format,
            duration: m.duration,
            genres: m.genres.into_iter().flatten().flatten().collect(),
            tags: tags.collect(),
            country: m.country_of_origin,
            start: m.start_date,
            studio: m.studios.and_then(|s| s.nodes).into_iter().flatten().flatten().find_map(|s| s.name),
            episodes: m.episodes,
            next_airing: m.next_airing_episode,
            upcoming: m.status.as_deref() == Some("NOT_YET_RELEASED"),
            status: m.status,
        }
    }
}

async fn ask(http: &reqwest::Client, body: serde_json::Value) -> Result<String> {
    let text = async { http.post("https://graphql.anilist.co").header("content-type", "application/json").body(body.to_string()).send().await?.error_for_status()?.text().await };
    text.await.context("pedido ao AniList")
}

pub async fn search_anime(http: &reqwest::Client, q: &str) -> Result<Search> {
    parse_search(&ask(http, serde_json::json!({ "query": SEARCH_QUERY, "variables": { "q": q } })).await?)
}

pub fn season(month: u32) -> &'static str {
    ["WINTER", "SPRING", "SUMMER", "FALL"][((month.clamp(1, 12) - 1) / 3) as usize]
}

pub async fn trending(http: &reqwest::Client, season: &str, year: i32) -> Result<Vec<Anime>> {
    let body = serde_json::json!({ "query": TRENDING_QUERY, "variables": { "s": season, "y": year } });
    Ok(parse_search(&ask(http, body).await?)?.found)
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Aired {
    pub episode: u32,
    #[serde(rename = "airingAt")]
    pub at: i64,
    #[serde(rename = "mediaId")]
    pub media_id: i64,
}

fn parse_airing(json: &str) -> Result<(Vec<Aired>, bool)> {
    #[derive(Deserialize)]
    struct Response {
        data: Data,
    }
    #[derive(Deserialize)]
    struct Data {
        #[serde(rename = "Page")]
        page: Schedules,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Schedules {
        page_info: Info,
        airing_schedules: Vec<Aired>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Info {
        has_next_page: Option<bool>,
    }
    let page = serde_json::from_str::<Response>(json).context("agenda do AniList inválida")?.data.page;
    Ok((page.airing_schedules, page.page_info.has_next_page == Some(true)))
}

/// O que sai entre `from` (inclusive) e `to` (exclusive) dos animes `ids`, sem login.
pub async fn airing(http: &reqwest::Client, ids: &[i64], from: i64, to: i64) -> Result<Vec<Aired>> {
    let mut all = Vec::new();
    // shortcut: para em 500 lançamentos na semana, subir se uma lista passar disso
    for page in 1..=10 {
        if page > 1 {
            tokio::time::sleep(PAGE_GAP).await;
        }
        let body = serde_json::json!({ "query": AIRING_QUERY, "variables": { "ids": ids, "de": from - 1, "ate": to, "p": page } });
        let (found, more) = parse_airing(&ask(http, body).await?)?;
        all.extend(found);
        if !more {
            break;
        }
    }
    Ok(all)
}

#[derive(Deserialize)]
struct Mappings {
    episodes: HashMap<String, EpisodeInfo>,
}
#[derive(Deserialize)]
struct EpisodeInfo {
    title: Option<EpisodeTitle>,
    #[serde(rename = "seasonNumber")]
    season: Option<u32>,
    #[serde(rename = "episodeNumber")]
    episode: Option<u32>,
    #[serde(rename = "absoluteEpisodeNumber")]
    absolute: Option<u32>,
    #[serde(rename = "airDateUtc")]
    air_date: Option<String>,
    image: Option<String>,
}

/// Identidade de um episódio no TVDB: temporada, número na temporada e número absoluto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EpKey {
    pub season: u32,
    pub episode: u32,
    pub absolute: u32,
}
#[derive(Deserialize)]
struct EpisodeTitle {
    en: Option<String>,
}

pub fn parse_episode_titles(json: &str) -> Result<HashMap<u32, String>> {
    let m: Mappings = serde_json::from_str(json).context("resposta do ani.zip inválida")?;
    Ok(m.episodes
        .into_iter()
        .filter_map(|(n, e)| Some((n.parse().ok()?, e.title?.en?)))
        .collect())
}

pub fn parse_episode_keys(json: &str) -> Result<HashMap<u32, EpKey>> {
    let m: Mappings = serde_json::from_str(json).context("resposta do ani.zip inválida")?;
    Ok(m.episodes
        .into_iter()
        .filter_map(|(n, e)| Some((n.parse().ok()?, EpKey { season: e.season?, episode: e.episode?, absolute: e.absolute.unwrap_or(0) })))
        .collect())
}

pub fn parse_episode_dates(json: &str) -> Result<HashMap<u32, String>> {
    let m: Mappings = serde_json::from_str(json).context("resposta do ani.zip inválida")?;
    Ok(m.episodes
        .into_iter()
        .filter_map(|(n, e)| Some((n.parse().ok()?, e.air_date?)))
        .collect())
}

#[derive(Deserialize)]
struct Ids {
    mappings: Option<Sources>,
}
#[derive(Deserialize)]
struct Sources {
    mal_id: Option<i64>,
}

/// O id no MyAnimeList, que é o que o AniSkip usa.
pub fn parse_mal_id(json: &str) -> Option<i64> {
    serde_json::from_str::<Ids>(json).ok()?.mappings?.mal_id
}

pub fn parse_episode_images(json: &str) -> Result<HashMap<u32, String>> {
    let m: Mappings = serde_json::from_str(json).context("resposta do ani.zip inválida")?;
    Ok(m.episodes.into_iter().filter_map(|(n, e)| Some((n.parse().ok()?, e.image?))).collect())
}

/// O que o ani.zip sabe dos episódios de um anime.
#[derive(Default)]
pub struct EpisodeData {
    pub titles: HashMap<u32, String>,
    pub keys: HashMap<u32, EpKey>,
    /// `airDateUtc` como veio.
    pub dates: HashMap<u32, String>,
    pub images: HashMap<u32, String>,
    pub mal_id: Option<i64>,
}

impl EpisodeData {
    pub fn is_empty(&self) -> bool {
        self.titles.is_empty() && self.keys.is_empty() && self.images.is_empty()
    }
}

/// Anime recente pode existir no ani.zip sem a ligação com o AniList: aí vale o id do AniDB.
pub async fn episode_data(http: &reqwest::Client, anilist_id: i64, anidb: Option<u32>) -> EpisodeData {
    let data = mappings(http, &format!("anilist_id={anilist_id}")).await;
    let data = match (&data, anidb) {
        (Some(empty), Some(anidb)) if empty.is_empty() => mappings(http, &format!("anidb_id={anidb}")).await,
        _ => data,
    };
    data.unwrap_or_default()
}

/// Sem o ani.zip o app volta a decidir pelo título do release, e título, data e imagem são enfeite: qualquer erro vira mapa vazio.
/// `None` = sem resposta: tentar outro id só dobraria a espera.
async fn mappings(http: &reqwest::Client, id: &str) -> Option<EpisodeData> {
    let url = format!("https://api.ani.zip/mappings?{id}");
    let text = http.get(url).send().await.ok()?.text().await.ok()?;
    Some(EpisodeData {
        titles: parse_episode_titles(&text).unwrap_or_default(),
        keys: parse_episode_keys(&text).unwrap_or_default(),
        dates: parse_episode_dates(&text).unwrap_or_default(),
        images: parse_episode_images(&text).unwrap_or_default(),
        mal_id: parse_mal_id(&text),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_busca() {
        let r = parse_search(include_str!("../tests/fixtures/anilist_search.json")).unwrap().found;
        assert!(r.len() > 3);
        assert_eq!(r[0].title, "Example Show: English Title");
        assert_eq!(r[0].romaji, "Example Show");
        assert_eq!(r[0].english.as_deref(), Some(r[0].title.as_str()));
        assert_eq!(r[0].episodes, Some(28));
        assert!(r[0].cover.starts_with("https://"));
        // sem título em inglês cai no romaji
        assert_eq!(r[1].title, "Example Show 1");
        assert_eq!((r[1].romaji.as_str(), r[1].english.as_deref()), ("Example Show 1", None));
        assert_eq!(r[1].episodes, None);
    }

    #[test]
    fn parse_busca_com_episodio_no_ar() {
        let json = r#"{"data":{"Page":{"media":[{"id":1,"title":{"romaji":"A","english":null},"episodes":null,"nextAiringEpisode":{"episode":8,"airingAt":1798300800},"coverImage":{"large":"u"}}]}}}"#;
        let r = parse_search(json).unwrap().found;
        assert_eq!(r[0].next_airing, Some(Airing { episode: 8, airing_at: 1798300800 }));
        assert_eq!(r[0].aired(0, 0), 7);
    }

    #[test]
    fn busca_traz_parecidos_sem_adulto_nem_manga() {
        let json = r#"{"data":{"Page":{"media":[]},"rec":{"media":[{"id":7,"recommendations":{"nodes":[
            {"mediaRecommendation":{"id":1,"type":"ANIME","isAdult":false}},
            {"mediaRecommendation":{"id":2,"type":"MANGA","isAdult":false}},
            {"mediaRecommendation":{"id":3,"type":"ANIME","isAdult":true}},
            {"mediaRecommendation":null},null]}}]}}}"#;
        let r = parse_search(json).unwrap();
        assert_eq!((r.similar_to, r.similar.iter().map(|a| a.id).collect::<Vec<_>>()), (Some(7), vec![1]));
    }

    #[test]
    fn agenda_e_temporada() {
        let json = r#"{"data":{"Page":{"pageInfo":{"hasNextPage":true},"airingSchedules":[{"episode":3,"airingAt":100,"mediaId":9}]}}}"#;
        assert_eq!(parse_airing(json).unwrap(), (vec![Aired { episode: 3, at: 100, media_id: 9 }], true));
        assert!(parse_airing(r#"{"data":{"Page":null}}"#).is_err());
        assert_eq!([1, 3, 4, 9, 10, 12].map(season), ["WINTER", "WINTER", "SPRING", "SUMMER", "FALL", "FALL"]);
    }

    #[test]
    fn proximo_episodio_disponivel() {
        let a = Anime { episodes: Some(12), next_airing: Some(Airing { episode: 8, airing_at: 100 }), ..Default::default() };
        assert_eq!((a.aired(0, 99), a.aired(0, 100)), (7, 8));
        assert_eq!(Anime { upcoming: true, ..a.clone() }.aired(0, 200), 0);
        assert_eq!(Anime { next_airing: None, ..a.clone() }.aired(3, 0), 12);
        assert_eq!(Anime::default().aired(5, 0), 5);
        let json = r#"{"episodes":{"1":{"image":"u1"},"2":{"image":null},"3":{}}}"#;
        assert_eq!(parse_episode_images(json).unwrap(), HashMap::from([(1, "u1".to_string())]));
    }

    #[test]
    fn episodio_sem_data_nao_tira_a_dos_outros() {
        let json = r#"{"episodes":{
            "1":{"airDateUtc":"2016-04-04T13:30:00Z"},
            "2":{"title":{"en":"sem data"}},
            "3":{"airDateUtc":null},
            "4":{"airDateUtc":"2016-04-25T13:30:00Z"}}}"#;
        let d = parse_episode_dates(json).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[&1], "2016-04-04T13:30:00Z");
        assert_eq!(d[&4], "2016-04-25T13:30:00Z");
    }

    #[test]
    fn parse_titulos_do_anizip() {
        let t = parse_episode_titles(include_str!("../tests/fixtures/anizip_21.json")).unwrap();
        assert_eq!(t.len(), 3);
        assert!(!t[&1].is_empty());
    }

    #[test]
    fn mal_id_do_anizip() {
        assert_eq!(parse_mal_id(r#"{"episodes":{},"mappings":{"mal_id":42,"anidb_id":7}}"#), Some(42));
        assert_eq!(parse_mal_id(r#"{"episodes":{},"mappings":{}}"#), None);
        assert_eq!(parse_mal_id(r#"{"episodes":{}}"#), None);
    }

    #[test]
    fn parse_chaves_do_anizip() {
        let json = r#"{"episodes":{
            "1":{"seasonNumber":1,"episodeNumber":1,"absoluteEpisodeNumber":1},
            "2":{"seasonNumber":2,"episodeNumber":1,"absoluteEpisodeNumber":26},
            "3":{"seasonNumber":2,"episodeNumber":14,"absoluteEpisodeNumber":39},
            "x":{"seasonNumber":1,"episodeNumber":1},
            "4":{"title":{"en":"sem chave"}}}}"#;
        let k = parse_episode_keys(json).unwrap();
        assert_eq!(k.len(), 3);
        assert_eq!(k[&1], EpKey { season: 1, episode: 1, absolute: 1 });
        assert_eq!(k[&2], EpKey { season: 2, episode: 1, absolute: 26 });
        assert_eq!(k[&3], EpKey { season: 2, episode: 14, absolute: 39 });
        assert_eq!(parse_episode_keys(include_str!("../tests/fixtures/anizip_21.json")).unwrap().len(), 3);
    }
}
