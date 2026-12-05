use crate::{
    meta::EpKey,
    release::{self, Release},
};
use anyhow::{Context, Result};
use quick_xml::{Reader, events::Event};
use std::cmp::Reverse;

#[derive(Debug, Default)]
pub struct Item {
    pub title: String,
    pub torrent_url: String,
    pub info_hash: String,
    pub seeders: u32,
    pub downloads: u32,
    pub size: String,
    pub trusted: bool,
}

#[derive(Debug)]
pub struct Candidate {
    pub item: Item,
    pub release: Release,
}

#[derive(Debug)]
pub struct Picked {
    pub allowed: Vec<Candidate>,
    pub others: Vec<Candidate>,
    pub other_seasons: Vec<Candidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Exact,
    Pack,
    Unknown,
    Other,
}

pub fn parse_rss(xml: &str) -> Result<Vec<Item>> {
    let mut reader = Reader::from_str(xml);
    let mut items = Vec::new();
    let mut cur: Option<Item> = None;
    let mut text = String::new();
    loop {
        match reader.read_event().context("RSS inválido")? {
            Event::Start(e) => {
                text.clear();
                if e.name().as_ref() == "item" {
                    cur = Some(Item::default());
                }
            }
            Event::Text(t) => text.push_str(&t),
            Event::CData(t) => text.push_str(&t),
            Event::GeneralRef(r) => match r.resolve_char_ref()? {
                Some(c) => text.push(c),
                None => match &*r {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" => text.push('\''),
                    _ => {}
                },
            },
            Event::End(e) => {
                if e.name().as_ref() == "item" {
                    items.extend(cur.take());
                } else if let Some(it) = cur.as_mut() {
                    let v = std::mem::take(&mut text);
                    match e.name().as_ref() {
                        "title" => it.title = v,
                        "link" => it.torrent_url = v,
                        "nyaa:infoHash" => it.info_hash = v,
                        "nyaa:seeders" => it.seeders = v.trim().parse().unwrap_or(0),
                        "nyaa:downloads" => it.downloads = v.trim().parse().unwrap_or(0),
                        "nyaa:size" => it.size = v,
                        "nyaa:trusted" => it.trusted = v.trim() == "Yes",
                        _ => {}
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(items)
}

pub async fn search(http: &reqwest::Client, query: &str) -> Result<Vec<Item>> {
    search_at(http, "https://nyaa.si", query).await
}

async fn search_at(http: &reqwest::Client, base: &str, query: &str) -> Result<Vec<Item>> {
    let url = reqwest::Url::parse_with_params(base, [("page", "rss"), ("q", query), ("c", "1_2"), ("f", "0")])?;
    let xml = async { http.get(url).send().await?.error_for_status()?.text().await }
        .await
        .map_err(|e| anyhow::anyhow!("Não consegui falar com o Nyaa: {e}"))?;
    parse_rss(&xml).map_err(|e| anyhow::anyhow!("O Nyaa respondeu algo que não entendi: {e}"))
}

const HARMLESS: [&str; 10] = ["uncensored", "uncen", "dub", "dubbed", "bd", "bdrip", "remastered", "complete", "series", "tv"];

fn sibling(base: &str, ids: &[(String, u32)]) -> bool {
    let rt: Vec<&str> = base.split(' ').collect();
    ids.iter().any(|(b, _)| {
        let it: Vec<&str> = b.split(' ').collect();
        let (short, long) = if rt.len() < it.len() { (&rt, &it) } else { (&it, &rt) };
        long.starts_with(short) && !long[short.len()..].iter().all(|t| HARMLESS.contains(t) || t.bytes().all(|c| c.is_ascii_digit()))
    })
}

pub fn verdict(c: &Candidate, target: Option<EpKey>, ids: &[(String, u32)], episode: u32) -> Verdict {
    let r = &c.release;
    let same_key = ids.contains(&key(c));
    let Some(t) = target else {
        return match (same_key, r.episode, r.batch) {
            (false, ..) => Verdict::Other,
            (_, Some(e), _) if e == episode => Verdict::Exact,
            (_, None, true) => Verdict::Pack,
            _ => Verdict::Unknown,
        };
    };
    let claims: Vec<u32> = r.season.into_iter().chain(r.seasons.iter().copied()).chain(r.season_ep.map(|s| s.0)).collect();
    let outra_parte = matches!((r.part, t.episode), (Some(2), ..=13) | (Some(1), 14..));
    let release_base = release::season_split(&r.title).0;
    let base = ids.iter().any(|(b, _)| *b == release_base);
    let unmarked = claims.is_empty();
    if r.special || outra_parte || (!unmarked && !claims.contains(&t.season) && !same_key) || (unmarked && sibling(&release_base, ids)) {
        return Verdict::Other;
    }
    let in_range = r.batch_range.is_none_or(|(a, b)| (a..=b).contains(&episode));
    if r.season_ep == Some((t.season, t.episode))
        || (base && r.absolute == Some(t.absolute))
        || (unmarked && same_key && r.episode == Some(episode))
        || (claims.contains(&t.season) && r.season_ep.is_none() && r.episode == Some(episode))
    {
        Verdict::Exact
    } else if (r.batch || r.implicit_pack) && in_range && (claims.contains(&t.season) || (unmarked && base && t.season == 1)) {
        Verdict::Pack
    } else {
        Verdict::Unknown
    }
}

pub fn pick(items: Vec<Item>, episode: u32, allow: &[String], ids: &[(String, u32)], target: Option<EpKey>) -> Picked {
    let (mut allowed, mut others, mut other_seasons) = (Vec::new(), Vec::new(), Vec::new());
    for item in items {
        let release = release::parse(&item.title);
        let c = Candidate { item, release };
        let v = verdict(&c, target, ids, episode);
        let fora_da_faixa = c.release.batch_range.is_some_and(|(a, b)| episode < a || episode > b);
        let outro_ep = c.release.episode.is_some_and(|e| e != episode) && v != Verdict::Exact;
        if fora_da_faixa || outro_ep || (target.is_some() && v == Verdict::Unknown && c.release.season_ep.is_some()) {
            continue;
        }
        // Sem episódio no nome (parse errou, e não é batch) ou de outra temporada: nunca vai sozinho, fica pra escolha na mão.
        if v == Verdict::Other && target.is_some() {
            other_seasons.push(c);
        } else if matches!(v, Verdict::Exact | Verdict::Pack) && c.item.seeders > 0 && position(&c, allow).is_some() {
            allowed.push((v, c));
        } else {
            others.push((v, c));
        }
    }
    allowed.sort_by_key(|(v, c)| {
        let res = c.release.resolution;
        (*v, position(c, allow), !c.release.multi_sub, res != Some(1080), Reverse(res), Reverse(c.item.seeders))
    });
    others.sort_by_key(|(v, c)| {
        let res = c.release.resolution;
        (
            if target.is_none() && *v != Verdict::Other { Verdict::Exact } else { *v },
            c.item.seeders == 0,
            c.release.batch,
            !c.release.multi_sub,
            res != Some(1080),
            Reverse(res),
            Reverse(c.item.seeders),
        )
    });
    other_seasons.sort_by_key(|c| Reverse(c.item.seeders));
    Picked {
        allowed: allowed.into_iter().map(|(_, c)| c).collect(),
        others: others.into_iter().map(|(_, c)| c).collect(),
        other_seasons,
    }
}

pub fn autoplay_fallback(others: &[Candidate], target: Option<EpKey>, ids: &[(String, u32)], episode: u32) -> Option<usize> {
    others.iter().position(|c| {
        matches!(verdict(c, target, ids, episode), Verdict::Exact | Verdict::Pack) && c.item.seeders >= 5 && c.release.pt_br
    })
}

fn key(c: &Candidate) -> (String, u32) {
    let (base, season) = release::season_split(&c.release.title);
    (base, c.release.season.unwrap_or(season))
}

fn position(c: &Candidate, allow: &[String]) -> Option<usize> {
    let group = c.release.group.as_deref()?;
    allow.iter().position(|a| a.eq_ignore_ascii_case(group))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, seeders: u32) -> Item {
        Item { title: title.into(), seeders, ..Default::default() }
    }

    fn allow() -> Vec<String> {
        vec!["GroupB".into(), "GroupA".into()]
    }

    fn ids() -> Vec<(String, u32)> {
        vec![release::season_split("Show")]
    }

    fn titles(c: &[Candidate]) -> Vec<&str> {
        c.iter().map(|c| c.item.title.as_str()).collect()
    }

    #[test]
    fn parse_fixture() {
        let items = parse_rss(include_str!("../tests/fixtures/nyaa_sample.xml")).unwrap();
        assert_eq!(items.len(), 10);
        let first = &items[0];
        assert!(first.title.starts_with("[GroupA]"));
        assert_eq!(first.info_hash.len(), 40);
        assert!(first.info_hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(first.torrent_url.ends_with(".torrent"));
        assert!(first.seeders > 0 && first.downloads > 0);
        assert!(first.size.contains("iB"));
        assert!(first.trusted);
    }

    #[test]
    fn pick_respeita_lista() {
        let items = vec![
            item("[RandomGrp] Show - 05 (1080p)", 900),
            item("[GroupA] Show - 05 (1080p)", 50),
            item("[GroupB] Show - 05 [1080p]", 10),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert_eq!(titles(&p.allowed), ["[GroupB] Show - 05 [1080p]", "[GroupA] Show - 05 (1080p)"]);
        assert_eq!(titles(&p.others), ["[RandomGrp] Show - 05 (1080p)"]);
    }

    #[test]
    fn pick_ignora_maiusculas_do_grupo() {
        let p = pick(vec![item("[groupa] Show - 05 (1080p)", 5)], 5, &allow(), &ids(), None);
        assert_eq!(p.allowed.len(), 1);
    }

    #[test]
    fn pick_multisub_e_1080() {
        let items = vec![
            item("[GroupA] Show - 05 (1080p)", 500),
            item("[GroupA] Show - 05 (720p) (Multiple Subtitle)", 10),
            item("[GroupA] Show - 05 (720p)", 900),
            item("[GroupA] Show - 05 (1080p) (Multiple Subtitle)", 5),
            item("[GroupA] Show - 05 (1080p) (Multiple Subtitle) v2", 80),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert_eq!(
            titles(&p.allowed),
            [
                "[GroupA] Show - 05 (1080p) (Multiple Subtitle) v2",
                "[GroupA] Show - 05 (1080p) (Multiple Subtitle)",
                "[GroupA] Show - 05 (720p) (Multiple Subtitle)",
                "[GroupA] Show - 05 (1080p)",
                "[GroupA] Show - 05 (720p)",
            ]
        );
    }

    #[test]
    fn pick_descarta_outro_ep_e_batch_fora_da_faixa() {
        let items = vec![
            item("[GroupA] Show - 01-04 (1080p) [Batch]", 100),
            item("[GroupA] Show - 06 (1080p)", 100),
            item("[GroupA] Show - 05 (1080p)", 100),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert_eq!(titles(&p.allowed), ["[GroupA] Show - 05 (1080p)"]);
        assert!(p.others.is_empty());
    }

    #[test]
    fn pick_batch_vale_mas_vem_depois_do_episodio_unico() {
        let items = vec![
            item("[GroupA] Show - 01-12 (1080p) [Batch]", 900),
            item("[GroupA] Show - 05 (720p)", 5),
            item("[RandomGrp] Show (01-12) [BD 1080p]", 50),
            item("[GroupA] Show S2 (01-12) [Batch]", 50),
            item("[GroupA] Show Batch (1080p)", 0),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert_eq!(titles(&p.allowed), ["[GroupA] Show - 05 (720p)", "[GroupA] Show - 01-12 (1080p) [Batch]"]);
        assert_eq!(
            titles(&p.others),
            ["[RandomGrp] Show (01-12) [BD 1080p]", "[GroupA] Show Batch (1080p)", "[GroupA] Show S2 (01-12) [Batch]"]
        );
    }

    #[test]
    fn pick_sem_episodio_no_nome_vai_pra_escolha_na_mao() {
        let items = vec![
            item("[GroupA] Show 05 (1080p)", 100),
            item("[GroupA] Example Remake (2022) - 05 (1080p)", 50),
            item("[GroupA] Show - 06 (1080p)", 100),
        ];
        let p = pick(items, 5, &allow(), &[release::season_split("Show"), release::season_split("Example Remake")], None);
        assert_eq!(titles(&p.allowed), ["[GroupA] Example Remake (2022) - 05 (1080p)"]);
        assert_eq!(titles(&p.others), ["[GroupA] Show 05 (1080p)"]);
    }

    #[test]
    fn pick_sem_grupo_liberado_manda_tudo_pra_escolha() {
        let items = vec![item("[GroupA] Show - 05 (1080p)", 50), item("[GroupB] Show - 05 [1080p]", 40)];
        let p = pick(items, 5, &[], &ids(), None);
        assert!(p.allowed.is_empty());
        assert_eq!(p.others.len(), 2);
    }

    #[test]
    fn pick_sem_seeders() {
        let items = vec![item("[GroupA] Show - 05 (1080p)", 0)];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert!(p.allowed.is_empty());
        assert_eq!(p.others.len(), 1);
    }

    #[test]
    fn pick_separa_temporada() {
        let sample = vec![release::season_split("Sample Show")];
        let items = vec![
            item("[GroupA] Sample Show - 05 (1080p)", 10),
            item("[GroupA] Sample Show S2 - 05 (1080p)", 900),
        ];
        let p = pick(items, 5, &allow(), &sample, None);
        assert_eq!(titles(&p.allowed), ["[GroupA] Sample Show - 05 (1080p)"]);
        assert_eq!(titles(&p.others), ["[GroupA] Sample Show S2 - 05 (1080p)"]);
        let s2 = vec![release::season_split("Sample Show 2nd Season")];
        let items = vec![item("[GroupA] Sample Show - 05 (1080p)", 10)];
        let p = pick(items, 5, &allow(), &s2, None);
        assert!(p.allowed.is_empty());
        assert_eq!(p.others.len(), 1);
    }

    #[test]
    fn pick_usa_temporada_do_nome_inteiro() {
        let t = "[GroupC] Demo:Test kara Sample Story (Demo:Test - Sample Life)";
        let allow = vec!["GroupC".to_string()];
        let mk = || {
            vec![
                item(&format!("{t} (Season 04) [1080p][Multi-Subs] (Batch)"), 10),
                item(&format!("{t} - S04E01 [1080p][Multi-Subs] (Weekly)"), 10),
            ]
        };
        let s1 = vec![release::season_split("Demo:Test kara Sample Story")];
        let p = pick(mk(), 1, &allow, &s1, None);
        assert!(p.allowed.is_empty());
        assert_eq!(p.others.len(), 2);
        let s4 = vec![release::season_split("Demo:Test kara Sample Story 4th Season")];
        let p = pick(mk(), 1, &allow, &s4, None);
        assert_eq!(p.allowed.len(), 2);
    }

    #[test]
    fn pick_others_poe_a_temporada_certa_na_frente() {
        let items = vec![
            item("[GroupA] Show S2 - 05 (1080p)", 900),
            item("[GroupA] Show - 05 (1080p)", 0),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert_eq!(titles(&p.others), ["[GroupA] Show - 05 (1080p)", "[GroupA] Show S2 - 05 (1080p)"]);
    }

    #[test]
    fn pick_others_ordena_por_qualidade_e_seeders() {
        let items = vec![
            item("[RandomGrp] Show S2 - 05 (1080p)", 900),
            item("[RandomGrp] Show - 05 (1080p)", 0),
            item("[RandomGrp] Show - 05 (720p)", 10),
            item("[RandomGrp] Show - 05 [1080p]", 5),
            item("[RandomGrp] Show - 01-12 (1080p) [Batch]", 50),
            item("[RandomGrp] Show - 05 (720p) (Multiple Subtitle)", 1),
        ];
        let p = pick(items, 5, &allow(), &ids(), None);
        assert!(p.allowed.is_empty());
        assert_eq!(
            titles(&p.others),
            [
                "[RandomGrp] Show - 05 (720p) (Multiple Subtitle)",
                "[RandomGrp] Show - 05 [1080p]",
                "[RandomGrp] Show - 05 (720p)",
                "[RandomGrp] Show - 01-12 (1080p) [Batch]",
                "[RandomGrp] Show - 05 (1080p)",
                "[RandomGrp] Show S2 - 05 (1080p)",
            ]
        );
    }

    const BASE: &str = "Demo:Test kara Sample Story";
    const GROUPC_S4: &str = "[GroupC] Demo:Test kara Sample Story (Demo:Test - Sample Life) (Season 04) [1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs] (Batch)";
    const GROUPC_S4E1: &str = "[GroupC] Demo:Test kara Sample Story (Demo:Test - Sample Life) - S04E01 [1080p][HEVC x265 10bit][Multi-Subs] (Weekly)";
    const GROUPC_S2P1: &str = "[GroupC] Demo:Test Kara Sample Story (Season 2 Part 1) [1080p][HEVC x265 10bit][Multi-Subs] (Batch)";
    const GROUPC_S2P2: &str = "[GroupC] Demo:Test Kara Sample Story (Season 2 Part 2) [1080p][HEVC x265 10bit][Multi-Subs] (Batch)";
    const GROUPC_DC: &str = "[GroupC] Demo:Test Kara Sample Story - Remastered (Director's Cut) (Season 1) [1080p][HEVC x265 10bit][Multi-Subs]";
    const GROUPD: &str = "[GroupD] Demo:Test kara Sample Story (Season 01 + Season 02 + Director's Cut + OVAs/Movies)  [BD] [Dual Audio][1080p][HEVC 10bit x265][AAC][Eng Sub] [Batch] (Demo:TEST -Sample Life)";
    const GROUPE: &str = "[GroupE] Demo: TEST, Sample Life - S03E01 (CR WEB-DL 1080p x264 E-AC-3) [Dual-Audio, Multi-Sub] (Japanese, English Dubs) | Demo: Test Kara Sample Story Season 3";
    const GROUPF: &str = "[GroupF] Demo:Test kara Sample Story | Demo:TEST -Sample Life- [Season 1] (BD 1280x720) [MP4 Batch]";
    const GROUPB_S2P2: &str = "[GroupB] Demo:Test kara Sample Story 2nd Season Part 2 - 01 ~ 12 [1080p][Multiple Subtitles][Unofficial Batch]";
    const GROUPC_OVA: &str = "[GroupC] Demo:Test Kara Sample Story - OVA 01 (Sample Special) [1080p][HEVC x265 10bit][Multi-Subs]";

    fn demo(titles: &[&str]) -> Vec<Item> {
        titles.iter().map(|t| item(t, 10)).collect()
    }

    fn demo_ids(suffix: &str) -> Vec<(String, u32)> {
        vec![release::season_split(&format!("{BASE}{suffix}"))]
    }

    fn ep(season: u32, episode: u32, absolute: u32) -> Option<EpKey> {
        Some(EpKey { season, episode, absolute })
    }

    fn cand(title: &str) -> Candidate {
        Candidate { item: item(title, 10), release: release::parse(title) }
    }

    const TODOS: [&str; 10] = [GROUPC_S4, GROUPC_S4E1, GROUPC_S2P1, GROUPC_S2P2, GROUPC_DC, GROUPD, GROUPE, GROUPF, GROUPB_S2P2, GROUPC_OVA];

    #[test]
    fn demo_s1_toca_o_directors_cut() {
        let groupc = vec!["GroupC".to_string()];
        let p = pick(demo(&TODOS), 1, &groupc, &demo_ids(""), ep(1, 1, 1));
        assert_eq!(titles(&p.allowed), [GROUPC_DC]);
        assert_eq!(titles(&p.others), [GROUPD, GROUPF]);
        assert_eq!(p.other_seasons.len(), 7);
        for t in [GROUPE, GROUPC_S4, GROUPC_S4E1, GROUPC_S2P1, GROUPC_S2P2, GROUPB_S2P2, GROUPC_OVA] {
            assert!(titles(&p.other_seasons).contains(&t), "{t}");
        }
    }

    #[test]
    fn demo_s4_ep1_e_o_semanal_do_groupc() {
        let groupc = vec!["GroupC".to_string()];
        let p = pick(demo(&TODOS), 1, &groupc, &demo_ids(" 4th Season"), ep(4, 1, 74));
        assert_eq!(titles(&p.allowed), [GROUPC_S4E1, GROUPC_S4]);
        assert!(p.others.is_empty());
        assert!(titles(&p.other_seasons).contains(&GROUPC_DC));
    }

    #[test]
    fn demo_s2_parte_2_usa_o_alvo_do_anizip() {
        let grupos = vec!["GroupB".to_string(), "GroupC".to_string()];
        let s2p2 = "[GroupC] Demo:Test Kara Sample Story - S02E14 [1080p][Multi-Subs]";
        let s2e1 = "[GroupC] Demo:Test Kara Sample Story - S02E01 [1080p][Multi-Subs]";
        let mut items = demo(&TODOS);
        items.extend(demo(&[s2p2, s2e1]));
        let p = pick(items, 1, &grupos, &demo_ids(" 2nd Season"), ep(2, 14, 39));
        let allowed = titles(&p.allowed);
        assert_eq!(allowed[0], s2p2);
        assert!(allowed.contains(&GROUPB_S2P2) && !allowed.contains(&s2e1));
        assert!(![&p.others, &p.other_seasons].iter().any(|l| titles(l).contains(&s2e1)));
        assert!(titles(&p.other_seasons).contains(&GROUPE) && titles(&p.other_seasons).contains(&GROUPC_S4E1));
    }

    #[test]
    fn groupe_e_exato_so_para_a_temporada_3() {
        let ids = demo_ids("");
        assert_eq!(verdict(&cand(GROUPE), ep(1, 1, 1), &ids, 1), Verdict::Other);
        assert_eq!(verdict(&cand(GROUPE), ep(3, 1, 40), &demo_ids(" 3rd Season"), 1), Verdict::Exact);
        assert_eq!(verdict(&cand(GROUPC_OVA), ep(1, 1, 1), &ids, 1), Verdict::Other);
        assert_eq!(verdict(&cand(GROUPC_DC), ep(1, 1, 1), &ids, 1), Verdict::Pack);
        assert_eq!(verdict(&cand(GROUPD), ep(2, 1, 26), &demo_ids(" 2nd Season"), 1), Verdict::Pack);
        assert_eq!(verdict(&cand(GROUPD), ep(3, 1, 40), &demo_ids(" 3rd Season"), 1), Verdict::Other);
        assert_eq!(verdict(&cand(GROUPF), ep(1, 1, 1), &ids, 1), Verdict::Pack);
    }

    #[test]
    fn parte_fora_da_faixa_do_alvo_e_outra_temporada() {
        let ids = demo_ids(" 2nd Season");
        assert_eq!(verdict(&cand(GROUPC_S2P1), ep(2, 14, 39), &ids, 1), Verdict::Other);
        assert_eq!(verdict(&cand(GROUPC_S2P2), ep(2, 14, 39), &ids, 1), Verdict::Pack);
        assert_eq!(verdict(&cand(GROUPC_S2P2), ep(2, 1, 26), &ids, 1), Verdict::Other);
        assert_eq!(verdict(&cand(GROUPC_S2P1), ep(2, 1, 26), &ids, 1), Verdict::Pack);
    }

    #[test]
    fn fallback_so_toca_exato_ou_pacote_com_pt_br_e_seeders() {
        let com = |t: &str, seeders| Candidate { item: item(t, seeders), release: release::parse(t) };
        let ids = demo_ids("");
        let s1 = ep(1, 1, 1);
        let lista = [com(GROUPD, 142), com(GROUPC_DC, 54)];
        assert_eq!(autoplay_fallback(&lista, s1, &ids, 1), Some(1));
        assert_eq!(autoplay_fallback(&lista[..1], s1, &ids, 1), None);
        assert_eq!(autoplay_fallback(&[com(GROUPC_DC, 3)], s1, &ids, 1), None);
        assert_eq!(autoplay_fallback(&[com(GROUPC_DC, 5)], s1, &ids, 1), Some(0));
    }

    #[test]
    fn sem_temporada_o_alvo_vale_pelo_absoluto_e_pela_base() {
        let sample = vec![release::season_split("Sample Show")];
        let items = vec![
            item("[GroupA] Sample Show - 05 (1080p)", 10),
            item("[GroupA] Sample Show S2 - 05 (1080p)", 900),
            item("[GroupA] Sample Show - 06 (1080p)", 10),
            item("[GroupA] Outro Anime - 05 (1080p)", 10),
        ];
        let p = pick(items, 5, &allow(), &sample, ep(1, 5, 5));
        assert_eq!(titles(&p.allowed), ["[GroupA] Sample Show - 05 (1080p)"]);
        assert_eq!(titles(&p.others), ["[GroupA] Outro Anime - 05 (1080p)"]);
        assert_eq!(titles(&p.other_seasons), ["[GroupA] Sample Show S2 - 05 (1080p)"]);
    }

    const DXD_HERO: &str = "[HorribleSubs] High School DxD Hero - 01 [1080p].mkv";
    const DXD_BORN: &str = "[AE] High School DxD BorN - 01 [720p].mp4";
    const DXD_NEW: &str = "[Commie] High School DxD New - 01 [DAE9336F].mkv";
    const DXD_BORN_OTC: &str = "[OTC_ID] High_School_DxD_Born_01 [BB87ACD4].mkv";
    const DXD_S1: &str = "[Rizlim] High School DxD - 01v2 [BD 1280x720 H.264 FLAC] [393481F7].mkv";
    const DXD_PACK: &str = "[GroupD] High School DxD Complete Series [Uncensored] (Season 01 - 04 + OVAs + Specials)  [BD] [Dual Audio][1080p][HEVC 10bit x265][Eng Sub]";

    fn dxd_ids(title: &str) -> Vec<(String, u32)> {
        vec![release::season_split(title)]
    }

    #[test]
    fn subtitulo_de_sequela_nao_vira_o_s1() {
        let ids = dxd_ids("High School DxD");
        for t in [DXD_HERO, DXD_BORN, DXD_NEW, DXD_BORN_OTC] {
            assert_eq!(verdict(&cand(t), ep(1, 1, 1), &ids, 1), Verdict::Other, "{t}");
            assert_eq!(verdict(&cand(t), None, &ids, 1), Verdict::Other, "{t}");
        }
        assert_eq!(verdict(&cand(DXD_S1), ep(1, 1, 1), &ids, 1), Verdict::Exact);
        assert_eq!(verdict(&cand(DXD_PACK), ep(1, 1, 1), &ids, 1), Verdict::Pack);
        assert_eq!(verdict(&cand(DXD_PACK), ep(2, 1, 15), &dxd_ids("High School DxD NEW"), 1), Verdict::Pack);
        assert_eq!(verdict(&cand(DXD_PACK), ep(3, 1, 28), &dxd_ids("High School DxD BorN"), 1), Verdict::Pack);
        let items = [DXD_HERO, DXD_BORN, DXD_NEW, DXD_BORN_OTC, DXD_S1].iter().map(|t| item(t, 10)).collect();
        let p = pick(items, 1, &["Rizlim".to_string()], &ids, ep(1, 1, 1));
        assert_eq!(titles(&p.allowed), [DXD_S1]);
        assert_eq!(p.other_seasons.len(), 4);
    }

    #[test]
    fn entrada_hero_aceita_so_o_hero() {
        let ids = dxd_ids("High School DxD HERO");
        let hero = ep(0, 18, 41);
        assert_eq!(verdict(&cand(DXD_HERO), hero, &ids, 1), Verdict::Exact);
        assert_eq!(verdict(&cand(DXD_S1), hero, &ids, 1), Verdict::Other);
    }

    #[test]
    fn sample_s1_sem_marca_nao_e_exato_para_a_s2() {
        let s2 = vec![release::season_split("Sample Show 2nd Season")];
        let c = cand("[GroupA] Sample Show - 05 (1080p)");
        assert_ne!(verdict(&c, ep(2, 5, 33), &s2, 5), Verdict::Exact);
        assert_eq!(verdict(&c, ep(1, 5, 5), &[release::season_split("Sample Show")], 5), Verdict::Exact);
    }

    #[tokio::test]
    async fn search_erro_legivel() {
        let err = search_at(&reqwest::Client::new(), "http://127.0.0.1:9", "x").await.unwrap_err();
        assert!(err.to_string().contains("Nyaa"), "{err}");
    }
}
