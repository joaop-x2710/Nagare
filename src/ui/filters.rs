use std::{cmp::Reverse, collections::HashMap};

use crate::{
    anilist::{Entry, Status},
    imdb,
    meta::{Anime, FuzzyDate},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Order {
    Title,
    #[default]
    Score,
    Imdb,
    Progress,
    Updated,
    Added,
    Started,
    Completed,
    Release,
}

impl Order {
    pub const ALL: [Order; 9] =
        [Order::Title, Order::Score, Order::Imdb, Order::Progress, Order::Updated, Order::Added, Order::Started, Order::Completed, Order::Release];

    /// O texto do menu, que também é o que fica guardado.
    pub fn label(self) -> &'static str {
        match self {
            Order::Title => "Título",
            Order::Score => "Sua nota",
            Order::Imdb => "Nota no IMDb",
            Order::Progress => "Progresso",
            Order::Updated => "Atualizado por último",
            Order::Added => "Adicionado por último",
            Order::Started => "Data de início",
            Order::Completed => "Data de conclusão",
            Order::Release => "Lançamento",
        }
    }

    pub fn from_saved(text: Option<&str>) -> Order {
        Order::ALL.into_iter().find(|o| text == Some(o.label())).unwrap_or_default()
    }

    fn value(self, e: &Entry, imdb: &imdb::Data) -> Option<i64> {
        let date = |d: Option<FuzzyDate>| {
            let d = d?;
            Some(i64::from(d.year?) * 10_000 + i64::from(d.month.unwrap_or(0)) * 100 + i64::from(d.day.unwrap_or(0)))
        };
        match self {
            Order::Title => Some(0),
            Order::Score => e.list.score.map(|s| (s * 10.) as i64),
            Order::Imdb => imdb.show(e.anime.id).map(|r| r.tenths.into()),
            Order::Progress => Some(e.list.progress.into()),
            Order::Updated => Some(e.updated_at).filter(|t| *t > 0),
            Order::Added => Some(e.added_at).filter(|t| *t > 0),
            Order::Started => date(e.started),
            Order::Completed => date(e.completed),
            Order::Release => date(e.anime.start),
        }
    }
}

// shortcut: só os acentos latinos (e os mácrons do romaji), trocar por normalização Unicode se entrar outro alfabeto
pub fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ē' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    pub name: String,
    pub format: Option<String>,
    pub status: Option<String>,
    pub country: Option<String>,
    pub year: Option<i32>,
    pub genres: Vec<String>,
}

impl Filters {
    pub fn active(&self) -> bool {
        *self != Filters::default()
    }

    pub fn passes(&self, a: &Anime) -> bool {
        let name = fold(self.name.trim());
        let names = [&a.title, &a.romaji].into_iter().chain(&a.english).chain(&a.synonyms);
        let same = |want: &Option<String>, have: &Option<String>| want.is_none() || want == have;
        (name.is_empty() || names.into_iter().any(|n| fold(n).contains(&name)))
            && same(&self.format, &a.format)
            && same(&self.status, &a.status)
            && same(&self.country, &a.country)
            && self.year.is_none_or(|y| a.start.and_then(|d| d.year) == Some(y))
            && self.genres.iter().all(|g| a.genres.contains(g) || a.tags.iter().any(|t| t.name == *g))
    }
}

type Counted = Vec<(String, usize)>;

#[derive(Default)]
pub struct Options {
    pub formats: Counted,
    pub statuses: Counted,
    pub countries: Counted,
    pub genres: Counted,
    pub tags: Counted,
    pub years: Option<(i32, i32)>,
}

fn count<'a>(values: impl Iterator<Item = &'a String>) -> Counted {
    let mut count: HashMap<&String, usize> = HashMap::new();
    for v in values {
        *count.entry(v).or_default() += 1;
    }
    let mut count: Counted = count.into_iter().map(|(v, n)| (v.clone(), n)).collect();
    count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    count
}

pub fn options(entries: &[Entry]) -> Options {
    let animes = || entries.iter().map(|e| &e.anime);
    let tags = animes().flat_map(|a| a.tags.iter().filter(|t| t.rank >= 60 && !t.spoiler).map(|t| &t.name));
    let mut tags = count(tags);
    tags.retain(|t| t.1 > 1);
    let years = || animes().filter_map(|a| a.start?.year);
    Options {
        formats: count(animes().filter_map(|a| a.format.as_ref())),
        statuses: count(animes().filter_map(|a| a.status.as_ref())),
        countries: count(animes().filter_map(|a| a.country.as_ref())),
        genres: count(animes().flat_map(|a| &a.genres)),
        tags,
        years: years().min().zip(years().max()),
    }
}

