//! Onde começam e terminam a abertura e o encerramento: capítulos do arquivo ou AniSkip.
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::Deserialize;

const OPENING: [&str; 3] = ["opening", "abertura", "op"];
const ENDING: [&str; 5] = ["ending", "encerramento", "ed", "credits", "creditos"];
// "Intro" costuma ser o prólogo antes da abertura, e "Outro" o que vem depois do encerramento
const INTRO: [&str; 1] = ["intro"];
const OUTRO: [&str; 1] = ["outro"];

#[derive(Debug, Default, PartialEq)]
pub struct Skips {
    pub opening: Option<(f64, f64)>,
    pub ending: Option<(f64, f64)>,
}

#[derive(Deserialize)]
struct Response {
    results: Vec<Found>,
}

#[derive(Deserialize)]
struct Found {
    interval: Interval,
    #[serde(rename = "skipType")]
    kind: String,
}

#[derive(Deserialize)]
struct Interval {
    #[serde(rename = "startTime")]
    start: f64,
    #[serde(rename = "endTime")]
    end: f64,
}

fn plausible(start: f64, end: f64) -> bool {
    start >= 0.0 && (20.0..=240.0).contains(&(end - start))
}

/// "OP", "Opening 2" e "op1" valem; "Operation" não.
fn named(title: &str, names: &[&str]) -> bool {
    let plain: String = title
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect();
    plain.split(|c: char| !c.is_alphanumeric()).any(|word| names.contains(&word.trim_end_matches(|c: char| c.is_ascii_digit())))
}

pub fn from_chapters(chapters: &[(f64, String)], duration: f64) -> Skips {
    let mut skips = Skips::default();
    let (mut intro, mut outro) = (None, None);
    for (i, (start, title)) in chapters.iter().enumerate() {
        let end = chapters.get(i + 1).map_or(duration, |next| next.0);
        if !plausible(*start, end) {
            continue;
        }
        if named(title, &OPENING) {
            skips.opening.get_or_insert((*start, end));
        } else if named(title, &ENDING) {
            skips.ending.get_or_insert((*start, end));
        } else if named(title, &INTRO) {
            intro.get_or_insert((*start, end));
        } else if named(title, &OUTRO) {
            outro.get_or_insert((*start, end));
        }
    }
    skips.opening = skips.opening.or(intro);
    skips.ending = skips.ending.or(outro);
    skips
}

fn parse(json: &str, duration: f64) -> Result<Skips> {
    let response: Response = serde_json::from_str(json).context("resposta do AniSkip inválida")?;
    let pick = |kinds: [&str; 2]| {
        kinds.iter().find_map(|kind| {
            response
                .results
                .iter()
                .filter(|f| f.kind == *kind)
                // o vídeo de quem enviou pode ser alguns segundos mais longo
                .map(|f| (f.interval.start, f.interval.end.min(duration)))
                .find(|&(start, end)| plausible(start, end))
        })
    };
    Ok(Skips { opening: pick(["op", "mixed-op"]), ending: pick(["ed", "mixed-ed"]) })
}

/// Episódio que o AniSkip não conhece volta vazio, sem erro.
pub async fn fetch(http: &reqwest::Client, mal_id: i64, episode: u32, duration: f64) -> Result<Skips> {
    let url = format!(
        "https://api.aniskip.com/v2/skip-times/{mal_id}/{episode}?types=op&types=ed&types=mixed-op&types=mixed-ed&episodeLength={duration}"
    );
    let response = http.get(url).timeout(Duration::from_secs(5)).send().await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Skips::default());
    }
    parse(&response.error_for_status()?.text().await?, duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapters(list: &[(f64, &str)]) -> Vec<(f64, String)> {
        list.iter().map(|&(t, n)| (t, n.to_string())).collect()
    }

    #[test]
    fn pelos_capitulos() {
        let c = chapters(&[(0.0, "Prólogo"), (60.0, "Opening 2"), (150.0, "Parte A"), (1300.0, "Créditos")]);
        assert_eq!(from_chapters(&c, 1420.0), Skips { opening: Some((60.0, 150.0)), ending: Some((1300.0, 1420.0)) });
        for name in ["OP", "op1", "Abertura", "Intro", "Opening Credits"] {
            assert_eq!(from_chapters(&chapters(&[(0.0, name)]), 90.0).opening, Some((0.0, 90.0)), "{name}");
        }
        for name in ["ED", "Ending", "Encerramento", "Outro"] {
            assert_eq!(from_chapters(&chapters(&[(0.0, name)]), 90.0).ending, Some((0.0, 90.0)), "{name}");
        }
        let c = chapters(&[(0.0, "Intro"), (60.0, "Opening"), (150.0, "Parte A")]);
        assert_eq!(from_chapters(&c, 1420.0).opening, Some((60.0, 150.0)));
        let c = chapters(&[(1200.0, "ED"), (1290.0, "Outro")]);
        assert_eq!(from_chapters(&c, 1420.0).ending, Some((1200.0, 1290.0)));
        for name in ["Operation", "Edge", "Parte 1"] {
            assert_eq!(from_chapters(&chapters(&[(0.0, name)]), 90.0), Skips::default(), "{name}");
        }
        // curto demais, longo demais e duração ainda desconhecida
        assert_eq!(from_chapters(&chapters(&[(0.0, "OP"), (19.0, "x")]), 90.0), Skips::default());
        assert_eq!(from_chapters(&chapters(&[(0.0, "OP")]), 241.0), Skips::default());
        assert_eq!(from_chapters(&chapters(&[(60.0, "ED")]), 0.0), Skips::default());
    }

    fn result(kind: &str, start: f64, end: f64) -> String {
        format!(r#"{{"interval":{{"startTime":{start},"endTime":{end}}},"skipType":"{kind}","skipId":"x","episodeLength":1000}}"#)
    }

    #[test]
    fn resposta_do_aniskip() {
        let json = |list: &[String]| format!(r#"{{"found":true,"results":[{}]}}"#, list.join(","));
        let both = json(&[result("mixed-op", 10.0, 100.0), result("op", 20.0, 110.0), result("mixed-ed", 900.0, 1009.0)]);
        assert_eq!(parse(&both, 1000.0).unwrap(), Skips { opening: Some((20.0, 110.0)), ending: Some((900.0, 1000.0)) });
        let bad = json(&[result("op", 0.0, 10.0), result("mixed-op", 0.0, 300.0), result("ed", 990.0, 1040.0)]);
        assert_eq!(parse(&bad, 1000.0).unwrap(), Skips::default());
        assert!(parse("<html>", 1000.0).is_err());
    }
}
