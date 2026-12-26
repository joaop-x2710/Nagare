//! Login no AniList: URL de autorização, token e a consulta de quem está conectado.
use serde::Deserialize;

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

pub struct Viewer {
    pub name: String,
}

pub enum AuthError {
    Invalid,
    Other(String),
}

#[derive(Deserialize)]
struct Response {
    data: Option<Data>,
    #[serde(default)]
    errors: Vec<ApiError>,
}
#[derive(Deserialize)]
struct Data {
    #[serde(rename = "Viewer")]
    viewer: Option<Name>,
}
#[derive(Deserialize)]
struct Name {
    name: String,
}
#[derive(Deserialize)]
struct ApiError {
    message: String,
}

fn parse_viewer(status: u16, body: &str) -> Result<Viewer, AuthError> {
    let response = serde_json::from_str::<Response>(body).ok();
    let invalid_token = response.as_ref().is_some_and(|r| r.errors.iter().any(|e| e.message == "Invalid token"));
    if status == 401 || (status == 400 && invalid_token) {
        return Err(AuthError::Invalid);
    }
    if status == 429 {
        return Err(AuthError::Other("O AniList está limitando os pedidos. Tente de novo em 1 minuto.".into()));
    }
    match response.and_then(|r| r.data?.viewer) {
        Some(v) if (200..300).contains(&status) => Ok(Viewer { name: v.name }),
        _ => Err(AuthError::Other(format!("O AniList não respondeu como esperado (HTTP {status})."))),
    }
}

pub async fn viewer(http: &reqwest::Client, token: &Token) -> Result<Viewer, AuthError> {
    let body = serde_json::json!({ "query": "query{Viewer{name}}" });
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
    let (status, text) = response
        .await
        .map_err(|_| AuthError::Other("Não consegui falar com o AniList. Confira a internet e tente de novo.".into()))?;
    parse_viewer(status, &text)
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
        let r = parse_viewer(200, r#"{"data":{"Viewer":{"name":"fulano"}}}"#);
        assert!(matches!(r, Ok(v) if v.name == "fulano"));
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