pub fn groups(entries: &[Entry], tab: Option<Status>, filters: &Filters, order: Order, imdb: &imdb::Data) -> Vec<(Status, Vec<usize>)> {
    let mut rows: Vec<usize> = (0..entries.len()).filter(|&i| filters.passes(&entries[i].anime)).collect();
    rows.sort_by_cached_key(|&i| {
        let value = order.value(&entries[i], imdb);
        (value.is_none(), Reverse(value), fold(&entries[i].anime.title))
    });
    Status::ALL
        .into_iter()
        .filter(|s| tab.is_none_or(|t| t == *s))
        .map(|s| (s, rows.iter().copied().filter(|&i| entries[i].list.status == s).collect::<Vec<_>>()))
        .filter(|g| !g.1.is_empty())
        .collect()
}

pub fn format_label(format: &str) -> &str {
    match format {
        "TV_SHORT" => "TV curta",
        "MOVIE" => "Filme",
        "SPECIAL" => "Especial",
        "MUSIC" => "Clipe",
        other => other,
    }
}

pub fn status_label(status: &str) -> &str {
    match status {
        "FINISHED" => "Terminado",
        "RELEASING" => "Em exibição",
        "NOT_YET_RELEASED" => "Não lançado",
        "CANCELLED" => "Cancelado",
        "HIATUS" => "Em pausa",
        other => other,
    }
}

