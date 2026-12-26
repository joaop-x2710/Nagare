use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Anime {
    pub id: i64,
    /// Título pra mostrar: inglês, ou romaji se não houver.
    pub title: String,
    /// Os grupos de release nomeiam os arquivos em romaji: é ele que vai pra busca no Nyaa.
    pub romaji: String,
    pub english: Option<String>,
    pub cover: String,
    pub episodes: Option<u32>,
    pub next_airing: Option<Airing>,
    /// Ainda não estreou: o total de episódios é só o previsto.
    pub upcoming: bool,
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
}

const SEARCH_QUERY: &str = "query($q:String){Page(perPage:20){media(search:$q,type:ANIME){id title{romaji english} episodes status nextAiringEpisode{episode airingAt} coverImage{large}}}}";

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
#[derive(Deserialize)]
pub struct Media {
    id: i64,
    title: MediaTitle,
    episodes: Option<u32>,
    status: Option<String>,
    #[serde(rename = "nextAiringEpisode")]
    next_airing: Option<Airing>,
    #[serde(rename = "coverImage")]
    cover: Cover,
}
#[derive(Deserialize)]
struct MediaTitle {
    romaji: Option<String>,
    english: Option<String>,
}
#[derive(Deserialize)]
struct Cover {
    #[serde(alias = "medium")]
    large: Option<String>,
}

pub fn parse_search(json: &str) -> Result<Vec<Anime>> {
    let r: SearchResponse = serde_json::from_str(json).context("resposta do AniList inválida")?;
    Ok(r.data.page.media.into_iter().map(Anime::from).collect())
}

impl From<Media> for Anime {
    fn from(m: Media) -> Self {
        let romaji = m.title.romaji.unwrap_or_default();
        Anime {
            id: m.id,
            title: m.title.english.clone().unwrap_or_else(|| romaji.clone()),
            romaji,
            english: m.title.english,
            cover: m.cover.large.unwrap_or_default(),
            episodes: m.episodes,
            next_airing: m.next_airing,
            upcoming: m.status.as_deref() == Some("NOT_YET_RELEASED"),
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

/// O que o ani.zip sabe dos episódios de um anime.
#[derive(Default)]
pub struct EpisodeData {
    pub titles: HashMap<u32, String>,
    pub keys: HashMap<u32, EpKey>,
    /// `airDateUtc` como veio.
    pub dates: HashMap<u32, String>,
}

/// Sem o ani.zip o app volta a decidir pelo título do release, e título e data são enfeite: qualquer erro vira mapa vazio.
pub async fn episode_data(http: &reqwest::Client, anilist_id: i64) -> EpisodeData {
    let url = format!("https://api.ani.zip/mappings?anilist_id={anilist_id}");
    let text = async { http.get(url).send().await?.error_for_status()?.text().await }.await;
    let Ok(text) = text else { return EpisodeData::default() };
    EpisodeData {
        titles: parse_episode_titles(&text).unwrap_or_default(),
        keys: parse_episode_keys(&text).unwrap_or_default(),
        dates: parse_episode_dates(&text).unwrap_or_default(),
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
        let a = |episodes, next_airing| Anime {
            id: 1,
            title: "x".into(),
            romaji: "x".into(),
            english: None,
            cover: String::new(),
            episodes,
            next_airing,
            upcoming: false,
        };
        let ep8 = Some(Airing { episode: 8, airing_at: 0 });
        assert_eq!(a(Some(26), None).available(), 26);
        assert_eq!(a(Some(26), ep8).available(), 7);
        assert_eq!(a(None, None).available(), 0);
        assert_eq!(Anime { upcoming: true, ..a(Some(12), None) }.available(), 0);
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
