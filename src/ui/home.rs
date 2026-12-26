use std::{
    cmp::Reverse,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use chrono::{Datelike, Local, NaiveDate};
use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window,
    div, img, point, prelude::*, px, relative, rems, transparent_black, white,
};
use gpui_component::{Disableable as _, button::Button, tooltip::Tooltip};

use super::{
    art, episodes, library, progress_bar, shape,
    shell::{arrows, item},
    theme::{self, Paleta},
};
use crate::{
    anilist::{Entry, ListEntry, Status},
    app::{Nagare, Shared},
    date,
    meta::{self, Aired, Anime, EpisodeData},
    session::Account,
};

const ROUNDED: &str = "Rounded Mplus 1c";
const RENEW: Duration = Duration::from_secs(30 * 60);
const HOVER: Duration = Duration::from_millis(90);
const WEEK: i64 = 7 * 24 * 3600;

#[derive(Debug, PartialEq)]
struct Next {
    id: i64,
    episode: u32,
    behind: u32,
    /// Fração vista e minutos que faltam, se ficou pela metade neste PC.
    half: Option<(f32, u32)>,
}

/// Primeiro o que ficou pela metade neste PC (o mais recente antes), depois o lançamento mais recente.
fn queue(entries: &[Entry], positions: &HashMap<(i64, u32), (f64, f64, i64)>, airing: &[Aired], now: i64) -> Vec<Next> {
    let mut list: Vec<_> = entries
        .iter()
        .filter(|e| matches!(e.list.status, Status::Current | Status::Repeating))
        .filter_map(|e| {
            let a = &e.anime;
            let aired = a.aired(e.list.progress, now);
            let episode = e.list.progress + 1;
            if episode > aired {
                return None;
            }
            let played = positions.get(&(a.id, episode)).and_then(|&(pos, dur, at)| Some((episodes::resume(pos, dur)?, at)));
            // shortcut: fora da agenda da semana, o último lançamento é o próximo menos 7 dias
            let weekly = a.next_airing.map_or(0, |n| if n.airing_at <= now { n.airing_at } else { n.airing_at - WEEK });
            let released = airing.iter().filter(|x| x.media_id == a.id && x.at <= now).map(|x| x.at).max().unwrap_or(weekly);
            let key = (played.is_some(), played.map_or(released, |p| p.1), e.updated_at);
            Some((key, Next { id: a.id, episode, behind: aired - e.list.progress, half: played.map(|p| p.0) }))
        })
        .collect();
    list.sort_by_key(|(key, _)| Reverse(*key));
    list.into_iter().map(|(_, next)| next).take(8).collect()
}

fn when(at: i64, now: i64) -> String {
    let clock = date::clock(at, &Local).unwrap_or_default();
    let minutes = (at - now + 30) / 60;
    if at <= now {
        format!("Saiu às {clock}")
    } else if minutes < 60 {
        format!("Sai em {minutes} min")
    } else {
        format!("Sai às {clock}")
    }
}

fn badge(list: ListEntry, episode: u32, aired: bool) -> Option<(&'static str, bool)> {
    match list.status {
        Status::Planning => Some(("Planejando", false)),
        _ if !aired => None,
        _ if list.progress >= episode => Some(("Visto", false)),
        _ => Some(("Novo", true)),
    }
}

fn stale(at: Option<Instant>) -> bool {
    at.is_none_or(|at| at.elapsed() > RENEW)
}

pub struct HomeView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    /// Sem adulto. Fica também para a busca.
    pub trending: Vec<Anime>,
    trending_at: Option<Instant>,
    airing: Vec<Aired>,
    airing_at: Option<Instant>,
    loading_trending: bool,
    loading_airing: bool,
    /// Falhou: só tenta de novo na próxima volta ao Início.
    trending_failed: bool,
    airing_failed: bool,
    generation: u64,
    positions: HashMap<(i64, u32), (f64, f64, i64)>,
    selected: Option<i64>,
    day: Option<NaiveDate>,
    episodes: HashMap<i64, Option<Rc<EpisodeData>>>,
    hover: Option<(i64, Task<()>)>,
    queue_focus: FocusHandle,
    days_focus: FocusHandle,
    scroll: ScrollHandle,
    queue_scroll: ScrollHandle,
    rail: ScrollHandle,
    _subs: [Subscription; 2],
}