pub fn country_label(country: &str) -> &str {
    match country {
        "JP" => "Japão",
        "CN" => "China",
        "KR" => "Coreia do Sul",
        "TW" => "Taiwan",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{anilist::ListEntry, imdb::Data, meta::Tag};

    fn entry(title: &str, status: Status, score: Option<f64>) -> Entry {
        Entry {
            anime: Anime { title: title.into(), romaji: title.into(), ..Default::default() },
            list: ListEntry { status, progress: 0, score },
            ..Default::default()
        }
    }

    fn sample() -> Anime {
        let tag = |name: &str, rank, spoiler| Tag { name: name.into(), rank, spoiler };
        Anime {
            title: "The Sample".into(),
            romaji: "Sanpuru Monogatari".into(),
            english: Some("The Sample".into()),
            synonyms: vec!["Ação Total".into()],
            format: Some("TV".into()),
            status: Some("FINISHED".into()),
            country: Some("JP".into()),
            start: Some(FuzzyDate { year: Some(2020), month: Some(4), day: None }),
            genres: vec!["Action".into(), "Drama".into()],
            tags: vec![tag("School", 80, false), tag("Twist", 90, true), tag("Food", 40, false)],
            ..Default::default()
        }
    }

    #[test]
    fn cada_filtro_sozinho_e_somado() {
        let a = sample();
        let passes = |f: Filters| f.passes(&a);
        let base = Filters::default;
        assert!(!base().active() && passes(base()));
        for name in ["sample", "MONOGATARI", "acao", "ação"] {
            assert!(passes(Filters { name: name.into(), ..base() }), "{name}");
        }
        assert!(!passes(Filters { name: "outro".into(), ..base() }));
        let one = |v: &str| Some(v.to_string());
        assert!(passes(Filters { format: one("TV"), ..base() }));
        assert!(!passes(Filters { format: one("MOVIE"), ..base() }));
        assert!(passes(Filters { status: one("FINISHED"), ..base() }));
        assert!(!passes(Filters { status: one("RELEASING"), ..base() }));
        assert!(passes(Filters { country: one("JP"), ..base() }));
        assert!(!passes(Filters { country: one("CN"), ..base() }));
        assert!(passes(Filters { year: Some(2020), ..base() }));
        assert!(!passes(Filters { year: Some(2021), ..base() }));
        assert!(passes(Filters { genres: vec!["Action".into(), "School".into()], ..base() }));
        assert!(!passes(Filters { genres: vec!["Action".into(), "Comedy".into()], ..base() }));
        let all = Filters { name: "sample".into(), format: one("TV"), year: Some(2020), genres: vec!["Drama".into()], ..base() };
        assert!(all.active() && passes(all.clone()));
        assert!(!passes(Filters { country: one("KR"), ..all }));
    }

    #[test]
    fn ordens_com_empate_e_sem_valor() {
        let entries = [
            entry("Beta", Status::Current, None),
            entry("Delta", Status::Current, Some(8.)),
            entry("Álfa", Status::Current, Some(8.)),
            entry("Charlie", Status::Current, Some(9.)),
        ];
        let by = |order| groups(&entries, Some(Status::Current), &Filters::default(), order, &Data::default())[0].1.clone();
        assert_eq!(by(Order::Score), [3, 2, 1, 0]);
        assert_eq!(by(Order::Title), [2, 0, 3, 1]);
        // sem data nenhuma, todos empatam e vale o título
        for order in [Order::Updated, Order::Added, Order::Started, Order::Completed, Order::Release] {
            assert_eq!(by(order), [2, 0, 3, 1], "{order:?}");
        }
        let mut dated = [entry("A", Status::Current, None), entry("B", Status::Current, None), entry("C", Status::Current, None)];
        dated[1].started = Some(FuzzyDate { year: Some(2020), month: None, day: None });
        dated[2].started = Some(FuzzyDate { year: Some(2021), month: Some(1), day: Some(1) });
        dated[1].list.progress = 3;
        dated[2].updated_at = 5;
        dated[0].added_at = 7;
        let by = |order| groups(&dated, Some(Status::Current), &Filters::default(), order, &Data::default())[0].1.clone();
        assert_eq!(by(Order::Started), [2, 1, 0]);
        assert_eq!(by(Order::Progress), [1, 0, 2]);
        assert_eq!(by(Order::Updated), [2, 0, 1]);
        assert_eq!(by(Order::Added), [0, 1, 2]);
        assert_eq!(Order::from_saved(Some("Lançamento")), Order::Release);
        assert_eq!(Order::from_saved(Some("Nota no IMDb")), Order::Imdb);
        assert_eq!(Order::from_saved(Some("Popularidade")), Order::Score);
    }

    #[test]
    fn ordem_por_imdb_com_empate_e_sem_nota() {
        let mut entries = ["Beta", "Delta", "Álfa", "Charlie"].map(|t| entry(t, Status::Current, None));
        for (i, e) in entries.iter_mut().enumerate() {
            e.anime.id = i as i64 + 1;
        }
        // Beta sem nota vai para o fim; Delta e Álfa empatam e vale o título
        let data = crate::imdb::tests::with_shows(&[(2, 80), (3, 80), (4, 91)]);
        assert_eq!(groups(&entries, Some(Status::Current), &Filters::default(), Order::Imdb, &data)[0].1, [3, 2, 1, 0]);
    }

    #[test]
    fn grupos_de_todos_seguem_a_ordem_dos_status() {
        let entries =
            [entry("a", Status::Paused, None), entry("b", Status::Current, None), entry("c", Status::Current, Some(7.))];
        let all = groups(&entries, None, &Filters::default(), Order::Score, &Data::default());
        assert_eq!(all, [(Status::Current, vec![2, 1]), (Status::Paused, vec![0])]);
        assert_eq!(groups(&entries, Some(Status::Paused), &Filters::default(), Order::Score, &Data::default()), [(Status::Paused, vec![0])]);
        assert!(groups(&entries, Some(Status::Dropped), &Filters::default(), Order::Score, &Data::default()).is_empty());
    }

    #[test]
    fn opcoes_de_genero_e_tag() {
        let mut entries = [entry("a", Status::Current, None), entry("b", Status::Current, None), entry("c", Status::Current, None)];
        entries[0].anime = sample();
        entries[1].anime = sample();
        entries[2].anime = Anime {
            genres: vec!["Drama".into()],
            tags: vec![Tag { name: "Solo".into(), rank: 99, spoiler: false }],
            start: Some(FuzzyDate { year: Some(1999), month: None, day: None }),
            ..Default::default()
        };
        let o = options(&entries);
        assert_eq!(o.genres, [("Drama".to_string(), 3), ("Action".to_string(), 2)]);
        // fora: spoiler, peso abaixo de 60 e tag de um anime só
        assert_eq!(o.tags, [("School".to_string(), 2)]);
        assert_eq!(o.formats, [("TV".to_string(), 2)]);
        assert_eq!(o.years, Some((1999, 2020)));
        assert_eq!(options(&[]).years, None);
    }
}
