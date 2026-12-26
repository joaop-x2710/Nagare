use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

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
    pub fn available(&self) -> u32 {
        match (self.next_airing, self.episodes) {
            (Some(n), _) => n.episode.saturating_sub(1),
            (None, _) if self.upcoming => 0,
            (None, e) => e.unwrap_or(0),
        }
    }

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

const SEARCH_QUERY: &str = concat!("query($q:String){Page(perPage:20){media(search:$q,type:ANIME){", media_fields!(), "}}}");

#[derive(Deserialize)]
struct SearchResponse {
    data: SearchData,
}
#[derive(Deserialize)]
struct SearchData {
    #[serde(rename = "Page")]
    page: Page,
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

pub fn parse_search(json: &str) -> Result<Vec<Anime>> {
    let r: SearchResponse = serde_json::from_str(json).context("resposta do AniList inválida")?;
    Ok(r.data.page.media.into_iter().map(Anime::from).collect())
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

pub async fn search_anime(http: &reqwest::Client, q: &str) -> Result<Vec<Anime>> {
    let body = serde_json::json!({ "query": SEARCH_QUERY, "variables": { "q": q } });
    let text = async { http.post("https://graphql.anilist.co").header("content-type", "application/json").body(body.to_string()).send().await?.error_for_status()?.text().await }
        .await
        .map_err(|e| anyhow::anyhow!("Não consegui falar com o AniList: {e}"))?;
    parse_search(&text).map_err(|e| anyhow::anyhow!("O AniList respondeu algo que não entendi: {e}"))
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
}

/// Sem o ani.zip o app volta a decidir pelo título do release, e título, data e imagem são enfeite: qualquer erro vira mapa vazio.
pub async fn episode_data(http: &reqwest::Client, anilist_id: i64) -> EpisodeData {
    let url = format!("https://api.ani.zip/mappings?anilist_id={anilist_id}");
    let text = async { http.get(url).send().await?.error_for_status()?.text().await }.await;
    let Ok(text) = text else { return EpisodeData::default() };
    EpisodeData {
        titles: parse_episode_titles(&text).unwrap_or_default(),
        keys: parse_episode_keys(&text).unwrap_or_default(),
        dates: parse_episode_dates(&text).unwrap_or_default(),
        images: parse_episode_images(&text).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_busca() {
        let r = parse_search(include_str!("../tests/fixtures/anilist_search.json")).unwrap();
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
        let r = parse_search(json).unwrap();
        assert_eq!(r[0].next_airing, Some(Airing { episode: 8, airing_at: 1798300800 }));
        assert_eq!(r[0].available(), 7);
    }

    #[test]
    fn available_cai_no_total_ou_zero() {
        let a = |episodes, next_airing| Anime { id: 1, episodes, next_airing, ..Default::default() };
        let ep8 = Some(Airing { episode: 8, airing_at: 0 });
        assert_eq!(a(Some(26), None).available(), 26);
        assert_eq!(a(Some(26), ep8).available(), 7);
        assert_eq!(a(None, None).available(), 0);
        assert_eq!(Anime { upcoming: true, ..a(Some(12), None) }.available(), 0);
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
