//! Login no AniList: URL de autorização, token, quem está conectado, a lista da pessoa e a escrita nela.
use std::collections::HashSet;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::meta::{Anime, Media};

const CLIENT_ID: u32 = 61612;

fn authorize_url_for(client_id: u32) -> String {
    format!("https://anilist.co/api/v2/oauth/authorize?client_id={client_id}&response_type=token")
}

pub fn authorize_url() -> String {
    authorize_url_for(CLIENT_ID)
}

// Sem Debug nem Display de propósito: o token não pode parar em log nem em mensagem.
pub struct Token(String);

impl Token {
    pub fn parse(raw: &str) -> Option<Token> {
        let t: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        (t.split('.').count() == 3 && t.split('.').all(part)).then_some(Token(t))
    }

    pub fn bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

#[derive(Deserialize)]
pub struct Viewer {
    pub id: i64,
    pub name: String,
    pub avatar: Option<Avatar>,
    pub statistics: Statistics,
}

#[derive(Deserialize)]
pub struct Avatar {
    pub medium: Option<String>,
}

#[derive(Deserialize)]
pub struct Statistics {
    pub anime: AnimeStats,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimeStats {
    pub count: u64,
    pub episodes_watched: u64,
    pub minutes_watched: u64,
    /// De 0 a 100.
    pub mean_score: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Current,
    Planning,
    Completed,
    Paused,
    Dropped,
    Repeating,
}

impl Status {
    pub const ALL: [Status; 6] = [Status::Current, Status::Planning, Status::Completed, Status::Paused, Status::Dropped, Status::Repeating];

