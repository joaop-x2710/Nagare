use std::collections::{HashMap, HashSet};

use chrono::{Datelike as _, Local};
use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, rgba};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
};

use crate::{
    anilist::{self, AuthError, Change, ListEntry, Status},
    app::{Nagare, Shared},
    date,
    meta::{self, Anime, EpKey},
    nyaa::{self, Candidate},
    release,
    ui::{self, account, library::{self, LibraryView}},
};

/// A entrada da pessoa para este anime no AniList.
enum Account {
    Loading,
    SignedOut,
    Failed(SharedString),
    Ready(Option<ListEntry>),
}

#[derive(Debug, PartialEq)]
enum EpButton {
    Mark,
    MarkUpTo,
    Unmark,
}

/// Só o último visto desmarca: um clique errado num anterior apagaria vários.
fn ep_button(episode: u32, progress: u32) -> Option<EpButton> {
    if episode == progress {
        Some(EpButton::Unmark)
    } else if episode == progress + 1 {
        Some(EpButton::Mark)
    } else {
        (episode > progress).then_some(EpButton::MarkUpTo)
    }
}

fn saved_message(before: Option<ListEntry>, change: Change, after: ListEntry) -> String {
    let now = format!("Agora em {}.", after.status.label());
    match change {
        Change::Status(_) => now,
        Change::Score(_) => after.score.map_or("Nota removida.".into(), |s| format!("Nota {} salva.", library::decimal(s))),
        Change::Progress { progress, .. } => {
            let seen = before.map_or(0, |e| e.progress);
            let mut msg = if progress > seen {
                format!("Episódio {progress} marcado no AniList.")
            } else {
                format!("Episódio {seen} desmarcado no AniList.")
            };
            if before.map(|e| e.status) != Some(after.status) {
                msg = format!("{msg} {now}");
            }
            msg
        }
    }
}

/// Nenhum grupo liberado tem o episódio: o usuário escolhe um dos outros, ou nada baixa.
struct Fora {
    episode: u32,
    others: Vec<Candidate>,
    other_seasons: Vec<Candidate>,
    selected: usize,
}

pub struct EpisodesView {
    shared: Shared,
    root: WeakEntity<Nagare>,
    anime: Anime,
    titles: HashMap<u32, String>,
    keys: HashMap<u32, EpKey>,
    dates: HashMap<u32, String>,
    /// O progresso daqui conta como assistido na tela, sem ir pro banco.
    account: Account,
    score_input: Entity<InputState>,
    saving: bool,
    fetch: Option<Task<()>>,
    _sub: Subscription,
    /// De onde a pessoa veio, pro "Voltar".
    library: Option<Entity<LibraryView>>,
    watched: HashSet<u32>,
    busy: Option<u32>,
    status: Option<SharedString>,
    fora: Option<Fora>,
    task: Option<Task<()>>,
}