impl HomeView {
    pub fn new(shared: Shared, root: WeakEntity<Nagare>, cx: &mut Context<Self>) -> Self {
        let session = cx.observe(&shared.session, |this, session, cx| {
            let generation = session.read(cx).generation;
            if generation != this.generation {
                this.generation = generation;
                this.airing.clear();
                this.airing_at = None;
                this.selected = None;
            }
            this.load(cx);
            cx.notify();
        });
        // o mapa chegou: quem veio vazio pode ter o id do AniDB agora
        let imdb = cx.observe(&shared.imdb, |this, imdb, cx| {
            let data = imdb.read(cx).data();
            this.episodes.retain(|&id, d| d.as_ref().is_none_or(|d| !d.is_empty()) || data.anidb(id).is_none());
            cx.notify();
        });
        let generation = shared.session.read(cx).generation;
        HomeView {
            shared,
            root,
            trending: Vec::new(),
            trending_at: None,
            airing: Vec::new(),
            airing_at: None,
            loading_trending: false,
            loading_airing: false,
            trending_failed: false,
            airing_failed: false,
            generation,
            positions: HashMap::new(),
            selected: None,
            day: None,
            episodes: HashMap::new(),
            hover: None,
            queue_focus: cx.focus_handle(),
            days_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            queue_scroll: ScrollHandle::new(),
            rail: ScrollHandle::new(),
            _subs: [session, imdb],
        }
    }

    pub fn visit(&mut self, cx: &mut Context<Self>) {
        self.positions = self.shared.db.all_positions();
        (self.trending_failed, self.airing_failed) = (false, false);
        self.episodes.retain(|_, data| data.as_ref().is_some_and(|d| !d.is_empty()));
        self.load(cx);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if !self.loading_trending && !self.trending_failed && stale(self.trending_at) {
            self.fetch_trending(cx);
        }
        if !self.loading_airing && !self.airing_failed && stale(self.airing_at) {
            self.fetch_airing(cx);
        }
    }