    pub fn label(self) -> &'static str {
        match self {
            Status::Current => "Assistindo",
            Status::Planning => "Planejando",
            Status::Completed => "Completos",
            Status::Paused => "Pausados",
            Status::Dropped => "Abandonados",
            Status::Repeating => "Revendo",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct StartDate {
    pub year: Option<i32>,
    pub month: Option<u32>,
    pub day: Option<u32>,
}

/// O que a pessoa tem na lista para um anime.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListEntry {
    pub status: Status,
    pub progress: u32,
    /// De 0 a 10.
    pub score: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Status(Status),
    Progress { progress: u32, status: Status },
    /// `scoreRaw`, de 0 a 100; 0 tira a nota.
    Score(u8),
}

pub fn mark(current: Option<ListEntry>, episode: u32, total: Option<u32>) -> Change {
    let status = match current.map(|e| e.status) {
        Some(s @ (Status::Completed | Status::Repeating)) => s,
        _ if total == Some(episode) => Status::Completed,
        _ => Status::Current,
    };
    Change::Progress { progress: episode, status }
}

pub fn unmark(current: ListEntry) -> Change {
    let status = if current.status == Status::Completed { Status::Current } else { current.status };
    Change::Progress { progress: current.progress.saturating_sub(1), status }
}

/// Nota digitada (0 a 10, no máximo uma casa) como `scoreRaw`; vazio é 0.
pub fn parse_score(text: &str) -> Option<u8> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    let (int, tenth) = text.split_once([',', '.']).unwrap_or((text, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || !digits(tenth) || tenth.len() != 1 {
        return None;
    }
    let raw = int.parse::<u32>().ok()?.checked_mul(10)?.checked_add(tenth.parse().ok()?)?;
    u8::try_from(raw).ok().filter(|r| *r <= 100)
}

pub fn raw_score(score: Option<f64>) -> u8 {
    score.map_or(0, |s| (s * 10.0).round() as u8)
}

pub struct Entry {
    pub anime: Anime,
    pub list: ListEntry,
    /// Só de anime que ainda não estreou.
    pub premiere: Option<StartDate>,
}

pub enum AuthError {
    Invalid,
    Other(String),
}

#[derive(Deserialize)]
struct Response<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<ApiError>,
}
#[derive(Deserialize)]
struct ApiError {
    message: String,
}
#[derive(Deserialize)]
struct ViewerData {
    #[serde(rename = "Viewer")]
    viewer: Option<Viewer>,
}
#[derive(Deserialize)]
struct ListData {
    #[serde(rename = "MediaListCollection")]
    collection: Option<Collection>,
}
#[derive(Deserialize)]
struct Collection {
    lists: Vec<List>,
}
#[derive(Deserialize)]
struct List {
    entries: Vec<RawEntry>,
}
#[derive(Deserialize)]
struct RawEntry {
    #[serde(flatten)]
    list: RawListEntry,
    media: Option<ListMedia>,
}
#[derive(Deserialize)]
struct RawListEntry {
    status: Option<Status>,
    progress: Option<u32>,
    score: Option<f64>,
}

impl RawListEntry {
    fn entry(self) -> Option<ListEntry> {
        Some(ListEntry { status: self.status?, progress: self.progress.unwrap_or(0), score: self.score.filter(|s| *s > 0.0) })
    }
}

#[derive(Deserialize)]
struct EntryData {
    #[serde(rename = "Media")]
    media: Option<EntryMedia>,
}
#[derive(Deserialize)]
struct EntryMedia {
    #[serde(rename = "mediaListEntry")]
    entry: Option<RawListEntry>,
}
#[derive(Deserialize)]
struct SaveData {
    #[serde(rename = "SaveMediaListEntry")]
    saved: Option<RawListEntry>,
}
#[derive(Deserialize)]
struct ListMedia {
    #[serde(rename = "startDate")]
    start_date: Option<StartDate>,
    #[serde(flatten)]
    media: Media,
}

fn unexpected(status: u16) -> AuthError {
    AuthError::Other(format!("O AniList não respondeu como esperado (HTTP {status})."))
}

fn parse_data<T: DeserializeOwned>(status: u16, body: &str) -> Result<T, AuthError> {
    let response = serde_json::from_str::<Response<T>>(body).ok();
    let invalid_token = response.as_ref().is_some_and(|r| r.errors.iter().any(|e| e.message == "Invalid token"));
    if status == 401 || (status == 400 && invalid_token) {
        return Err(AuthError::Invalid);
    }
    if status == 429 {
        return Err(AuthError::Other("O AniList está limitando os pedidos. Tente de novo em 1 minuto.".into()));
    }
    match response.and_then(|r| r.data) {
        Some(data) if (200..300).contains(&status) => Ok(data),
        _ => Err(unexpected(status)),
    }
}

fn parse_viewer(status: u16, body: &str) -> Result<Viewer, AuthError> {
    parse_data::<ViewerData>(status, body)?.viewer.ok_or_else(|| unexpected(status))
}

/// O mesmo anime pode vir em mais de uma lista (as personalizadas): vale a primeira entrada.
fn parse_list(status: u16, body: &str) -> Result<Vec<Entry>, AuthError> {
    let collection = parse_data::<ListData>(status, body)?.collection.ok_or_else(|| unexpected(status))?;
    let mut seen = HashSet::new();
    Ok(collection
        .lists
        .into_iter()
        .flat_map(|l| l.entries)
        .filter_map(|e| {
            let (list, m) = (e.list.entry()?, e.media?);
            let anime = Anime::from(m.media);
            let premiere = m.start_date.filter(|_| anime.upcoming);
            Some(Entry { anime, list, premiere })
        })
        .filter(|e| seen.insert(e.anime.id))
        .collect())
}

fn parse_entry(status: u16, body: &str) -> Result<Option<ListEntry>, AuthError> {
    let media = parse_data::<EntryData>(status, body)?.media.ok_or_else(|| unexpected(status))?;
    // Entrada sem status não vira "fora da lista": marcar por cima apagaria o progresso dela.
    media.entry.map(|e| e.entry().ok_or_else(|| unexpected(status))).transpose()
}

fn parse_saved(status: u16, body: &str) -> Result<ListEntry, AuthError> {
    parse_data::<SaveData>(status, body)?.saved.and_then(RawListEntry::entry).ok_or_else(|| unexpected(status))
}

fn save_request(media_id: i64, change: Change) -> serde_json::Value {
    let (declared, args, mut variables) = match change {
        Change::Status(status) => ("$status:MediaListStatus", "status:$status", serde_json::json!({ "status": status })),
        Change::Progress { progress, status } => (
            "$progress:Int,$status:MediaListStatus",
            "progress:$progress,status:$status",
            serde_json::json!({ "progress": progress, "status": status }),
        ),
        Change::Score(score) => ("$score:Int", "scoreRaw:$score", serde_json::json!({ "score": score })),
    };
    variables["id"] = media_id.into();
    let query = format!("mutation($id:Int,{declared}){{SaveMediaListEntry(mediaId:$id,{args}){{status progress score(format:POINT_10_DECIMAL)}}}}");
    serde_json::json!({ "query": query, "variables": variables })
}

async fn post(http: &reqwest::Client, token: &Token, body: serde_json::Value) -> Result<(u16, String), AuthError> {
    let response = async {
        let r = http
            .post("https://graphql.anilist.co")
            .header("content-type", "application/json")
            .bearer_auth(&token.0)
            .body(body.to_string())
            .send()
            .await?;
        let status = r.status().as_u16();
        Ok::<_, reqwest::Error>((status, r.text().await?))
    };
    response.await.map_err(|_| AuthError::Other("Não consegui falar com o AniList. Confira a internet e tente de novo.".into()))
}

const VIEWER_QUERY: &str = "query{Viewer{id name avatar{medium} statistics{anime{count episodesWatched minutesWatched meanScore}}}}";

const LIST_QUERY: &str = "query($id:Int){MediaListCollection(userId:$id,type:ANIME,sort:UPDATED_TIME_DESC){lists{entries{status progress score(format:POINT_10_DECIMAL) media{id title{romaji english} episodes status startDate{year month day} nextAiringEpisode{episode airingAt} coverImage{medium}}}}}}";

const ENTRY_QUERY: &str = "query($id:Int){Media(id:$id,type:ANIME){mediaListEntry{status progress score(format:POINT_10_DECIMAL)}}}";

pub async fn entry(http: &reqwest::Client, token: &Token, media_id: i64) -> Result<Option<ListEntry>, AuthError> {
    let (status, text) = post(http, token, serde_json::json!({ "query": ENTRY_QUERY, "variables": { "id": media_id } })).await?;
    parse_entry(status, &text)
}

/// Escreve na conta da pessoa: só a partir de um clique dela. `before` é a entrada que ela tinha na tela.
pub async fn save(http: &reqwest::Client, token: &Token, media_id: i64, before: Option<ListEntry>, change: Change) -> Result<ListEntry, AuthError> {
    // Mudou em outro lugar com a tela aberta: gravar por cima perderia o progresso de lá.
    if entry(http, token, media_id).await? != before {
        return Err(AuthError::Other("Este anime mudou na sua lista do AniList. Confira e clique de novo.".into()));
    }
    let (status, text) = post(http, token, save_request(media_id, change)).await?;
    parse_saved(status, &text)
}

pub async fn viewer(http: &reqwest::Client, token: &Token) -> Result<Viewer, AuthError> {
    let (status, text) = post(http, token, serde_json::json!({ "query": VIEWER_QUERY })).await?;
    parse_viewer(status, &text)
}

pub async fn list(http: &reqwest::Client, token: &Token, user_id: i64) -> Result<Vec<Entry>, AuthError> {
    let (status, text) = post(http, token, serde_json::json!({ "query": LIST_QUERY, "variables": { "id": user_id } })).await?;
    parse_list(status, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_de_autorizacao() {
        assert_eq!(authorize_url_for(123), "https://anilist.co/api/v2/oauth/authorize?client_id=123&response_type=token");
    }

    #[test]
    fn token_limpa_espacos() {
        let t = Token::parse("  eyJ0eXAi.eyJz\r\ndWIi.ab_c-9 \n").unwrap();
        assert_eq!(t.bytes(), b"eyJ0eXAi.eyJzdWIi.ab_c-9");
    }

    #[test]
    fn token_recusa_o_que_nao_e_jwt() {
        for raw in ["", "  \n", "a.b", "a.b.c.d", "a..c", ".b.c", "a.b.", "a.b.c!", "a.b.ç", "a.b=.c"] {
            assert!(Token::parse(raw).is_none(), "aceitou {raw:?}");
        }
    }

    #[test]
    fn resposta_ok_devolve_o_nome() {
        let body = r#"{"data":{"Viewer":{"id":7,"name":"fulano","avatar":{"medium":"u"},"statistics":{"anime":{"count":3,"episodesWatched":40,"minutesWatched":900,"meanScore":73.37}}}}}"#;
        let Ok(v) = parse_viewer(200, body) else { panic!("recusou") };
        assert_eq!((v.id, v.name.as_str()), (7, "fulano"));
        assert_eq!(v.avatar.and_then(|a| a.medium).as_deref(), Some("u"));
        let s = v.statistics.anime;
        assert_eq!((s.count, s.episodes_watched, s.minutes_watched, s.mean_score), (3, 40, 900, 73.37));
    }

    fn list_item(id: i64, status: &str) -> String {
        format!(r#"{{"status":{status},"progress":2,"score":0,"media":{{"id":{id},"title":{{"romaji":"A{id}","english":null}},"episodes":12,"status":"RELEASING","startDate":{{"year":2026,"month":1,"day":1}},"nextAiringEpisode":null,"coverImage":{{"medium":"u{id}"}}}}}}"#)
    }

    fn collection(lists: &[(&str, &str, Vec<String>)]) -> String {
        let lists: Vec<String> = lists
            .iter()
            .map(|(name, status, entries)| format!(r#"{{"name":"{name}","status":{status},"entries":[{}]}}"#, entries.join(",")))
            .collect();
        format!(r#"{{"data":{{"MediaListCollection":{{"lists":[{}]}}}}}}"#, lists.join(","))
    }

    fn entries(body: &str) -> Vec<Entry> {
        let Ok(list) = parse_list(200, body) else { panic!("recusou") };
        list
    }

    #[test]
    fn anime_repetido_em_lista_personalizada_sai_uma_vez() {
        let body = collection(&[
            ("Watching", r#""CURRENT""#, vec![list_item(1, r#""CURRENT""#)]),
            ("Favoritos", "null", vec![list_item(1, r#""CURRENT""#), list_item(2, r#""PAUSED""#)]),
        ]);
        let ids: Vec<i64> = entries(&body).iter().map(|e| e.anime.id).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[test]
    fn status_vem_da_entrada_e_nao_da_lista() {
        let body = collection(&[("Completed TV", r#""COMPLETED""#, vec![list_item(1, r#""CURRENT""#), list_item(2, r#""REPEATING""#)])]);
        let status: Vec<Status> = entries(&body).iter().map(|e| e.list.status).collect();
        assert_eq!(status, [Status::Current, Status::Repeating]);
    }

    #[test]
    fn entrada_sem_midia_ou_status_e_pulada() {
        let no_media = r#"{"status":"CURRENT","progress":1,"score":5,"media":null}"#.to_string();
        let body = collection(&[("x", "null", vec![no_media, list_item(1, "null"), list_item(2, r#""DROPPED""#)])]);
        let list = entries(&body);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].anime.id, list[0].list.status, list[0].list.progress), (2, Status::Dropped, 2));
        assert_eq!((list[0].anime.cover.as_str(), list[0].anime.episodes), ("u2", Some(12)));
        assert_eq!((list[0].list.score, list[0].premiere), (None, None));
    }

    #[test]
    fn proximo_episodio_e_estreia_parcial_chegam() {
        let body = r#"{"data":{"MediaListCollection":{"lists":[{"entries":[
            {"status":"PLANNING","progress":0,"score":8.5,"media":{"id":1,"title":{"romaji":"A","english":"B"},"episodes":null,"status":"NOT_YET_RELEASED","startDate":{"year":2027,"month":1,"day":null},"nextAiringEpisode":{"episode":1,"airingAt":1798300800},"coverImage":{"medium":"u"}}}]}]}}}"#;
        let list = entries(body);
        assert_eq!(list[0].premiere, Some(StartDate { year: Some(2027), month: Some(1), day: None }));
        assert_eq!(list[0].anime.next_airing, Some(crate::meta::Airing { episode: 1, airing_at: 1798300800 }));
        assert_eq!((list[0].anime.title.as_str(), list[0].list.score), ("B", Some(8.5)));
        assert!(list[0].anime.upcoming);
    }

    #[test]
    fn falhas_no_pedido_da_lista() {
        let bad = r#"{"data":null,"errors":[{"message":"Invalid token","status":400}]}"#;
        assert!(matches!(parse_list(400, bad), Err(AuthError::Invalid)));
        assert!(matches!(parse_list(401, r#"{"data":{"MediaListCollection":null}}"#), Err(AuthError::Invalid)));
        for (status, body) in [(429, "{}"), (500, "<html></html>"), (200, r#"{"data":{"MediaListCollection":null}}"#)] {
            assert!(matches!(parse_list(status, body), Err(AuthError::Other(_))), "{status} {body}");
        }
    }

    fn have(status: Status, progress: u32) -> Option<ListEntry> {
        Some(ListEntry { status, progress, score: Some(8.0) })
    }

    #[test]
    fn cada_mudanca_manda_so_os_proprios_campos() {
        let cases = [
            (Change::Status(Status::Paused), "$id:Int,$status:MediaListStatus", "mediaId:$id,status:$status", serde_json::json!({ "id": 9, "status": "PAUSED" })),
            (
                Change::Progress { progress: 5, status: Status::Current },
                "$id:Int,$progress:Int,$status:MediaListStatus",
                "mediaId:$id,progress:$progress,status:$status",
                serde_json::json!({ "id": 9, "progress": 5, "status": "CURRENT" }),
            ),
            (Change::Score(87), "$id:Int,$score:Int", "mediaId:$id,scoreRaw:$score", serde_json::json!({ "id": 9, "score": 87 })),
            (Change::Score(0), "$id:Int,$score:Int", "mediaId:$id,scoreRaw:$score", serde_json::json!({ "id": 9, "score": 0 })),
        ];
        for (change, declared, args, variables) in cases {
            let request = save_request(9, change);
            assert_eq!(request["variables"], variables, "{change:?}");
            assert_eq!(
                request["query"],
                format!("mutation({declared}){{SaveMediaListEntry({args}){{status progress score(format:POINT_10_DECIMAL)}}}}"),
                "{change:?}"
            );
        }
    }

    #[test]
    fn marcar_segue_a_tabela() {
        let to = |progress, status| Change::Progress { progress, status };
        assert_eq!(mark(None, 5, Some(12)), to(5, Status::Current));
        assert_eq!(mark(None, 12, Some(12)), to(12, Status::Completed));
        assert_eq!(mark(None, 12, None), to(12, Status::Current));
        for status in [Status::Current, Status::Planning, Status::Paused, Status::Dropped] {
            assert_eq!(mark(have(status, 2), 5, Some(12)), to(5, Status::Current), "{status:?}");
            assert_eq!(mark(have(status, 2), 12, Some(12)), to(12, Status::Completed), "{status:?}");
            assert_eq!(mark(have(status, 2), 12, None), to(12, Status::Current), "{status:?}");
        }
        for status in [Status::Completed, Status::Repeating] {
            assert_eq!(mark(have(status, 2), 5, Some(12)), to(5, status), "{status:?}");
            assert_eq!(mark(have(status, 2), 12, Some(12)), to(12, status), "{status:?}");
        }
    }

    #[test]
    fn desmarcar_tira_exatamente_um() {
        let after = |status, progress| unmark(have(status, progress).unwrap());
        assert_eq!(after(Status::Completed, 12), Change::Progress { progress: 11, status: Status::Current });
        for status in [Status::Current, Status::Planning, Status::Paused, Status::Dropped, Status::Repeating] {
            assert_eq!(after(status, 5), Change::Progress { progress: 4, status }, "{status:?}");
        }
        assert_eq!(after(Status::Current, 0), Change::Progress { progress: 0, status: Status::Current });
    }

    #[test]
    fn nota_digitada() {
        for (text, raw) in [("8,5", 85), ("8.5", 85), (" 10 ", 100), ("10,0", 100), ("0", 0), ("", 0), ("8,7", 87), ("0,1", 1)] {
            assert_eq!(parse_score(text), Some(raw), "{text:?}");
        }
        for text in ["-1", "10,1", "11", "8,55", "8,", ",5", "+8", "8,5,1", "oito", "99999999999"] {
            assert_eq!(parse_score(text), None, "{text:?}");
        }
        for raw in 0..=100u8 {
            assert_eq!(raw_score((raw > 0).then(|| f64::from(raw) / 10.0)), raw);
        }
    }

    #[test]
    fn entrada_de_um_anime() {
        let ok = |body| parse_entry(200, body).ok();
        assert_eq!(ok(r#"{"data":{"Media":{"mediaListEntry":null}}}"#), Some(None));
        assert_eq!(
            ok(r#"{"data":{"Media":{"mediaListEntry":{"status":"PAUSED","progress":3,"score":7.5}}}}"#),
            Some(Some(ListEntry { status: Status::Paused, progress: 3, score: Some(7.5) }))
        );
        assert_eq!(ok(r#"{"data":{"Media":{"mediaListEntry":{"status":null,"progress":3,"score":0}}}}"#), None);
        let bad = r#"{"data":null,"errors":[{"message":"Invalid token","status":400}]}"#;
        assert!(matches!(parse_entry(400, bad), Err(AuthError::Invalid)));
        assert!(matches!(parse_entry(401, "{}"), Err(AuthError::Invalid)));
        for status in [404, 429, 500] {
            assert!(matches!(parse_entry(status, r#"{"data":{"Media":null}}"#), Err(AuthError::Other(_))), "{status}");
        }
    }

    #[test]
    fn resposta_de_salvar() {
        let body = r#"{"data":{"SaveMediaListEntry":{"status":"COMPLETED","progress":12,"score":0}}}"#;
        assert_eq!(parse_saved(200, body).ok(), Some(ListEntry { status: Status::Completed, progress: 12, score: None }));
        assert!(matches!(parse_saved(200, r#"{"data":{"SaveMediaListEntry":null}}"#), Err(AuthError::Other(_))));
    }

    #[test]
    fn token_recusado_vira_invalid() {
        let bad = r#"{"data":null,"errors":[{"message":"Invalid token","status":400}]}"#;
        assert!(matches!(parse_viewer(400, bad), Err(AuthError::Invalid)));
        let unauthorized = r#"{"errors":[{"message":"Unauthorized.","status":401,"locations":[{"line":1,"column":3}]}],"data":{"Viewer":null}}"#;
        assert!(matches!(parse_viewer(401, unauthorized), Err(AuthError::Invalid)));
    }

    #[test]
    fn falha_que_nao_e_do_token_vira_other() {
        for (status, body) in [
            (400, r#"{"data":null,"errors":[{"message":"Syntax Error","status":400}]}"#),
            (429, r#"{"data":null,"errors":[{"message":"Too Many Requests.","status":429}]}"#),
            (500, "<html>Internal Server Error</html>"),
            (200, r#"{"data":{"Viewer":"#),
        ] {
            let r = parse_viewer(status, body);
            assert!(matches!(r, Err(AuthError::Other(_))), "{status} {body}");
        }
    }
}
