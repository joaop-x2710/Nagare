use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug)]
pub struct Release {
    pub group: Option<String>,
    pub title: String,
    pub episode: Option<u32>,
    pub season: Option<u32>,
    pub seasons: Vec<u32>,
    pub season_ep: Option<(u32, u32)>,
    pub absolute: Option<u32>,
    pub special: bool,
    pub implicit_pack: bool,
    pub batch: bool,
    pub batch_range: Option<(u32, u32)>,
    pub resolution: Option<u16>,
    pub multi_sub: bool,
    pub pt_br: bool,
    pub part: Option<u32>,
}

static GROUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[([^\]]+)\]").unwrap());
static SXXEYY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bS\d{1,2}E(\d{1,4})(?:v\d+)?\b").unwrap());
static SEASON_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bS(\d{1,2})E(\d{1,4})").unwrap());
static SEASON_RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bS(\d{1,2})\s*-\s*S(\d{1,2})\b").unwrap());
static SEASONS_RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bSeasons?\s*(\d{1,2})\s*[-~]\s*(?:Seasons?\s*)?(\d{1,2})\b").unwrap());
static SPECIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:ovas?|oads?|specials?|movies?|recap|ncop|nced)\b").unwrap());
static SEASON_ANY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bS(\d{1,2})(?:E\d|\b)|\bSeason\s*(\d+)\b|\b(\d+)(?:st|nd|rd|th)\s*Season\b").unwrap());
// Sem lookahead no crate regex: o fim exige espaço, fim do texto ou extensão, então "05.5" não casa
static DASH_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s-\s(\d{1,4})(?:v\d+)?(?:\s|\.(?:mkv|mp4|avi)$|$)").unwrap());
static BATCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b\d{1,4}-\d{1,4}\b|\bbatch\b|\bS\d{1,2}E\d{1,4}-E?\d{1,4}\b|\d{1,4}\s*~\s*\d{1,4}|\s-\s\d{1,4}\s-\s\d{1,4}\b|\d{1,4}\+\d{1,4}").unwrap());
static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bS\d{1,2}E(\d{1,4})\s*-\s*E?(\d{1,4})\b|\b(\d{1,4})\s*[-~]\s*(\d{1,4})\b").unwrap());
static FILE_EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.(?:mkv|mp4)$").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());
static NOT_EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:\d{3,4}p|\d{3,4}x\d{3,4}|[xh]\.?26[45]|hevc|avc|aac|flac|ac3|opus|av1|\d+\s*bit|\d\.\d)\b").unwrap());
// Ano entre parênteses logo depois do título (remakes): "Example Remake (2022) - 05"
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\((?:19|20)\d{2}\)").unwrap());
static RESOLUTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(\d{3,4})p\b").unwrap());
static SEASON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s(?:s0*(\d+)|(\d+)(?:st|nd|rd|th) season|season (\d+))$").unwrap());
static MULTI_SUB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)multi(ple)?[ -]?sub|por-br|pt-br").unwrap());
static PT_BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)pt-?br|\bpor\b|portugu").unwrap());
static EP_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+(?:-\s*)?\d{1,4}(?:v\d+)?$").unwrap());
const EXTRA_DIRS: [&str; 10] = ["nc", "ncop", "nced", "special", "specials", "ova", "ovas", "oad", "oads", "extras"];
static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bPart\s*(\d+)\b").unwrap());

pub fn season_split(title: &str) -> (String, u32) {
    let norm: String = YEAR
        .replace(title, "")
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    match SEASON.captures(&norm) {
        Some(c) => {
            let n = (1..=3).find_map(|i| c.get(i)).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
            (norm[..c.get(0).unwrap().start()].to_string(), n)
        }
        None => (norm, 1),
    }
}