    fn fetch_trending(&mut self, cx: &mut Context<Self>) {
        self.loading_trending = true;
        let today = Local::now();
        let (http, season, year) = (self.shared.http.clone(), meta::season(today.month()), today.year());
        let fetched = self.shared.paced(async move { meta::trending(&http, season, year).await });
        cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_trending = false;
                match fetched {
                    Ok(list) => (this.trending, this.trending_at) = (list, Some(Instant::now())),
                    Err(_) => {
                        this.trending.clear();
                        this.trending_at = None;
                        this.trending_failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_airing(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.shared.session.read(cx).data() else { return };
        let ids: Vec<i64> = data
            .entries
            .iter()
            .filter(|e| matches!(e.list.status, Status::Current | Status::Planning | Status::Repeating))
            .map(|e| e.anime.id)
            .collect();
        let Some(week) = date::week(chrono::Utc::now().timestamp(), &Local) else { return };
        if ids.is_empty() {
            self.airing.clear();
            self.airing_at = Some(Instant::now());
            return;
        }
        self.loading_airing = true;
        let (http, generation) = (self.shared.http.clone(), self.generation);
        let fetched = self.shared.paced(async move { meta::airing(&http, &ids, week.from, week.to).await });
        cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_airing = false;
                // a conta mudou no meio: a agenda é de outra lista
                if this.generation != generation {
                    return this.load(cx);
                }
                match fetched {
                    Ok(list) => (this.airing, this.airing_at) = (list, Some(Instant::now())),
                    Err(_) => {
                        this.airing.clear();
                        this.airing_at = None;
                        this.airing_failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn episode_data(&mut self, id: i64, cx: &mut Context<Self>) -> Option<Rc<EpisodeData>> {
        if let Some(data) = self.episodes.get(&id) {
            return data.clone();
        }
        self.episodes.insert(id, None);
        let (http, anidb) = (self.shared.http.clone(), self.shared.imdb.read(cx).data().anidb(id));
        let fetched = self.shared.net(async move { meta::episode_data(&http, id, anidb).await });
        cx.spawn(async move |this, cx| {
            let data = fetched.await;
            let _ = this.update(cx, |this, cx| {
                if data.is_empty() && anidb.is_none() && this.shared.imdb.read(cx).data().anidb(id).is_some() {
                    this.episodes.remove(&id);
                } else {
                    this.episodes.insert(id, Some(Rc::new(data)));
                }
                cx.notify();
            });
        })
        .detach();
        None
    }

    fn find(&self, id: i64, cx: &Context<Self>) -> Option<Anime> {
        let entry = self.shared.session.read(cx).data().and_then(|d| d.entries.iter().find(|e| e.anime.id == id));
        entry.map(|e| e.anime.clone()).or_else(|| self.trending.iter().find(|a| a.id == id).cloned())
    }

    fn open(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anime) = self.find(id, cx) else { return };
        let _ = self.root.update(cx, |root, cx| root.open_episodes(anime, window, cx));
    }

    fn watch(&mut self, id: i64, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anime) = self.find(id, cx) else { return };
        let _ = self.root.update(cx, |root, cx| root.watch(anime, episode, window, cx));
    }

    fn hero(&mut self, next: &Next, wide: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let anime = self.find(next.id, cx)?;
        let p = Paleta::get(cx);
        let data = self.episode_data(next.id, cx);
        let rem = f32::from(window.rem_size());
        let height = if wide { 25. } else { 21. };
        let (id, episode) = (next.id, next.episode);
        let title = data.as_ref().and_then(|d| d.titles.get(&episode).cloned());
        let scene = data.as_ref().map(|d| d.images.get(&episode).cloned());

        let kind = scene.as_ref().map(|scene| {
            let blur = art::Blur::backdrop(p.prefs.fundo);
            match scene {
                Some(scene) => art::Kind::Highlight { scene: scene.clone(), blur },
                None => art::Kind::Backdrop(blur),
            }
        });
        let picture = kind.and_then(|kind| {
            let request = art::Request { url: anime.cover_medium.clone(), kind, width, height: height * rem, radius: 1.25 * rem };
            self.shared.art.update(cx, |art, cx| art.get(request, window, cx))
        });
        let cover = matches!(scene, Some(None)).then(|| {
            let tall = height - 4.;
            let color = theme::tinta(anime.color.as_deref());
            let picture = art::picture(&self.shared.art, &anime.cover, color, rems(tall * 0.7), rems(tall), rems(0.875), window, cx);
            picture.absolute().right(rems(3.)).top(rems(2.))
        });

        let label = if next.half.is_some() { "Continuar" } else { "Assistir" };
        let play = shape::primary("destaque-assistir", cx)
            .h(rems(2.75))
            .px(rems(1.375))
            .child(episodes::play_triangle(0.875, p.escuro))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| this.watch(id, episode, window, cx)));
        let all = shape::button("destaque-episodios", cx)
            .h(rems(2.75))
            .px(rems(1.375))
            .label("Ver episódios")
            .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)));
        let line = match title {
            Some(title) => format!("Episódio {episode}: {title}"),
            None => format!("Episódio {episode}"),
        };
        let parou = next.half.map(|(ratio, left)| {
            div()
                .flex()
                .items_center()
                .gap(rems(0.75))
                .mb(rems(1.5))
                .mt(rems(-0.5))
                .child(progress_bar(ratio, theme::luz(anime.color.as_deref())).w(rems(10.)))
                .child(format!("faltam {left} min"))
        });
        let size = if wide { 2.75 } else { 2.25 };
        let text = div()
            .relative()
            .p(rems(2.))
            .w(relative(0.62))
            .max_w(rems(38.))
            .flex()
            .flex_col()
            .child(
                div()
                    .font_family(ROUNDED)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_size(rems(size))
                    .line_height(rems(size * 1.1))
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(anime.title.clone()),
            )
            .child(div().mt_2().mb(rems(1.5)).text_size(rems(1.125)).text_color(white().opacity(0.85)).line_clamp(2).child(line))
            .children(parou)
            .child(div().flex().flex_wrap().gap_2().child(play).child(all));
        Some(
            div()
                .relative()
                .h(rems(height))
                .flex()
                .items_center()
                .child(shape::surface(rems(1.25), p.cartao, transparent_black(), None).absolute().inset_0())
                .children(picture.map(|image| img(image).absolute().inset_0().size_full()))
                .children(cover)
                .child(shape::surface(rems(1.25), transparent_black(), p.contorno, None).absolute().inset_0())
                .child(text),
        )
    }

    fn queue_list(&mut self, list: &[Next], selected: i64, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let mut items: Vec<AnyElement> = Vec::new();
        for next in list {
            let Some(anime) = self.find(next.id, cx) else { continue };
            let (id, episode, behind) = (next.id, next.episode, next.behind);
            let focus = window.use_keyed_state(("fila", id as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
            let color = theme::tinta(anime.color.as_deref());
            let cover = art::picture(&self.shared.art, &anime.cover_medium, color, rems(2.5), rems(2.625), rems(0.375), window, cx);
            let count = (behind > 1).then(|| {
                div()
                    .id(("atrasados", id as u64))
                    .flex_shrink_0()
                    .tooltip(move |window, cx| Tooltip::new(format!("{behind} episódios para ver")).build(window, cx))
                    .child(shape::badge(behind.to_string(), true, cx))
            });
            items.push(
                item(("continuar", id as u64), rems(1.14), cx)
                    .track_focus(&focus)
                    .flex_shrink_0()
                    .when(!wide, |d| d.w(rems(18.)))
                    .h(rems(3.375))
                    .pl(rems(0.25))
                    .pr(rems(0.625))
                    .flex()
                    .items_center()
                    .gap(rems(0.75))
                    .when(id == selected, |d| d.bg(p.alto))
                    .when(id != selected, |d| d.hover(|d| d.bg(white().opacity(0.05))))
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            let wait = cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(HOVER).await;
                                let _ = this.update(cx, |this, cx| {
                                    this.selected = Some(id);
                                    cx.notify();
                                });
                            });
                            this.hover = Some((id, wait));
                        } else if this.hover.as_ref().is_some_and(|h| h.0 == id) {
                            // descendo, a entrada no item novo chega antes da saída do antigo
                            this.hover = None;
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.watch(id, episode, window, cx)))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).line_height(rems(1.25)).child(anime.title.clone()))
                            .child(div().text_size(rems(0.875)).text_color(p.suave).line_height(rems(1.225)).child(format!("Episódio {episode}"))),
                    )
                    .children(count)
                    .into_any_element(),
            );
        }
        let rows = div()
            .id("fila")
            .flex()
            .gap(px(2.))
            .track_scroll(&self.queue_scroll)
            .map(|d| if wide { d.flex_col().flex_1().min_h_0().overflow_y_scroll() } else { d.overflow_x_scroll().restrict_scroll_to_axis() })
            .children(items);
        let container = arrows(div().track_focus(&self.queue_focus), self.queue_focus.clone())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .p(rems(0.5))
            .when(wide, |d| {
                d.child(
                    div()
                        .px(rems(0.5))
                        .pt(rems(0.5))
                        .pb(rems(0.625))
                        .font_family(ROUNDED)
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .child("Continuar assistindo"),
                )
            })
            .child(rows);
        shape::surface(rems(1.25), p.cartao, p.contorno, None)
            .flex_shrink_0()
            .map(|d| if wide { d.w(rems(23.)).h(rems(25.)) } else { d.w_full() })
            .child(container)
    }

    fn top(&mut self, width: f32, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rem = f32::from(window.rem_size());
        let list = {
            let entries = self.shared.session.read(cx).data().map_or(&[][..], |d| &d.entries);
            queue(entries, &self.positions, &self.airing, chrono::Utc::now().timestamp())
        };
        if list.is_empty() {
            return message("Você está em dia", "Nada novo na sua lista agora. Veja o que sai nos próximos dias.".into(), cx).into_any_element();
        }
        if window.last_input_was_keyboard() {
            let focused = list.iter().find(|n| {
                let focus = window.use_keyed_state(("fila", n.id as u64), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
                focus.is_focused(window)
            });
            if let Some(focused) = focused {
                self.selected = Some(focused.id);
            }
        }
        let current = list.iter().find(|n| Some(n.id) == self.selected).unwrap_or(&list[0]);
        let selected = current.id;
        let hero_width = if wide { width - 24. * rem } else { width };
        let hero = self.hero(current, wide, hero_width, window, cx);
        let queue = self.queue_list(&list, selected, wide, window, cx);
        div()
            .flex()
            .gap(rems(1.))
            .px(rems(1.5))
            .pt(rems(1.5))
            .when(!wide, |d| d.flex_col())
            .children(hero.map(|h| h.map(|d| if wide { d.flex_1().min_w_0() } else { d.w_full() })))
            .child(queue)
            .into_any_element()
    }

    fn week(&mut self, width: f32, wide: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        self.airing_at?;
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        let week = date::week(now, &Local)?;
        let today = week.days[2];
        let chosen = self.day.filter(|d| week.days.contains(d)).unwrap_or(today);
        let entries: HashMap<i64, (Anime, ListEntry)> = self
            .shared
            .session
            .read(cx)
            .data()?
            .entries
            .iter()
            .filter(|e| matches!(e.list.status, Status::Current | Status::Planning | Status::Repeating))
            .map(|e| (e.anime.id, (e.anime.clone(), e.list)))
            .collect();
        let of = |day: NaiveDate| {
            let mut list: Vec<Aired> =
                self.airing.iter().filter(|a| date::local_day(a.at, &Local) == Some(day) && entries.contains_key(&a.media_id)).copied().collect();
            list.sort_by_key(|a| a.at);
            list
        };
        let days: Vec<(NaiveDate, Vec<Aired>)> = week.days.into_iter().map(|d| (d, of(d))).collect();

        let mut chips = Vec::new();
        for (i, (day, list)) in days.iter().enumerate() {
            let day = *day;
            let selected = day == chosen;
            let focus = window.use_keyed_state(("dia", i), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
            if window.last_input_was_keyboard() && focus.is_focused(window) {
                self.day = Some(day);
            }
            let name = match day.signed_duration_since(today).num_days() {
                0 => "Hoje",
                1 => "Amanhã",
                _ => date::weekday_name(day),
            };
            let faces: Vec<_> = list
                .iter()
                .take(5)
                .enumerate()
                .filter_map(|(i, a)| {
                    let (anime, _) = entries.get(&a.media_id)?;
                    let ring = if selected { p.alto } else { p.cartao };
                    let color = theme::tinta(anime.color.as_deref());
                    let face = art::picture(&self.shared.art, &anime.cover_medium, color, rems(1.25), rems(1.25), rems(0.41), window, cx);
                    Some(div().rounded_full().border_2().border_color(ring).when(i > 0, |d| d.ml(rems(-0.4375))).child(face))
                })
                .collect();
            let under = if faces.is_empty() {
                div().text_size(rems(0.875)).text_color(p.suave).child("Nada").into_any_element()
            } else {
                div().flex().children(faces).into_any_element()
            };
            let number = div()
                .font_family(ROUNDED)
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_size(rems(if wide { 1.625 } else { 1.375 }))
                .when(selected, |d| d.text_color(p.acento))
                .child(day.day().to_string());
            let text = div().min_w_0().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name)).child(under);
            let count = match list.len() {
                0 => "nenhum episódio".to_string(),
                1 => "1 episódio".to_string(),
                n => format!("{n} episódios"),
            };
            chips.push(
                item(("dia", i), rems(1.9), cx)
                    .track_focus(&focus)
                    .flex_1()
                    .min_w_0()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.day = Some(day);
                        cx.notify();
                    }))
                    .aria_label(SharedString::from(format!("{}, {}: {count}", date::weekday_name(day), day.day())))
                    .child(
                        shape::surface(rems(1.25), if selected { p.alto } else { p.cartao }, if selected { p.acento } else { p.contorno }, Some(p.alto))
                            .min_h(rems(4.5))
                            .flex()
                            .px(rems(if wide { 1. } else { 0.875 }))
                            .py(rems(0.75))
                            .map(|d| if wide { d.items_center().gap(rems(0.75)) } else { d.flex_col() })
                            .child(number.relative())
                            .child(text.relative()),
                    ),
            );
        }
        let chips = arrows(div().track_focus(&self.days_focus), self.days_focus.clone()).flex().gap(rems(0.5)).children(chips);

        let (columns, card) = library::grid(width, 22. * f32::from(window.rem_size()), 0.5 * f32::from(window.rem_size()));
        let list = days.into_iter().find(|d| d.0 == chosen).map(|d| d.1).unwrap_or_default();
        let mut cards = Vec::new();
        for (i, a) in list.into_iter().enumerate() {
            let Some((anime, entry)) = entries.get(&a.media_id) else { continue };
            let (id, aired) = (a.media_id, a.at <= now);
            let color = theme::tinta(anime.color.as_deref());
            let cover = art::picture(&self.shared.art, &anime.cover_medium, color, rems(3.75), rems(5.357), rems(0.75), window, cx);
            let last = if anime.episodes == Some(a.episode) { ", o último" } else { "" };
            let small = |text: String| div().mt(rems(0.125)).text_size(rems(0.875)).text_color(p.suave).child(text);
            let seal = badge(*entry, a.episode, aired).map(|(text, new)| shape::badge(text, new, cx).relative().flex_shrink_0());
            cards.push(
                item(("sai", i), rems(1.9), cx)
                    .w(if columns == 1 { px(width) } else { px(card.floor()) })
                    .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
                    .child(
                        shape::surface(rems(1.25), p.cartao, p.contorno, Some(p.alto))
                            .size_full()
                            .flex()
                            .items_center()
                            .gap(rems(0.875))
                            .p(rems(0.375))
                            .pr(rems(1.))
                            .child(cover.relative())
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().line_clamp(2).text_ellipsis().line_height(rems(1.25)).font_weight(FontWeight::SEMIBOLD).child(anime.title.clone()))
                                    .child(small(format!("Episódio {}{last}", a.episode)))
                                    .child(small(when(a.at, now))),
                            )
                            .children(seal),
                    ),
            );
        }
        let body = if cards.is_empty() {
            shape::surface(rems(1.25), p.cartao, p.contorno, None)
                .p(rems(1.25))
                .child(div().relative().text_color(p.suave).child("Nada da sua lista sai neste dia."))
        } else {
            div().flex().flex_wrap().gap(rems(0.5)).children(cards)
        };
        Some(section("Sai esta semana").child(chips).child(body.mt(rems(0.5))))
    }

    fn roll(&mut self, forward: bool, cx: &mut Context<Self>) {
        let step = self.rail.bounds().size.width * 0.8;
        let offset = self.rail.offset();
        let x = if forward { offset.x - step } else { offset.x + step };
        self.rail.set_offset(point(x.max(-self.rail.max_offset().x).min(px(0.)), offset.y));
        cx.notify();
    }

    fn trending_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let p = Paleta::get(cx);
        let now = chrono::Utc::now().timestamp();
        // as séries muito longas e as sem total ficam de fora, como no protótipo
        let list: Vec<Anime> = self.trending.iter().filter(|a| a.episodes.is_some_and(|n| n < 60)).cloned().collect();
        if list.is_empty() {
            return None;
        }
        let mut cards = Vec::new();
        for anime in list {
            let id = anime.id;
            let session = self.shared.session.read(cx);
            let mine = session.data().and_then(|d| d.entries.iter().find(|e| e.anime.id == id));
            let listed = mine.is_some();
            let (seen, status, score) = mine.map_or((0, Status::Planning, None), |e| (e.list.progress, e.list.status, e.list.score));
            let entry = Entry { anime, list: ListEntry { status, progress: seen, score }, ..Default::default() };
            let (left, right) = library::footer(&entry, now, &Local);
            // fora da lista, a nota só aparece na página do anime
            let rating = self.shared.imdb.read(cx).data().show(id).filter(|_| listed && right.is_none());
            let anime = entry.anime;
            let color = theme::tinta(anime.color.as_deref());
            let cover = art::picture(&self.shared.art, &anime.cover, color, rems(11.), rems(11. / 0.7), rems(0.875), window, cx);
            let light = theme::luz(anime.color.as_deref());
            cards.push(
                item(("alta", id as u64), rems(1.33), cx)
                    .group("alta")
                    .flex_shrink_0()
                    .w(rems(11.25))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
                    .child(cover)
                    .child(
                        div()
                            .mt(rems(0.625))
                            .line_clamp(2)
                            .text_ellipsis()
                            .line_height(rems(1.25))
                            .font_weight(FontWeight::SEMIBOLD)
                            .group_hover("alta", |d| d.text_color(light))
                            .child(anime.title.clone()),
                    )
                    .child(
                        div()
                            .mt(rems(0.25))
                            .flex()
                            .justify_between()
                            .gap_2()
                            .text_size(rems(0.875))
                            .whitespace_nowrap()
                            .text_color(p.suave)
                            .child(left)
                            .children(right)
                            .children(rating.map(|r| shape::imdb(("imdb", id as u64), r, ""))),
                    ),
            );
        }
        let offset = self.rail.offset().x;
        let (start, end) = (offset >= px(-4.), self.rail.max_offset().x > px(0.) && offset <= px(4.) - self.rail.max_offset().x);
        let arrow = |id: &'static str, name: &str, label: &'static str, disabled: bool, forward: bool, cx: &mut Context<Self>| -> Button {
            shape::icon_button(id, name, cx)
                .accessibility_label(label)
                .disabled(disabled)
                .when(disabled, |b| b.opacity(0.35))
                .on_click(cx.listener(move |this, _, _, cx| this.roll(forward, cx)))
        };
        let buttons = div()
            .ml_auto()
            .flex()
            .child(arrow("alta-antes", "chevron-left", "Capas anteriores", start, false, cx))
            .child(arrow("alta-depois", "chevron-right", "Próximas capas", end, true, cx));
        let rail = div()
            .id("trilho")
            .flex()
            .gap(rems(0.75))
            .py(rems(0.375))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.rail)
            .children(cards);
        Some(
            div()
                .mt(rems(2.5))
                .px(rems(1.5))
                .child(div().flex().items_center().min_h(rems(2.25)).mb(rems(0.75)).child(heading("Em alta na temporada")).child(buttons))
                .child(rail),
        )
    }
}