impl EpisodesView {
    pub fn new(
        shared: Shared,
        root: WeakEntity<Nagare>,
        anime: Anime,
        library: Option<Entity<LibraryView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (http, id) = (shared.http.clone(), anime.id);
        let fetched = shared.net(async move { meta::episode_data(&http, id).await });
        cx.spawn_in(window, async move |this, cx| {
            let data = fetched.await;
            let _ = this.update(cx, |this, cx| {
                this.titles = data.titles;
                this.keys = data.keys;
                this.dates = data.dates.into_iter().filter_map(|(n, d)| Some((n, date::air_date(&d, &Local)?))).collect();
                cx.notify();
            });
        })
        .detach();
        let watched = shared.db.watched_episodes(anime.id).into_iter().collect();
        let score_input = cx.new(|cx| InputState::new(window, cx).placeholder("Nota"));
        let _sub = cx.subscribe_in(&score_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.save_score(window, cx);
            }
        });
        let mut view = EpisodesView {
            shared,
            root,
            anime,
            titles: HashMap::new(),
            keys: HashMap::new(),
            dates: HashMap::new(),
            account: Account::Loading,
            score_input,
            saving: false,
            fetch: None,
            _sub,
            library,
            watched,
            busy: None,
            status: None,
            fora: None,
            task: None,
        };
        view.load_entry(window, cx);
        view
    }

    fn load_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.account = Account::Loading;
        let (shared, id) = (self.shared.clone(), self.anime.id);
        let read = account::read_token(cx);
        self.fetch = Some(cx.spawn_in(window, async move |this, cx| {
            let fetched = match read.await {
                Ok(token) => {
                    let http = shared.http.clone();
                    shared.net(async move { anilist::entry(&http, &token, id).await }).await
                }
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match fetched {
                    Ok(entry) => this.show_entry(entry, window, cx),
                    Err(AuthError::Invalid) => this.account = Account::SignedOut,
                    Err(AuthError::Other(msg)) => this.account = Account::Failed(msg.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_entry(&mut self, entry: Option<ListEntry>, window: &mut Window, cx: &mut Context<Self>) {
        let score = entry.and_then(|e| e.score).map(library::decimal).unwrap_or_default();
        self.score_input.update(cx, |i, cx| i.set_value(score, window, cx));
        self.account = Account::Ready(entry);
    }

    fn set_status(&mut self, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(entry) = self.account else { return };
        if entry.map(|e| e.status) != Some(status) {
            self.save(Change::Status(status), window, cx);
        }
    }

    fn save_score(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(Some(entry)) = self.account else { return };
        if self.saving {
            return;
        }
        let Some(score) = anilist::parse_score(&self.score_input.read(cx).value()) else {
            ui::toast("Digite uma nota de 0 a 10, com no máximo uma casa.", window, cx);
            return;
        };
        if score != anilist::raw_score(entry.score) {
            self.save(Change::Score(score), window, cx);
        }
    }

    fn click_episode(&mut self, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(entry) = self.account else { return };
        let change = match (ep_button(episode, entry.map_or(0, |e| e.progress)), entry) {
            (Some(EpButton::Unmark), Some(entry)) => anilist::unmark(entry),
            (Some(EpButton::Mark | EpButton::MarkUpTo), _) => anilist::mark(entry, episode, self.anime.episodes),
            _ => return,
        };
        self.save(change, window, cx);
    }

    /// Só chamar a partir de um clique (ou Enter) da pessoa: escreve na conta dela.
    fn save(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let Account::Ready(before) = self.account else { return };
        if self.saving {
            return;
        }
        self.saving = true;
        let (shared, id, library) = (self.shared.clone(), self.anime.id, self.library.clone());
        let read = account::read_token(cx);
        // Solta: sair da tela no meio não pode perder o aviso nem a atualização da lista.
        cx.spawn_in(window, async move |this, cx| {
            let saved = match read.await {
                Ok(token) => {
                    let http = shared.http.clone();
                    shared.net(async move { anilist::save(&http, &token, id, before, change).await }).await
                }
                Err(e) => Err(e),
            };
            let _ = cx.update(|window, cx| {
                match &saved {
                    Ok(after) => {
                        ui::toast_ok(saved_message(before, change, *after), window, cx);
                        if let Some(library) = &library {
                            library.update(cx, |l, cx| l.update_entry(id, *after, cx));
                        }
                    }
                    Err(AuthError::Invalid) => ui::toast("O login do AniList venceu. Entre de novo em Configurações.", window, cx),
                    Err(AuthError::Other(msg)) => ui::toast(msg.clone(), window, cx),
                }
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    match saved {
                        Ok(after) => this.show_entry(Some(after), window, cx),
                        Err(AuthError::Invalid) => this.account = Account::SignedOut,
                        // O pedido pode ter chegado mesmo sem resposta, ou a entrada mudou em outro lugar.
                        Err(AuthError::Other(_)) => this.load_entry(window, cx),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn render_account(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let muted_fg = cx.theme().muted_foreground;
        let row = div().flex().items_center().gap_3();
        let entry = match &self.account {
            Account::Loading | Account::SignedOut => return None,
            Account::Failed(msg) => {
                let retry = Button::new("entrada-tentar").ghost().small().label("Tentar de novo");
                return Some(
                    row.text_sm()
                        .text_color(muted_fg)
                        .child(msg.clone())
                        .child(retry.on_click(cx.listener(|this, _, window, cx| this.load_entry(window, cx))))
                        .into_any_element(),
                );
            }
            Account::Ready(entry) => *entry,
        };
        let current = entry.map(|e| e.status);
        let button = Button::new("status").small().label(current.map_or("Adicionar à lista", Status::label)).dropdown_caret(true);
        // O menu abre pelo invólucro mesmo com o botão desabilitado: enquanto salva, fica sem menu.
        let status = if self.saving {
            button.disabled(true).into_any_element()
        } else {
            let view = cx.weak_entity();
            button
                .dropdown_menu(move |menu, _, _| {
                    Status::ALL.into_iter().fold(menu, |menu, status| {
                        let view = view.clone();
                        menu.item(PopupMenuItem::new(status.label()).checked(current == Some(status)).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.set_status(status, window, cx));
                        }))
                    })
                })
                .into_any_element()
        };
        Some(
            row.child(status)
                .when_some(entry, |row, e| {
                    row.child(div().text_sm().text_color(muted_fg).child(library::progress_label(e.progress, self.anime.episodes)))
                        .child(div().w(px(70.)).child(Input::new(&self.score_input).small().disabled(self.saving)))
                        .child(
                            Button::new("salvar-nota")
                                .small()
                                .label("Salvar nota")
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, window, cx| this.save_score(window, cx))),
                        )
                })
                .into_any_element(),
        )
    }

    pub fn refresh_watched(&mut self, cx: &mut Context<Self>) {
        self.watched = self.shared.db.watched_episodes(self.anime.id).into_iter().collect();
        cx.notify();
    }

    /// Busca o episódio no Nyaa e toca o melhor release liberado; sem liberado, abre o diálogo.
    pub fn play(&mut self, episode: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = Some(episode);
        self.status = None;
        let (http, groups, queries) = (self.shared.http.clone(), self.shared.db.groups(), queries(&self.anime, episode));
        let ids = ids(&self.anime);
        let target = self.keys.get(&episode).copied();
        let picked = self.shared.net(async move {
            let (mut items, mut err) = (Vec::new(), None);
            let mut seen = HashSet::new();
            for q in queries {
                match nyaa::search(&http, &q).await {
                    Ok(found) => items.extend(found.into_iter().filter(|i| seen.insert(i.info_hash.clone()))),
                    Err(e) => err = Some(e),
                }
            }
            match err {
                Some(e) if items.is_empty() => Err(e),
                _ => {
                    let p = nyaa::pick(items, episode, &groups, &ids, target);
                    let auto = if p.allowed.is_empty() && !groups.is_empty() { nyaa::autoplay_fallback(&p.others, target, &ids, episode) } else { None };
                    anyhow::Ok((p, auto))
                }
            }
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match picked {
                    Err(_) => this.status = Some("Não consegui falar com o Nyaa. Tenta de novo em instantes.".into()),
                    Ok((p, _)) if !p.allowed.is_empty() => {
                        let mut all = p.allowed;
                        all.extend(p.others);
                        this.open_player(episode, all, p.other_seasons, 0, true, window, cx);
                    }
                    Ok((mut p, Some(i))) => {
                        let melhor = p.others.remove(i);
                        p.others.insert(0, melhor);
                        this.open_player(episode, p.others, p.other_seasons, 0, true, window, cx);
                    }
                    Ok((p, _)) if p.others.is_empty() => {
                        this.status = Some(format!("O Nyaa não tem o episódio {episode} ainda.").into())
                    }
                    Ok((p, _)) => {
                        this.fora = Some(Fora { episode, others: p.others, other_seasons: p.other_seasons, selected: 0 });
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_player(
        &mut self,
        episode: u32,
        releases: Vec<Candidate>,
        other_seasons: Vec<Candidate>,
        idx: usize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (anime, target) = (self.anime.clone(), self.keys.get(&episode).copied());
        let _ = self.root.update(cx, |root, cx| root.open_player(anime, episode, target, releases, other_seasons, idx, auto, window, cx));
    }

    fn baixar_mesmo_assim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.fora.take() {
            self.open_player(f.episode, f.others, f.other_seasons, f.selected, false, window, cx);
        }
    }

    fn liberar(&mut self, group: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = self.shared.db.groups();
        if !groups.iter().any(|g| g.eq_ignore_ascii_case(&group)) {
            groups.push(group);
        }
        let db = self.shared.db.clone();
        let saved = cx.background_executor().spawn(async move { db.set_groups(&groups) });
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(e) = saved {
                    ui::toast(format!("Não consegui salvar o grupo: {e}"), window, cx);
                }
                // O clique já liberou: toca mesmo se o banco falhou.
                this.baixar_mesmo_assim(window, cx);
            });
        })
        .detach();
    }
}

/// Buscas no Nyaa: romaji (como os grupos nomeiam), depois inglês, com o episódio em 2 dígitos e depois "batch".
fn queries(a: &Anime, episode: u32) -> Vec<String> {
    let titles: Vec<&String> = [Some(&a.romaji), a.english.as_ref()].into_iter().flatten().filter(|t| !t.is_empty()).collect();
    let mut q: Vec<String> = titles.iter().map(|t| format!("{t} {episode:02}")).collect();
    q.dedup();
    let mut batch: Vec<String> = titles.iter().map(|t| format!("{t} batch")).collect();
    batch.dedup();
    q.extend(batch);
    q
}

/// Identidade (título base, temporada) do anime pelos títulos romaji e inglês.
pub(crate) fn ids(a: &Anime) -> Vec<(String, u32)> {
    [Some(&a.romaji), a.english.as_ref()].into_iter().flatten().filter(|t| !t.is_empty()).map(|t| release::season_split(t)).collect()
}

/// Índices da lista na ordem de exibição: sem seeders no fim.
pub fn display_order(list: &[Candidate]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|&i| list[i].item.seeders == 0);
    order
}

fn badge(r: &release::Release) -> Option<String> {
    if r.special {
        return Some("OVA".into());
    }
    let season = r.season_ep.map(|e| e.0).or(r.season).or_else(|| r.seasons.first().copied().filter(|_| r.seasons.len() == 1));
    let part = r.part.map(|p| format!(" P{p}")).unwrap_or_default();
    match season {
        _ if r.seasons.len() > 1 => Some("PACOTE".into()),
        None if r.batch || r.implicit_pack => Some("PACOTE".into()),
        Some(n) => Some(format!("S{n}{part}")),
        None => None,
    }
}

/// Linha de release: grupo, selo de temporada, título, resolução, seeders, tamanho, selo de confiável.
pub fn release_row(c: &Candidate, selected: bool, cx: &gpui::App) -> gpui::Div {
    let t = cx.theme();
    div()
        .flex()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        .when(selected, |d| d.bg(t.accent))
        .child(div().w(px(150.)).flex_shrink_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(c.release.group.clone().unwrap_or_else(|| "sem grupo".into())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap_2()
                .overflow_hidden()
                .children(badge(&c.release).map(|b| div().flex_shrink_0().text_xs().child(b)))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(t.muted_foreground).child(if c.release.batch { format!("{} (batch)", c.release.title) } else { c.release.title.clone() })),
        )
        .child(div().w(px(60.)).flex_shrink_0().child(c.release.resolution.map_or("?".into(), |r| format!("{r}p"))))
        .child(div().w(px(100.)).flex_shrink_0().child(format!("{} seeders", c.item.seeders)))
        .child(div().w(px(80.)).flex_shrink_0().child(c.item.size.clone()))
        .child(div().w(px(80.)).flex_shrink_0().text_color(t.success).child(if c.item.trusted { "Confiável" } else { "" }))
}

impl Render for EpisodesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (muted_fg, border) = (t.muted_foreground, t.border);
        // `None` enquanto não se sabe o progresso: sem botões de marcar.
        let known = match self.account {
            Account::Ready(entry) => Some(entry.map_or(0, |e| e.progress)),
            _ => None,
        };
        let progress = known.unwrap_or(0);
        let rows = (1..=self.anime.available()).map(|ep| {
            let title = self.titles.get(&ep).cloned().unwrap_or_default();
            let busy = self.busy == Some(ep);
            div()
                .id(("ep", ep))
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .hover(|d| d.bg(rgba(0xffffff0d)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.busy.is_none() {
                        this.play(ep, window, cx);
                    }
                }))
                .child(div().w(px(40.)).text_color(muted_fg).child(format!("{ep:02}")))
                .child(div().flex_1().min_w_0().text_ellipsis().child(title))
                .child(div().w(px(90.)).flex_shrink_0().text_sm().text_color(muted_fg).children(self.dates.get(&ep).cloned()))
                .child(div().w(px(100.)).flex_shrink_0().text_sm().text_color(muted_fg).child(if busy {
                    "Procurando..."
                } else if ep <= progress || self.watched.contains(&ep) {
                    "Assistido"
                } else {
                    ""
                }))
                .children(known.map(|progress| {
                    let button = ep_button(ep, progress).map(|kind| {
                        Button::new(("marcar", ep))
                            .ghost()
                            .xsmall()
                            .label(match kind {
                                EpButton::Mark => "Marcar como visto",
                                EpButton::MarkUpTo => "Marcar até aqui",
                                EpButton::Unmark => "Desmarcar",
                            })
                            .disabled(self.saving)
                            .on_click(cx.listener(move |this, _, window, cx| this.click_episode(ep, window, cx)))
                    });
                    div().w(px(150.)).flex_shrink_0().flex().justify_end().children(button)
                }))
        });
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .child(Button::new("voltar").ghost().label("Voltar").on_click(cx.listener(|this, _, _, cx| {
                let library = this.library.clone();
                let _ = this.root.update(cx, |root, cx| root.close_episodes(library, cx));
            })))
            .child(div().text_xl().child(self.anime.title.clone()));
        let next = self.anime.next_airing.and_then(|a| {
            let when = date::date_time(a.airing_at, Local::now().year(), &Local)?;
            Some(format!("Episódio {} sai {when}", a.episode))
        });
        let next = next.or_else(|| self.anime.upcoming.then(|| "Ainda não estreou.".to_string()));
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(header)
            .children(self.render_account(cx))
            .children(next.map(|n| div().text_sm().text_color(muted_fg).child(n)))
            .children(self.status.clone().map(|s| div().text_color(muted_fg).child(s)))
            .child(div().id("episodios").flex_1().overflow_y_scroll().children(rows))
            .children(self.fora.as_ref().map(|f| self.render_fora(f, cx)))
    }
}

impl EpisodesView {
    fn render_fora(&self, f: &Fora, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let group = f.others[f.selected].release.group.clone();
        let rows = display_order(&f.others).into_iter().map(|i| {
            div()
                .id(("fora", i))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = this.fora.as_mut() {
                        f.selected = i;
                    }
                    cx.notify();
                }))
                .child(release_row(&f.others[i], i == f.selected, cx))
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000b3))
            // o fundo bloqueia o mouse: sem isso o clique no diálogo também cai na linha de episódio embaixo
            .occlude()
            .child(
                div()
                    .w(px(780.))
                    .max_h(px(520.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_6()
                    .rounded_lg()
                    .bg(t.background)
                    .border_1()
                    .border_color(t.border)
                    .child(div().text_lg().child("Nenhum grupo liberado tem esse episódio"))
                    .child(div().id("fora-lista").flex_1().overflow_y_scroll().children(rows).children((!f.other_seasons.is_empty()).then(|| {
                        Button::new("outras-temporadas").ghost().label(format!("Mostrar outras temporadas ({})", f.other_seasons.len())).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(f) = this.fora.as_mut() {
                                let outras = std::mem::take(&mut f.other_seasons);
                                f.others.extend(outras);
                            }
                            cx.notify();
                        }))
                    })))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(Button::new("cancelar").ghost().label("Cancelar").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.fora = None;
                                    cx.notify();
                                },
                            )))
                            .children(group.map(|g| {
                                Button::new("liberar").label(format!("Liberar {g}")).on_click(cx.listener(
                                    move |this, _, window, cx| this.liberar(g.clone(), window, cx),
                                ))
                            }))
                            .child(Button::new("baixar").primary().label("Baixar mesmo assim").on_click(
                                cx.listener(|this, _, window, cx| this.baixar_mesmo_assim(window, cx)),
                            )),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anime(romaji: &str, english: Option<&str>) -> Anime {
        Anime {
            id: 1,
            title: String::new(),
            romaji: romaji.into(),
            english: english.map(Into::into),
            cover: String::new(),
            episodes: None,
            next_airing: None,
            upcoming: false,
        }
    }

    #[test]
    fn busca_romaji_depois_ingles_com_dois_digitos() {
        let a = anime("Sample Show", Some("Sample Show: English"));
        assert_eq!(
            queries(&a, 5),
            ["Sample Show 05", "Sample Show: English 05", "Sample Show batch", "Sample Show: English batch"]
        );
        assert_eq!(queries(&a, 112)[..2], ["Sample Show 112", "Sample Show: English 112"]);
        assert_eq!(queries(&anime("", Some("Only English")), 1), ["Only English 01", "Only English batch"]);
        assert_eq!(queries(&anime("Same", Some("Same")), 1), ["Same 01", "Same batch"]);
    }

    #[test]
    fn botao_de_cada_episodio() {
        let buttons = |progress| (1..=5).map(|ep| ep_button(ep, progress)).collect::<Vec<_>>();
        use EpButton::*;
        assert_eq!(buttons(0), [Some(Mark), Some(MarkUpTo), Some(MarkUpTo), Some(MarkUpTo), Some(MarkUpTo)]);
        assert_eq!(buttons(3), [None, None, Some(Unmark), Some(Mark), Some(MarkUpTo)]);
        assert_eq!(buttons(5), [None, None, None, None, Some(Unmark)]);
    }

    #[test]
    fn avisos_depois_de_salvar() {
        let have = |status, progress, score| ListEntry { status, progress, score };
        let watching = have(Status::Current, 4, None);
        let five = Change::Progress { progress: 5, status: Status::Current };
        assert_eq!(saved_message(Some(watching), five, have(Status::Current, 5, None)), "Episódio 5 marcado no AniList.");
        assert_eq!(saved_message(None, five, have(Status::Current, 5, None)), "Episódio 5 marcado no AniList. Agora em Assistindo.");
        let three = Change::Progress { progress: 3, status: Status::Current };
        assert_eq!(saved_message(Some(watching), three, have(Status::Current, 3, None)), "Episódio 4 desmarcado no AniList.");
        let paused = Change::Status(Status::Paused);
        assert_eq!(saved_message(Some(watching), paused, have(Status::Paused, 4, None)), "Agora em Pausados.");
        assert_eq!(saved_message(Some(watching), Change::Score(85), have(Status::Current, 4, Some(8.5))), "Nota 8,5 salva.");
        assert_eq!(saved_message(Some(watching), Change::Score(0), watching), "Nota removida.");
    }

    #[test]
    fn identidade_do_anime() {
        let a = anime("Demo:Test kara Sample Story", Some("Demo:TEST -Sample Life-"));
        assert_eq!(ids(&a).len(), 2);
        assert_eq!(ids(&a)[0], release::season_split("Demo Test kara Sample Story"));
        let u = ids(&anime("Example Remake (2022)", None));
        assert_eq!(u[0], release::season_split(&release::parse("[GroupA] Example Remake (2022) - 05 (1080p)").title));
    }
}