pub fn parse(name: &str) -> Release {
    let (group, rest) = match GROUP.captures(name) {
        Some(c) => (Some(c[1].to_string()), &name[c[0].len()..]),
        None => (None, name),
    };
    // Título e episódio ficam antes do primeiro "(" ou "[" (o ano entre parênteses não conta)
    let rest = YEAR.replace(rest, "");
    let body = rest.find(['(', '[']).map_or(&*rest, |i| &rest[..i]);
    let (title, episode) = match SXXEYY.captures(body).or_else(|| DASH_EP.captures(body)) {
        Some(c) => (&body[..c.get(0).unwrap().start()], c[1].parse().ok()),
        None => (body, None),
    };
    let episode = episode.or_else(|| SXXEYY.captures(name).and_then(|c| c[1].parse().ok()));
    let season = SEASON_ANY.captures(name).and_then(|c| (1..=3).find_map(|i| c.get(i)).and_then(|m| m.as_str().parse().ok()));
    let batch = BATCH.is_match(name);
    let title = if batch { BATCH.find(title).map_or(title, |m| &title[..m.start()]) } else { title };
    let title = title.split_once(" | ").map_or(title, |(base, _)| base);
    let mut seasons: Vec<u32> = SEASON_ANY
        .captures_iter(name)
        .filter_map(|c| (1..=3).find_map(|i| c.get(i)).and_then(|m| m.as_str().parse().ok()))
        .collect();
    for c in SEASON_RANGE.captures_iter(name).chain(SEASONS_RANGE.captures_iter(name).filter(|_| episode.is_none())) {
        if let (Ok(a), Ok(b)) = (c[1].parse::<u32>(), c[2].parse::<u32>()) {
            seasons.extend(a..=b);
        }
    }
    seasons.sort();
    seasons.dedup();
    let season_ep = SEASON_EP.captures(name).filter(|_| !batch).and_then(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?)));
    let episode = episode.filter(|_| !batch);
    let special = SPECIAL.is_match(name) && !batch && seasons.len() < 2;
    let implicit_pack = episode.is_none() && !batch && !seasons.is_empty() && season_ep.is_none() && !special;
    let batch_range = RANGE
        .captures_iter(name)
        .filter(|_| batch)
        .filter_map(|c| {
            let n = |i, j| c.get(i).or(c.get(j)).and_then(|m| m.as_str().parse::<u32>().ok());
            n(1, 3).zip(n(2, 4)).filter(|(a, b)| a <= b)
        })
        .next();
    let multi_sub = MULTI_SUB.is_match(name);
    Release {
        group,
        title: title.replace('_', " ").trim_end_matches([' ', '-', '(', '~']).trim().to_string(),
        episode,
        season,
        absolute: episode.filter(|e| season_ep.is_none() && (*e >= 100 || seasons.is_empty())),
        seasons,
        season_ep,
        special,
        implicit_pack,
        batch,
        batch_range,
        resolution: RESOLUTION.captures(name).and_then(|c| c[1].parse().ok()),
        multi_sub,
        pt_br: multi_sub || PT_BR.is_match(name),
        part: PART.captures(name).and_then(|c| c[1].parse().ok()),
    }
}