fn heading(text: &'static str) -> Div {
    div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.25)).child(text)
}

fn section(title: &'static str) -> Div {
    div().mt(rems(2.5)).px(rems(1.5)).child(div().flex().items_center().min_h(rems(2.25)).mb(rems(0.75)).child(heading(title)))
}

fn message(title: &'static str, text: SharedString, cx: &mut Context<HomeView>) -> Div {
    let p = Paleta::get(cx);
    div()
        .flex()
        .flex_col()
        .items_start()
        .px(rems(1.5))
        .pt(rems(2.5))
        .max_w(rems(39.))
        .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(2.)).line_height(rems(2.3)).child(title))
        .child(div().mt_2().mb(rems(1.25)).text_color(p.suave).child(text))
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = f32::from(window.rem_size());
        let panel = f32::from(super::panel_width(window));
        let wide = panel / rem > 84.;
        let width = panel - 3. * rem;
        let session = self.shared.session.clone();
        let (top, week) = match &session.read(cx).account {
            Account::Ready(_) => (self.top(width, wide, window, cx), self.week(width, wide, window, cx)),
            Account::Loading => (message("Início", "Carregando sua lista...".into(), cx).into_any_element(), None),
            Account::SignedOut => {
                let enter = shape::primary("inicio-entrar", cx).label("Entrar com o AniList").on_click(cx.listener(|this, _, window, cx| {
                    let _ = this.root.update(cx, |root, cx| root.open_settings(window, cx));
                }));
                let text = "Entre com o AniList para continuar de onde parou e ver o que sai na semana.";
                (message("Início", text.into(), cx).child(enter).into_any_element(), None)
            }
            Account::Failed(msg) => {
                let msg = msg.clone();
                let retry = shape::primary("inicio-tentar", cx).label("Tentar de novo").on_click(cx.listener(|this, _, window, cx| {
                    let shared = this.shared.clone();
                    this.shared.session.update(cx, |s, cx| s.load(&shared, window, cx));
                }));
                (message("Início", msg, cx).child(retry).into_any_element(), None)
            }
        };
        let trending = self.trending_row(window, cx);
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("inicio")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(top)
                    .children(week)
                    .children(trending)
                    .child(div().h(rems(2.5))),
            )
            .child(gpui_component::scroll::Scrollbar::vertical(&self.scroll))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Airing;

    fn entry(id: i64, status: Status, progress: u32, episodes: u32) -> Entry {
        let anime = Anime { id, episodes: Some(episodes), ..Default::default() };
        Entry { anime, list: ListEntry { status, progress, score: None }, ..Default::default() }
    }

    #[test]
    fn fila_pela_metade_primeiro_depois_o_lancamento_mais_recente() {
        let now = 10 * WEEK;
        let airing_next = |mut e: Entry, at| {
            e.anime.next_airing = Some(Airing { episode: 6, airing_at: at });
            e
        };
        let entries = [
            entry(1, Status::Current, 2, 12),
            airing_next(entry(2, Status::Current, 2, 12), now + 100),
            airing_next(entry(3, Status::Repeating, 2, 12), now + 200),
            entry(4, Status::Current, 2, 12),
            entry(5, Status::Current, 2, 12),
            entry(6, Status::Current, 12, 12),
            entry(7, Status::Paused, 1, 12),
            airing_next(entry(8, Status::Current, 5, 12), now + 100),
        ];
        let positions = HashMap::from([
            ((4, 3), (600., 1440., 50)),
            ((5, 3), (100., 1440., 90)),
            ((1, 3), (1400., 1440., 99)),
            ((2, 1), (600., 1440., 99)),
        ]);
        let agenda = [Aired { episode: 3, at: now - 1, media_id: 1 }];
        let list = queue(&entries, &positions, &agenda, now);
        assert_eq!(list.iter().map(|n| n.id).collect::<Vec<_>>(), [5, 4, 1, 3, 2]);
        assert_eq!((list[0].episode, list[0].behind), (3, 10));
        assert_eq!(list[1].half.map(|h| h.1), Some(14));
        assert_eq!((list[2].half, list[3].behind), (None, 3));
        let many: Vec<_> = (0..20).map(|i| entry(i, Status::Current, 0, 1)).collect();
        assert_eq!(queue(&many, &HashMap::new(), &[], now).len(), 8);
    }

    #[test]
    fn selo_e_texto_da_semana() {
        let list = |status, progress| ListEntry { status, progress, score: None };
        assert_eq!(badge(list(Status::Current, 4), 5, true), Some(("Novo", true)));
        assert_eq!(badge(list(Status::Current, 5), 5, true), Some(("Visto", false)));
        assert_eq!(badge(list(Status::Current, 4), 5, false), None);
        assert_eq!(badge(list(Status::Planning, 0), 5, true), Some(("Planejando", false)));
        assert_eq!(when(2400, 0), "Sai em 40 min");
        assert!(when(0, 10).starts_with("Saiu às ") && when(7200, 0).starts_with("Sai às "));
    }
}