/// Episódio pelo nome de um arquivo dentro do torrent (o `parse` zera o episódio quando o release é batch).
pub fn episode_of_file(name: &str) -> Option<u32> {
    let name = FILE_EXT.replace(name, "");
    let name = BRACKETS.replace_all(&name, " ").replace('_', " ");
    let name = NOT_EPISODE.replace_all(&name, " ");
    if let Some(c) = SXXEYY.captures(&name) {
        return c[1].parse().ok();
    }
    let tokens: Vec<&str> = name.split_whitespace().collect();
    let num = |t: &str| {
        let digits = t.split_once('v').map_or(t, |(n, v)| if v.chars().all(|c| c.is_ascii_digit()) { n } else { "" });
        (digits.len() <= 4 && !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then(|| digits.parse::<u32>().ok()).flatten()
    };
    let nums: Vec<(usize, u32)> = tokens.iter().enumerate().filter_map(|(i, t)| Some((i, num(t)?))).collect();
    match nums[..] {
        [(_, n)] => Some(n),
        _ => match nums.iter().filter(|(i, _)| *i > 0 && tokens[i - 1] == "-").collect::<Vec<_>>()[..] {
            [(_, n)] => Some(*n),
            _ => None,
        },
    }
}

/// Temporada do arquivo pelo caminho: o nome primeiro, depois as pastas de dentro pra fora.
/// Um trecho que cita várias temporadas (pasta do pacote) não decide nada.
pub fn season_of_file(path: &str) -> Option<u32> {
    for part in path.rsplit('/') {
        let mut found: Vec<u32> = SEASON_ANY
            .captures_iter(part)
            .filter_map(|c| (1..=3).find_map(|i| c.get(i)).and_then(|m| m.as_str().parse().ok()))
            .collect();
        found.dedup();
        match found[..] {
            [] => {}
            [n] => return Some(n),
            _ => return None,
        }
    }
    None
}

/// Alguma pasta (fora o nome do arquivo) é de extras: NC, Specials, OVA.
pub fn extra_folder(path: &str) -> bool {
    let mut parts = path.rsplit('/');
    parts.next();
    parts.any(|p| p.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|t| EXTRA_DIRS.contains(&t)))
}

/// Algum componente do caminho (pasta ou arquivo, sem grupo, extensão e número do episódio) tem como base uma das `ids`.
pub fn path_is_entry(path: &str, ids: &[(String, u32)]) -> bool {
    let n = path.split('/').count();
    path.split('/').enumerate().any(|(i, part)| {
        let part = FILE_EXT.replace(part, "");
        let part = BRACKETS.replace_all(&part, " ").replace('_', " ");
        let part = if i + 1 == n { EP_TAIL.replace(part.trim(), "").into_owned() } else { part };
        let base = season_split(&part).0;
        ids.iter().any(|(b, _)| *b == base)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn groupa() {
        let r = parse("[GroupA] Sample Show - 05 (1080p) [ABCD1234].mkv");
        assert_eq!(r.group.as_deref(), Some("GroupA"));
        assert_eq!(r.title, "Sample Show");
        assert_eq!((r.episode, r.batch, r.resolution), (Some(5), false, Some(1080)));
    }
    #[test] fn absoluto() { assert_eq!(parse("[GroupA] Long Runner - 1100 (1080p) [X].mkv").episode, Some(1100)); }
    #[test] fn sxxexx() { assert_eq!(parse("[GroupB] Demo Blade S02E05 [1080p][Multiple Subtitle].mkv").episode, Some(5)); }
    #[test] fn groupb_multisub() { assert!(parse("[GroupB] X - 03 [1080p][Multiple Subtitle][ENG][POR-BR].mkv").multi_sub); }
    #[test] fn batch() { let r = parse("[GroupA] X (01-12) (1080p) [Batch]"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn versao() { assert_eq!(parse("[Grp] X - 07v2 (720p).mkv").episode, Some(7)); }
    #[test] fn sem_grupo() { assert_eq!(parse("X - 02 [1080p].mkv").group, None); }
    #[test] fn batch_sem_parenteses() { let r = parse("[Grp] X - 01-12 [1080p].mkv"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn recap_meio_episodio() { assert_eq!(parse("[GroupA] X - 05.5 (1080p) [AAAA].mkv").episode, None); }
    #[test] fn batch_sxxexx_intervalo() { let r = parse("[GroupB] X S01E01-E12 [1080p]"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn batch_til() { let r = parse("[Grp] X - 01 ~ 12 [BD]"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn batch_traco_duplo() { let r = parse("[Grp] X - 01 - 12 [1080p]"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn batch_mais() { let r = parse("[Grp] X - 01+02 (1080p)"); assert!(r.batch); assert_eq!(r.episode, None); }
    #[test] fn nao_batch_numero_no_titulo() { assert_eq!(parse("86 - Eighty Six - 03").episode, Some(3)); assert!(!parse("86 - Eighty Six - 03").batch); assert_eq!(parse("Kaiju No. 8 - 05").episode, Some(5)); }
    #[test] fn ano_entre_parenteses_no_titulo() {
        let r = parse("[GroupA] Example Remake (2022) - 05 (1080p) [ABCD1234].mkv");
        assert_eq!((r.title.as_str(), r.episode, r.resolution), ("Example Remake", Some(5), Some(1080)));
        assert_eq!(parse("[GroupB] Show (2019) S02E03 [1080p].mkv").episode, Some(3));
    }
    #[test] fn multisub_pt_br() { assert!(parse("[GroupB] X - 03 [1080p][ENG][PT-BR].mkv").multi_sub); }
    #[test] fn legenda_pt_br_declarada() {
        for n in ["[Grp] X - 03 [1080p][PT-BR]", "[Grp] X - 03 [1080p][POR]", "[Grp] X - 03 [PTBR]", "[Grp] X - 03 Portuguese", "[Grp] X - 03 [Multi-Subs]"] {
            assert!(parse(n).pt_br, "{n}");
        }
        assert!(!parse("[GroupD] X (Season 01) [Eng Sub] [Batch]").pt_br);
        assert!(!parse("[Grp] X - 03 [1080p]").pt_br);
    }
    #[test] fn parte_da_temporada() {
        assert_eq!(parse("[GroupC] X (Season 2 Part 1) [1080p] (Batch)").part, Some(1));
        assert_eq!(parse("[GroupB] X 2nd Season Part 2 - 01 ~ 12 [1080p]").part, Some(2));
        assert_eq!(parse("[Grp] X - 03 [1080p]").part, None);
    }
    #[test] fn temporada_e_base() {
        let (base, n) = season_split("Demo:Test kara Sample Story");
        assert_eq!(n, 1);
        assert_eq!(season_split("Demo Test kara Sample Story"), (base.clone(), 1));
        let r = parse("[GroupB] Demo Test kara Sample Story 4th Season - 01");
        assert_eq!(season_split(&r.title), (base, 4));
        assert_eq!(season_split("Sample Show S2"), ("sample show".into(), 2));
        assert_eq!(season_split("Show S02").1, 2);
        assert_eq!(season_split("Show 2nd Season").1, 2);
        assert_eq!(season_split("Show Season 3").1, 3);
        assert_eq!(season_split("Show").1, 1);
        assert_eq!(season_split("Example Remake (2022)"), season_split("Example Remake"));
    }
    #[test] fn temporada_no_nome_inteiro() {
        let t = "[GroupC] Demo:Test kara Sample Story (Demo:Test - Sample Life)";
        let b = parse(&format!("{t} (Season 04) [1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs] (Batch)"));
        assert_eq!((b.batch, b.season, b.episode), (true, Some(4), None));
        let w = parse(&format!("{t} - S04E01 [1080p][HEVC x265 10bit][Multi-Subs] (Weekly)"));
        assert_eq!((w.batch, w.season, w.episode), (false, Some(4), Some(1)));
        assert_eq!(w.title, "Demo:Test kara Sample Story");
        assert_eq!(parse("[Grp] Show 2nd Season - 03 [1080p]").season, Some(2));
        assert_eq!(parse("[Grp] Show - 03 [1080p]").season, None);
        let f = "[GroupC] Demo:Test kara Sample Story (Demo:Test - Sample Life) - S04E01v2.mkv";
        assert_eq!((episode_of_file(f), season_of_file(f)), (Some(1), Some(4)));
        assert_eq!(season_of_file("Show - 03.mkv"), None);
    }
    #[test] fn alegacoes_do_titulo_inteiro() {
        let dc = parse("[GroupC] Demo:Test Kara Sample Story - Remastered (Director's Cut) (Season 1) [1080p][HEVC x265 10bit][Multi-Subs]");
        assert_eq!((dc.seasons.as_slice(), dc.implicit_pack, dc.special, dc.batch, dc.episode), (&[1][..], true, false, false, None));
        let at = parse("[GroupD] Demo:Test kara Sample Story (Season 01 + Season 02 + Director's Cut + OVAs/Movies)  [BD] [Dual Audio][1080p] [Batch] (Demo:TEST)");
        assert_eq!((at.seasons.as_slice(), at.batch, at.special, at.implicit_pack), (&[1, 2][..], true, false, false));
        let ly = parse("[GroupE] Demo: TEST, Sample Life - S03E01 (CR WEB-DL 1080p x264) [Dual-Audio] | Demo: Test Kara Sample Story Season 3");
        assert_eq!((ly.season_ep, ly.seasons.as_slice(), ly.episode, ly.absolute), (Some((3, 1)), &[3][..], Some(1), None));
        let jc = parse("[GroupF] Demo:Test kara Sample Story | Demo:TEST -Sample Life- [Season 1] (BD 1280x720) [MP4 Batch]");
        assert_eq!((jc.title.as_str(), jc.seasons.as_slice(), jc.batch), ("Demo:Test kara Sample Story", &[1][..], true));
        let er = parse("[GroupB] Demo:Test kara Sample Story 2nd Season Part 2 - 01 ~ 12 [1080p][Multiple Subtitles][Unofficial Batch]");
        assert_eq!((er.seasons.as_slice(), er.batch), (&[2][..], true));
        let ova = parse("[GroupC] Demo:Test Kara Sample Story - OVA 01 (Sample Special) [1080p]");
        assert_eq!((ova.special, ova.implicit_pack, ova.episode), (true, false, None));
        let p2 = parse("[GroupC] Demo:Test Kara Sample Story (Season 2 Part 1) [1080p] (Batch)");
        assert_eq!((p2.seasons.as_slice(), p2.batch), (&[2][..], true));
        assert_eq!(parse("[Grp] Show (S1-S4) [BD]").seasons, [1, 2, 3, 4]);
        assert_eq!(parse("[Grp] Show S01-S03 [BD 1080p]").seasons, [1, 2, 3]);
        assert_eq!(parse("[Grp] Show (S3) [BD 1080p]").seasons, [3]);
        assert!(parse("[Grp] Show - 03 [1080p]").seasons.is_empty());
    }
    #[test] fn pacote_com_faixa_de_temporadas() {
        let dxd = parse("[GroupD] High School DxD Complete Series [Uncensored] (Season 01 - 04 + OVAs + Specials)  [BD] [Dual Audio][1080p][HEVC 10bit x265][Eng Sub]");
        assert_eq!((dxd.seasons.as_slice(), dxd.special, dxd.implicit_pack, dxd.batch, dxd.episode), (&[1, 2, 3, 4][..], false, true, false, None));
        assert_eq!(parse("[Grp] Show (Season 1-4) [BD]").seasons, [1, 2, 3, 4]);
        assert_eq!(parse("[Grp] Show Seasons 1~3 [BD]").seasons, [1, 2, 3]);
        assert_eq!(parse("[Grp] Show (Season 01 + Season 02) [BD]").seasons, [1, 2]);
        assert_eq!(parse("[Grp] Show Season 2 - 05 [1080p]").seasons, [2]);
    }
    #[test] fn pastas_e_bases_do_caminho() {
        let dxd = vec![season_split("High School DxD")];
        let p = "[GroupD] High School DxD/[GroupD] High School DxD - 01.mkv";
        assert!(path_is_entry(p, &dxd));
        assert!(path_is_entry("High_School_DxD_01 [ABCD1234].mkv", &dxd));
        assert!(!path_is_entry("[GroupD] High School DxD Born/[GroupD] High School DxD Born - 01.mkv", &dxd));
        assert!(!extra_folder(p));
        assert!(extra_folder("[GroupD] High School DxD/NC/High School DxD - 01.mkv"));
        assert!(extra_folder("[GroupD] High School DxD/Specials/High School DxD - 01.mkv"));
        assert!(!extra_folder("NC - Show - 01.mkv"));
    }
    #[test] fn episodio_absoluto() {
        assert_eq!(parse("[GroupA] Long Runner - 1100 (1080p) [X].mkv").absolute, Some(1100));
        assert_eq!(parse("[Grp] Show - 26 [1080p]").absolute, Some(26));
        assert_eq!(parse("[Grp] Show 2nd Season - 03 [1080p]").absolute, None);
        assert_eq!(parse("[Grp] Show - S04E01 [1080p]").absolute, None);
        assert_eq!(parse("[Grp] Show S01E01-E12 [1080p]").season_ep, None);
    }
    #[test] fn temporada_pelo_caminho() {
        assert_eq!(season_of_file("Pack/Season 02/[X] - 14.mkv"), Some(2));
        assert_eq!(season_of_file("Pack Season 1/Show - S02E01.mkv"), Some(2));
        assert_eq!(season_of_file("Pack [Season 01 + Season 02]/[X] - 14.mkv"), None);
        assert_eq!(season_of_file("Pack/[X] - 14.mkv"), None);
    }
    #[test] fn titulo_sem_underscore() { assert_eq!(parse("[Grp] _High_School_DxD_ - 01 [1080p]").title, "High School DxD"); }
    #[test] fn titulo_do_batch_sem_a_faixa() {
        for n in [
            "[Grp] High School DxD (01-12) [BD 1080p]",
            "[Grp] High School DxD - 01-12 [1080p]",
            "[Grp] High School DxD Batch [720p]",
            "[Grp] _High_School_DxD_ [Batch]",
            "[Grp] High School DxD - 01 ~ 12 [BD]",
            "[Grp] High School DxD S01E01-E12 [1080p]",
        ] {
            let r = parse(n);
            assert!(r.batch, "{n}");
            assert_eq!(r.title, "High School DxD", "{n}");
            assert_eq!(season_split(&r.title), season_split("High School DxD"), "{n}");
        }
    }
    #[test] fn faixa_do_batch() {
        assert_eq!(parse("[Grp] X (01-12) [BD 1080p]").batch_range, Some((1, 12)));
        assert_eq!(parse("[Grp] X - 01 ~ 24 [1080p]").batch_range, Some((1, 24)));
        assert_eq!(parse("[Grp] X - 01 - 12 [1080p]").batch_range, Some((1, 12)));
        assert_eq!(parse("[Grp] X S01E01-E12 [1080p]").batch_range, Some((1, 12)));
        assert_eq!(parse("[Grp] X Batch [720p]").batch_range, None);
        assert_eq!(parse("[Grp] X - 05 (1080p)").batch_range, None);
    }
    #[test] fn episodio_do_arquivo() {
        for (n, ep) in [
            ("Show - 03 (1080p).mkv", 3),
            ("Show - 03v2 [ABCD1234].mkv", 3),
            ("Show S01E03 1080p.mkv", 3),
            ("Show_03_[1080p][ABCD1234].mkv", 3),
            ("[Grp] Show 03 [1080p].mkv", 3),
            ("Show - 03 1080p FLAC 2.0+5.1.mkv", 3),
            ("[Grp] Show - 03 (BD 1080p x265 10bit FLAC 5.1+2.0).mkv", 3),
            ("86 - Eighty Six - 03 [1080p].mkv", 3),
            ("Show - 12 x264 AAC.mp4", 12),
        ] {
            assert_eq!(episode_of_file(n), Some(ep), "{n}");
        }
        assert_eq!(episode_of_file("Show - Special.mkv"), None);
        assert_eq!(episode_of_file("Show 2 03.mkv"), None);
        assert_eq!(episode_of_file("Show - 05.5 (1080p).mkv"), None);
    }
}
