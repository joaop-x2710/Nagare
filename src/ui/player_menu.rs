use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Pixels, SharedString, Stateful, Window, div, prelude::*, px, rems, white,
};

use super::{
    art, icon,
    player_bar::{big, button, open_button},
    player_panel::{PANEL_GAP, Panel},
    player_view::PlayerView,
    shape, shell,
    theme::{self, Paleta},
};
use crate::{
    player::{
        mpv::{Mpv, State, Track, TrackKind},
        quality::{self, Mode, Net, Recipe},
        subs::{self, Look, Size},
    },
    skip::{self, Skips},
    torrent::Stats,
};

const ROUNDED: &str = "Rounded Mplus 1c";
const SETTLE: Duration = Duration::from_millis(500);
const ABOVE_BAR: f64 = 9.25;
const AHEAD: i32 = 85;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Menu {
    Quality,
    Tracks,
    More,
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Jump {
    Opening(f64),
    Ahead,
}

#[derive(Default)]
pub(super) enum Online {
    #[default]
    NotAsked,
    Asking,
    Done(Skips),
}

fn jump_button(opening: Option<(f64, f64)>, answered: bool, time: f64, bar: bool) -> Option<Jump> {
    match opening {
        Some((start, end)) => (time >= start && time < end - 2.).then_some(Jump::Opening(end)),
        None => (answered && bar && time < 300.).then_some(Jump::Ahead),
    }
}

/// `sub-pos` que deixa a base da legenda a `target` pixels do fundo. `area` é o que o mpv usa para posicionar,
/// `below` a faixa preta embaixo dela e `margin` a margem da legenda, em 1/720 da área.
fn sub_pos(target: f64, area: f64, below: f64, margin: f64) -> i64 {
    let margin = margin / 720. * area;
    let need = target - below - margin;
    if need <= 0. || area <= margin {
        return 100;
    }
    // o sub-pos anda em proporção do que sobra acima da margem
    (100. - (need * 100. / (area - margin)).ceil()).max(0.) as i64
}

fn language(code: &str) -> Option<&'static str> {
    let code = code.to_lowercase();
    if code == "pt-pt" {
        return Some("Português (Portugal)");
    }
    Some(match code.split(['-', '_']).next().unwrap_or_default() {
        "jpn" | "ja" | "jp" => "Japonês",
        "por" | "pt" | "ptb" | "pob" => "Português (Brasil)",
        "eng" | "en" | "enm" => "Inglês",
        "spa" | "es" => "Espanhol",
        "fre" | "fra" | "fr" => "Francês",
        "ger" | "deu" | "de" => "Alemão",
        "ita" | "it" => "Italiano",
        "rus" | "ru" => "Russo",
        "chi" | "zho" | "zh" => "Chinês",
        "kor" | "ko" => "Coreano",
        "ara" | "ar" => "Árabe",
        _ => return None,
    })
}

fn track_name(track: &Track) -> String {
    match &track.lang {
        Some(code) => language(code).map_or_else(|| code.clone(), str::to_owned),
        None => format!("Faixa {}", track.id),
    }
}

fn audio_detail(track: &Track) -> String {
    let codec = track.codec.as_deref().map(|c| match c {
        "eac3" => "E-AC-3".to_owned(),
        "ac3" => "AC-3".to_owned(),
        "opus" => "Opus".to_owned(),
        "vorbis" => "Vorbis".to_owned(),
        "truehd" => "TrueHD".to_owned(),
        other => other.to_uppercase(),
    });
    let channels = track.channels.map(|n| match n {
        1 => "mono".to_owned(),
        2 => "estéreo".to_owned(),
        6 => "5.1".to_owned(),
        8 => "7.1".to_owned(),
        n => format!("{n} canais"),
    });
    codec.into_iter().chain(channels).collect::<Vec<_>>().join(", ")
}

fn selected(tracks: &[Track], kind: TrackKind) -> Option<&Track> {
    tracks.iter().find(|t| t.kind == kind && t.selected)
}

fn is_ass(tracks: &[Track]) -> bool {
    selected(tracks, TrackKind::Sub).is_some_and(|t| matches!(t.codec.as_deref(), Some("ass" | "ssa")))
}

fn recipe_name(recipe: Recipe) -> &'static str {
    match recipe {
        Recipe::Original => "Original",
        Recipe::A => "Nítido",
        Recipe::B => "Suave",
        Recipe::C | Recipe::CA => "Limpo",
        Recipe::AA => "Restaurado",
    }
}

/// O nome no botão; antes de o vídeo abrir só o Automático ainda não sabe o que vai usar.
fn shown_name(mode: Mode, current: Option<Recipe>) -> &'static str {
    match (current, mode) {
        (Some(recipe), _) => recipe_name(recipe),
        (None, Mode::Auto) => "Automático",
        (None, Mode::Original) => "Original",
        (None, Mode::Soft) => "Suave",
        (None, Mode::Sharp) => "Nítido",
    }
}

fn downloaded_line(st: Option<&Stats>, complete: bool) -> Option<String> {
    let st = st.filter(|st| !complete && st.total > 0 && st.downloaded < st.total)?;
    let mbs = format!("{:.1}", st.down_bps as f64 / 1_000_000.).replace('.', ",");
    Some(format!("Baixado: {}%, a {mbs} MB por segundo", st.downloaded * 100 / st.total))
}

/// O mpv guarda `aid` e `sid` entre arquivos.
pub(super) fn prepare(mpv: &Mpv, volume: u8, audio: Option<&str>, sub: Option<&str>, look: Look, size: Size) -> anyhow::Result<()> {
    let order = |first: Option<&str>, rest: &str| match first.filter(|l| *l != "no") {
        Some(l) => format!("{l},{rest}"),
        None => rest.to_owned(),
    };
    let set = |name: &str, value: &str| mpv.command(&["set", name, value]).map(drop);
    set("volume", &volume.to_string())?;
    set("alang", &order(audio, "ja,jpn,jp"))?;
    set("slang", &order(sub, "pt-BR,pt,por,pob,en,eng"))?;
    set("aid", "auto")?;
    set("sid", if sub == Some("no") { "no" } else { "auto" })?;
    for (name, value) in subs::options(look, size) {
        set(name, &value)?;
    }
    Ok(())
}

impl PlayerView {
    fn store(&self, key: &'static str, value: String, cx: &mut Context<Self>) {
        let db = self.shared.db.clone();
        // shortcut: falha ao gravar só perde a preferência
        cx.background_executor().spawn(async move { db.set_setting(key, &value) }).detach();
    }

    fn year(&self) -> Option<i32> {
        self.anime.start.and_then(|d| d.year)
    }

    fn video_size(state: &State) -> Option<(u32, u32)> {
        let (w, h) = (state.dwidth?, state.dheight?);
        (w > 0 && h > 0).then_some((w as u32, h as u32))
    }

    fn current_recipe(&self) -> Option<Recipe> {
        let (w, h) = Self::video_size(&self.state)?;
        Some(quality::recipe(self.mode, w, h, self.year()))
    }

    pub(super) fn apply_quality(&mut self) {
        let Some(mpv) = &self.mpv else { return };
        let (Some((w, h)), Some(osd)) = (Self::video_size(&self.state), self.state.osd) else { return };
        if self.osd_seen.is_none_or(|(seen, _)| seen != osd) {
            self.osd_seen = Some((osd, Instant::now()));
        }
        let (aw, ah) = (osd.w - osd.ml - osd.mr, osd.h - osd.mt - osd.mb);
        if aw <= 0 || ah <= 0 {
            return;
        }
        let scale = (aw as f64 / f64::from(w)).min(ah as f64 / f64::from(h));
        let files = quality::files(quality::recipe(self.mode, w, h, self.year()), Net::Large, scale);
        if self.shaders.as_ref() == Some(&files) {
            return;
        }
        // arrastando a borda da janela: espera parar
        if self.shaders.is_some() && self.osd_seen.is_some_and(|(_, at)| at.elapsed() < SETTLE) {
            return;
        }
        let dir = self.shared.dir.join("shaders");
        if files.is_empty() {
            mpv.send(&["change-list", "glsl-shaders", "clr", ""]);
        } else {
            let list: Vec<_> = files.iter().map(|f| dir.join(f).display().to_string()).collect();
            mpv.send(&["change-list", "glsl-shaders", "set", &list.join(";")]);
        }
        // com Anime4K as duas ligadas escurecem as partes escuras: o Clamp roda depois de o mpv mudar a escala da cor
        mpv.send(&["set", "sigmoid-upscaling", if files.is_empty() { "yes" } else { "no" }]);
        mpv.send(&["set", "linear-upscaling", "no"]);
        self.shaders = Some(files);
    }

    pub(super) fn apply_sub_pos(&mut self, bar: bool, window: &Window) {
        let (Some(mpv), Some(osd)) = (&self.mpv, self.state.osd) else { return };
        let pos = if bar {
            let target = ABOVE_BAR * f64::from(f32::from(self.rem)) * f64::from(window.scale_factor());
            // ASS como veio: o mpv posiciona dentro do vídeo, com a margem do próprio arquivo
            if self.look == Look::File && is_ass(&self.state.tracks) {
                sub_pos(target, (osd.h - osd.mt - osd.mb) as f64, osd.mb as f64, 0.)
            } else {
                sub_pos(target, osd.h as f64, 0., 30.)
            }
        } else {
            100
        };
        if self.sub_pos != Some(pos) {
            self.sub_pos = Some(pos);
            mpv.send(&["set", "sub-pos", &pos.to_string()]);
        }
    }

    pub(super) fn skips(&self) -> Skips {
        let chapters: Vec<_> = self.state.chapters.iter().map(|c| (c.time, c.title.clone())).collect();
        let mut skips = skip::from_chapters(&chapters, self.state.duration.unwrap_or(0.));
        if let Online::Done(online) = &self.online {
            skips.opening = skips.opening.or(online.opening);
            skips.ending = skips.ending.or(online.ending);
        }
        skips
    }

    pub(super) fn ask_online(&mut self, cx: &mut Context<Self>) {
        // as faixas chegam depois dos capítulos: com elas, o que não veio não vem
        let ready = self.state.time.is_some() && !self.state.tracks.is_empty();
        let Some(duration) = self.state.duration.filter(|_| ready && matches!(self.online, Online::NotAsked)) else { return };
        let skips = self.skips();
        if skips.opening.is_some() && skips.ending.is_some() {
            self.online = Online::Done(Skips::default());
            return;
        }
        let mal = self.episodes.as_ref().and_then(|e| e.read(cx).mal_id());
        // na demonstração os vídeos são inventados: o AniSkip não pode receber isso
        let Some(mal) = mal.filter(|_| !self.shared.demo && self.shared.db.aniskip()) else {
            self.online = Online::Done(Skips::default());
            return;
        };
        self.online = Online::Asking;
        let (http, episode) = (self.shared.http.clone(), self.episode);
        let fetched = self.shared.net(async move { skip::fetch(&http, mal, episode, duration).await });
        cx.spawn(async move |this, cx| {
            let found = fetched.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                // já pode ser outro episódio
                if this.episode == episode {
                    this.online = Online::Done(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn jump(&self, bar: bool) -> Option<Jump> {
        // num pulo o `time-pos` some por um instante, e zero cairia nos primeiros 5 minutos
        if self.state.time.is_none() || self.ended || self.wait().is_some() {
            return None;
        }
        let answered = matches!(self.online, Online::Done(_)) && self.state.duration.is_some();
        jump_button(self.skips().opening, answered, self.shown_time(), bar)
    }

    pub(super) fn do_jump(&mut self, jump: Jump, cx: &mut Context<Self>) {
        match jump {
            Jump::Opening(end) => self.seek_to(end, cx),
            Jump::Ahead => self.skip(AHEAD, cx),
        }
    }

    pub(super) fn card(&self, cx: &Context<Self>) -> bool {
        let inside = self.skips().ending.is_some_and(|(start, _)| self.shown_time() >= start);
        let (ask, has_next) = self.offer(cx);
        inside && !self.card_closed && (ask || has_next) && !self.ended && self.wait().is_none()
    }

    pub(super) fn rearm_card(&mut self) {
        if self.state.time.is_some() && self.skips().ending.is_some_and(|(start, _)| self.shown_time() < start) {
            self.card_closed = false;
        }
    }

    pub(super) fn open_menu(&mut self, menu: Menu, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            self.drop_layers(window, cx);
        }
        // aberto pelo mouse o foco volta para o player, não para o botão
        if self.menu.is_none() {
            self.menu_return = window.focused(cx).filter(|_| keyboard);
        }
        self.menu = Some(menu);
        if keyboard {
            let tracks = &self.state.tracks;
            self.menu_start = match menu {
                Menu::Quality => Mode::ALL.iter().position(|&m| m == self.mode).unwrap_or(0),
                Menu::Tracks => tracks.iter().filter(|t| t.kind == TrackKind::Audio).position(|t| t.selected).unwrap_or(0),
                Menu::More | Menu::Keys => 0,
            };
            let to = if menu == Menu::Keys { &self.menu_box } else { &self.menu_focus };
            window.focus(to, cx);
        }
        self.bar.poke();
        cx.notify();
    }

    /// Esc ou o próprio botão: o foco volta para onde estava.
    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.menu_return.take();
        self.drop_layers(window, cx);
        if let Some(back) = back {
            window.focus(&back, cx);
        }
    }

    /// Menu e painel somem só por aqui: o foco não pode ficar num elemento que deixou de existir.
    pub(super) fn drop_layers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_none() && self.panel.is_none() {
            return;
        }
        if self.panel.take().is_some()
            && std::mem::take(&mut self.paused_by_panel)
            && let Some(mpv) = &self.mpv
        {
            mpv.send(&["set", "pause", "no"]);
        }
        (self.menu, self.menu_return) = (None, None);
        window.focus(&self.focus, cx);
        self.bar.poke();
        cx.notify();
    }

    pub(super) fn toggle_menu(&mut self, menu: Menu, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        // o mesmo clique que fechou o menu por fora não o reabre
        if !keyboard && self.dismissed.take() == Some(menu) {
            return;
        }
        if self.menu == Some(menu) { self.close_menu(window, cx) } else { self.open_menu(menu, keyboard, window, cx) }
    }

    pub(super) fn menu_button(&self, menu: Menu, id: &'static str, tip: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let base = if self.menu == Some(menu) { open_button(id, tip, cx) } else { button(id, tip, cx) };
        base.on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.toggle_menu(menu, matches!(e, ClickEvent::Keyboard(_)), window, cx)
            }))
    }

    pub(super) fn quality_button(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = shown_name(self.mode, self.current_recipe());
        self.menu_button(Menu::Quality, "qualidade", "Qualidade da imagem", cx)
            .when(!narrow, |d| d.w_auto().px(rems(1.)).gap(rems(0.5)))
            .font_weight(FontWeight::SEMIBOLD)
            .child(big("sparkles"))
            .children((!narrow).then_some(name))
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.store("qualidade", mode.key().into(), cx);
        self.apply_quality();
        cx.notify();
    }

    fn set_track(&mut self, kind: TrackKind, id: Option<i64>, cx: &mut Context<Self>) {
        let Some(mpv) = &self.mpv else { return };
        let (prop, key) = match kind {
            TrackKind::Audio => ("aid", "audio"),
            TrackKind::Sub => ("sid", "legenda"),
        };
        mpv.send(&["set", prop, &id.map_or_else(|| "no".into(), |id| id.to_string())]);
        // faixa sem idioma não vira preferência: não há como reconhecê-la no próximo vídeo
        let lang = match id {
            Some(id) => self.state.tracks.iter().find(|t| t.kind == kind && t.id == id).and_then(|t| t.lang.clone()),
            None => Some("no".into()),
        };
        if let Some(lang) = lang {
            self.store(key, lang, cx);
        }
        cx.notify();
    }

    fn set_style(&mut self, look: Look, size: Size, cx: &mut Context<Self>) {
        (self.look, self.size) = (look, size);
        if let Some(mpv) = &self.mpv {
            for (name, value) in subs::options(look, size) {
                mpv.send(&["set", name, &value]);
            }
        }
        self.store("legenda_estilo", look.key().into(), cx);
        self.store("legenda_tamanho", size.key().into(), cx);
        cx.notify();
    }

    fn option(
        &self,
        id: (&'static str, usize),
        index: usize,
        checked: Option<bool>,
        lead: Option<&str>,
        name: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = Paleta::get(cx);
        let name = name.into();
        let mark = checked.map(|on| {
            let check = icon("check").size(rems(1.15)).text_color(p.acento);
            div().flex_shrink_0().w(rems(1.15)).when(on, |d| d.child(check))
        });
        shell::item(id, rems(0.9), cx)
            .when(index == self.menu_start, |d| d.track_focus(&self.menu_focus))
            .aria_label(name.clone())
            .aria_selected(checked == Some(true))
            .flex()
            .items_center()
            .gap(rems(0.75))
            .px(rems(0.625))
            .py(rems(0.45))
            .hover(|d| d.bg(p.alto))
            .children(mark)
            .children(lead.map(|n| icon(n).size(rems(1.15)).text_color(p.suave)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .children(detail.map(|d| div().text_size(rems(0.875)).text_color(p.suave).child(d))),
            )
    }

    fn heading(text: &'static str) -> Div {
        div().px(rems(0.75)).pt(rems(0.35)).pb(rems(0.5)).font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.05)).child(text)
    }

    fn quality_menu(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let size = Self::video_size(&self.state);
        let auto = match size {
            Some((w, h)) => {
                let name = recipe_name(quality::auto(w, h, self.year()));
                format!("{name} neste vídeo, que é {}p", quality::class(w, h))
            }
            None => "Escolhe pela resolução do vídeo".into(),
        };
        let options = [
            (Mode::Auto, "Automático", auto),
            (Mode::Original, "Original", "Como veio no arquivo".into()),
            (Mode::Soft, "Suave", "Limpa a imagem e mexe pouco no traço".into()),
            (Mode::Sharp, "Nítido", "Refaz as linhas e tira o borrado".into()),
        ];
        let mut items = vec![Self::heading("Qualidade da imagem").into_any_element()];
        for (i, (mode, name, detail)) in options.into_iter().enumerate() {
            let row = self.option(("qualidade", i), i, Some(self.mode == mode), None, name, Some(detail), cx);
            items.push(row.on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx))).into_any_element());
        }
        items
    }

    fn track_column(&self, kind: TrackKind, cx: &mut Context<Self>) -> Div {
        let (title, group) = match kind {
            TrackKind::Audio => ("Áudio", "audio"),
            TrackKind::Sub => ("Legenda", "faixa"),
        };
        let tracks: Vec<_> = self.state.tracks.iter().filter(|t| t.kind == kind).cloned().collect();
        let mut column = div().flex().flex_col().child(Self::heading(title));
        if kind == TrackKind::Sub {
            let off = !tracks.iter().any(|t| t.selected);
            let row = self.option((group, 0), usize::MAX, Some(off), None, "Desligada", Some("Sem texto na tela".into()), cx);
            column = column.child(row.on_click(cx.listener(|this, _, _, cx| this.set_track(TrackKind::Sub, None, cx))));
        }
        for (i, track) in tracks.iter().enumerate() {
            let detail = match kind {
                TrackKind::Audio => Some(audio_detail(track)).filter(|d| !d.is_empty()),
                TrackKind::Sub => track.title.clone(),
            };
            let id = track.id;
            // só a coluna do áudio recebe o foco de quem abre pelo teclado
            let index = if kind == TrackKind::Audio { i } else { usize::MAX };
            let row = self.option((group, i + 1), index, Some(track.selected), None, track_name(track), detail, cx);
            column = column.child(row.on_click(cx.listener(move |this, _, _, cx| this.set_track(kind, Some(id), cx))));
        }
        column
    }

    fn style_card(&self, look: Look, checked: bool, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Paleta::get(cx);
        let (i, name, detail): (usize, _, _) = match look {
            Look::Nagare | Look::File => (0, "Nagare", "Contorno preto"),
            Look::Shadow => (1, "Sombra", "Como na Netflix"),
            Look::Box => (2, "Caixa", "Como no Prime"),
        };
        let text = |dx: f32, dy: f32, color: gpui::Hsla| {
            div()
                .absolute()
                .inset_0()
                .left(rems(dx))
                .top(rems(dy))
                .flex()
                .items_center()
                .justify_center()
                .text_color(color)
                .child("Aa")
        };
        let sample = div().relative().h(rems(4.2)).text_size(rems(1.3));
        let url = self.episodes.as_ref().and_then(|e| e.read(cx).episode_art(self.episode).0).unwrap_or_default();
        let color = theme::tinta(self.anime.color.as_deref());
        let picture = art::picture(&self.shared.art, &url, color, rems(8.3), rems(4.2), rems(0.9), window, cx);
        let sample = sample.child(div().absolute().inset_0().overflow_hidden().child(picture));
        let sample = match look {
            Look::Nagare | Look::File => {
                let edge = [(-1., -1.), (0., -1.), (1., -1.), (-1., 0.), (1., 0.), (-1., 1.), (0., 1.), (1., 1.)];
                sample
                    .font_family("Trebuchet MS")
                    .font_weight(FontWeight::BOLD)
                    .children(edge.map(|(x, y): (f32, f32)| text(x * 0.12, y * 0.12, gpui::black())))
                    .child(text(0., 0., white()))
            }
            Look::Shadow => sample.font_family("Arial").child(text(0.08, 0.12, gpui::black())).child(text(0., 0., white())),
            Look::Box => sample.font_family("Arial").child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().px(rems(0.4)).bg(gpui::black().opacity(0.8)).text_color(white()).child("Aa")),
            ),
        };
        shell::item(("estilo", i), rems(1.), cx)
            .aria_label(name)
            .aria_selected(checked)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.alto)
            .text_size(rems(0.85))
            .when(checked, |d| d.border_color(p.acento))
            .on_click(cx.listener(move |this, _, _, cx| this.set_style(look, this.size, cx)))
            .child(sample)
            .child(
                div()
                    .px(rems(0.6))
                    .pt(rems(0.4))
                    .pb(rems(0.5))
                    .line_height(rems(1.06))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().text_size(rems(0.8)).text_color(p.suave).child(detail)),
            )
    }

    fn tracks_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = Paleta::get(cx);
        let columns = div()
            .flex()
            .items_start()
            .gap(rems(0.5))
            .child(self.track_column(TrackKind::Audio, cx).w(rems(11.5)).flex_shrink_0())
            .child(self.track_column(TrackKind::Sub, cx).flex_1().min_w_0());
        let mut items = vec![columns.into_any_element(), rule(&p).into_any_element()];
        items.push(Self::heading("Aparência da legenda").into_any_element());
        let ass = is_ass(&self.state.tracks);
        if ass {
            let row = self.option(("arquivo", 0), usize::MAX, Some(self.look == Look::File), None, "Como veio no arquivo", None, cx);
            let row = row.on_click(cx.listener(|this, _, _, cx| this.set_style(Look::File, this.size, cx)));
            items.push(row.into_any_element());
        }
        // fora do ASS, "como veio" e Nagare são o mesmo desenho
        let shown = if self.look == Look::File && !ass { Look::Nagare } else { self.look };
        let cards = [Look::Nagare, Look::Shadow, Look::Box].map(|look| self.style_card(look, shown == look, window, cx));
        items.push(div().flex().gap(rems(0.5)).px(rems(0.75)).pt(rems(0.25)).children(cards).into_any_element());
        let sizes = Size::ALL.into_iter().zip(["Pequena", "Média", "Grande"]).enumerate().map(|(i, (size, name))| {
            let on = self.size == size;
            shell::item(("tamanho", i), rems(1.5), cx)
                .aria_label(name)
                .aria_selected(on)
                .flex_1()
                .flex()
                .justify_center()
                .py(rems(0.2))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(rems(0.9))
                .text_color(if on { p.escuro } else { p.suave })
                .when(on, |d| d.bg(p.texto))
                .on_click(cx.listener(move |this, _, _, cx| this.set_style(this.look, size, cx)))
                .child(name)
        });
        let segments = div().flex().mt(rems(0.75)).mx(rems(0.75)).mb(rems(0.25)).p(rems(0.2)).rounded_full().bg(p.alto);
        items.push(segments.children(sizes).into_any_element());
        items
    }

    fn more_menu(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = Paleta::get(cx);
        let mut items = Vec::new();
        let mut index = 0;
        if self.can_swap() {
            let detail = self.releases.get(self.current).map(|c| {
                let who = if c.item.seeders == 1 { "pessoa" } else { "pessoas" };
                let resolution = c.release.resolution.map(|r| format!("{r}p"));
                let seeders = format!("{} {who} enviando", c.item.seeders);
                c.release.group.clone().into_iter().chain(resolution).chain([seeders]).collect::<Vec<_>>().join(", ")
            });
            let row = self.option(("mais", 0), index, None, Some("layers"), "Trocar release", detail, cx);
            let row = row.on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.open_panel(Panel::Releases, matches!(e, ClickEvent::Keyboard(_)), window, cx)
            }));
            items.push(row.into_any_element());
            index += 1;
        }
        let keys = self.option(("mais", 1), index, None, Some("keyboard"), "Atalhos do teclado", None, cx);
        let keys = keys.child(div().text_size(rems(0.85)).text_color(p.suave).child("?"));
        items.push(
            keys.on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                this.open_menu(Menu::Keys, matches!(e, ClickEvent::Keyboard(_)), window, cx)
            }))
            .into_any_element(),
        );
        if let Some(line) = self.downloaded() {
            items.push(rule(&p).into_any_element());
            items.push(div().px(rems(0.75)).py(rems(0.35)).text_size(rems(0.875)).text_color(p.suave).child(line).into_any_element());
        }
        items
    }

    pub(super) fn downloaded(&self) -> Option<String> {
        downloaded_line(self.stats.as_ref(), self.complete)
    }

    fn keys_menu(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = Paleta::get(cx);
        let table = [
            ("Espaço", "Tocar ou pausar"),
            ("← →", "Voltar ou avançar 10 segundos"),
            (", .", "Voltar ou avançar um quadro"),
            ("↑ ↓", "Volume"),
            ("M", "Tirar o som"),
            ("S", "Pular abertura, ou avançar 1 min 25 s"),
            ("N", "Próximo episódio"),
            ("E", "Episódios"),
            ("C", "Áudio e legenda"),
            ("?", "Atalhos do teclado"),
            ("F", "Tela cheia"),
            ("Esc", "Fechar o menu ou sair da tela cheia"),
        ];
        let rows = table.map(|(key, what)| {
            div()
                .flex()
                .gap(rems(1.25))
                .px(rems(0.75))
                .py(rems(0.22))
                .text_size(rems(0.95))
                .child(div().w(rems(3.75)).flex_shrink_0().font_weight(FontWeight::SEMIBOLD).child(key))
                .child(div().flex_1().min_w_0().text_color(p.suave).child(what))
                .into_any_element()
        });
        std::iter::once(Self::heading("Atalhos do teclado").into_any_element()).chain(rows).collect()
    }

    pub(super) fn menu_layer(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu?;
        let p = Paleta::get(cx);
        let (width, items) = match menu {
            Menu::Quality => (23., self.quality_menu(cx)),
            Menu::Tracks => (29., self.tracks_menu(window, cx)),
            Menu::More => (21., self.more_menu(cx)),
            Menu::Keys => (25., self.keys_menu(cx)),
        };
        let content = div().track_focus(&self.menu_box).flex().flex_col().p(rems(0.75)).children(items);
        let tall = window.viewport_size().height - Pixels::from(8. * f32::from(self.rem));
        Some(
            div()
                .id(("menu", menu as usize))
                .absolute()
                .right(rems(1.125))
                .bottom(rems(6.4))
                .w(rems(width))
                .max_h(tall)
                .overflow_y_scroll()
                .occlude()
                .rounded(rems(1.5))
                .bg(p.cartao)
                .border_1()
                .border_color(p.linha)
                .text_color(p.texto)
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.dismissed = this.menu;
                    this.drop_layers(window, cx);
                }))
                .child(shell::arrows(content, self.menu_box.clone()))
                .into_any_element(),
        )
    }

    pub(super) fn corner(&self, bar: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let right = if self.panel.is_some() { self.side() + PANEL_GAP } else { 1.5 };
        // na linha do tempo o botão taparia a miniatura
        if self.bar.pointing() {
            return None;
        }
        let at = div().absolute().right(rems(right)).bottom(rems(if bar { 7.75 } else { 2. })).occlude();
        if self.card(cx) {
            return Some(at.child(self.next_card(window, cx)).into_any_element());
        }
        let jump = self.jump(bar)?;
        let p = Paleta::get(cx);
        let (label, color, text) = match jump {
            Jump::Opening(_) => ("Pular abertura", p.texto, p.escuro),
            // o `--cartao` do protótipo a 78%: aparece sobre o vídeo sem chamar atenção
            Jump::Ahead => ("Avançar 1 min 25 s", gpui::rgb(0x0e0e10).into(), white()),
        };
        let color = if jump == Jump::Ahead { color.opacity(0.78) } else { color };
        let pill = shell::item("pular", rems(1.5), cx)
            .h(rems(2.75))
            .px(rems(1.35))
            .rounded(px(999.))
            .flex()
            .items_center()
            .gap(rems(0.6))
            .whitespace_nowrap()
            .font_weight(FontWeight::SEMIBOLD)
            .bg(color)
            .text_color(text)
            .on_click(cx.listener(move |this, _, _, cx| this.do_jump(jump, cx)))
            .child(label)
            .child(icon("fast-forward").size(rems(1.15)).text_color(text));
        Some(at.child(pill).into_any_element())
    }

    fn next_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = Paleta::get(cx);
        let (ask, has_next) = self.offer(cx);
        let (n, next) = (self.episode, self.episode + 1);
        let tall = |b: gpui_component::button::Button| b.h(rems(2.75)).px(rems(1.35));
        let mut actions = Vec::new();
        if ask && has_next {
            let follow = shape::primary("cartao-marcar-ver", cx).label(format!("Marcar e ver o {next}"));
            actions.push(tall(follow.on_click(cx.listener(|this, _, window, cx| {
                this.mark_seen(window, cx);
                this.next_episode(window, cx);
            }))));
        }
        if ask {
            let only = if has_next {
                shape::ghost("cartao-so-marcar", cx).label("Só marcar")
            } else {
                shape::primary("cartao-so-marcar", cx).label("Marcar como visto")
            };
            actions.push(tall(only.on_click(cx.listener(|this, _, window, cx| {
                this.mark_seen(window, cx);
                this.card_closed = true;
                cx.notify();
            }))));
        } else if has_next {
            let follow = shape::primary("cartao-ver", cx).label(format!("Ver o {next}"));
            actions.push(tall(follow.on_click(cx.listener(|this, _, window, cx| this.next_episode(window, cx)))));
        }
        // sem próximo, o cartão fala do episódio que está acabando
        let shown = if has_next { next } else { n };
        let (image, name) = self.episodes.as_ref().map(|e| e.read(cx).episode_art(shown)).unwrap_or_default();
        let color = theme::tinta(self.anime.color.as_deref());
        let url = image.unwrap_or_default();
        let picture = art::picture(&self.shared.art, &url, color, rems(10.5), rems(5.9), rems(0.9), window, cx);
        let close = button("cartao-fechar", "Fechar", cx)
            .absolute()
            .top(rems(0.5))
            .right(rems(0.5))
            .size(rems(2.25))
            .on_click(cx.listener(|this, _, _, cx| {
                this.card_closed = true;
                cx.notify();
            }))
            .child(icon("x").size(rems(1.1)));
        let text = div()
            .flex_1()
            .min_w_0()
            .pt(rems(0.35))
            .child(
                div()
                    .pr(rems(2.))
                    .font_family(ROUNDED)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_size(rems(1.1))
                    .child(format!("Episódio {shown}")),
            )
            .children(name.map(|t| div().pr(rems(2.)).text_size(rems(0.95)).text_color(p.suave).child(t)));
        // com o painel numa janela pequena o cartão encolhe para o que sobra
        let room = f32::from(window.viewport_size().width) / f32::from(self.rem) - self.side() - 3.;
        div()
            .relative()
            .w(rems(room.min(29.)))
            .p(rems(0.85))
            .rounded(rems(1.5))
            .bg(p.cartao)
            .border_1()
            .border_color(p.linha)
            .text_color(p.texto)
            .child(div().flex().gap(rems(1.)).child(picture).child(text))
            .child(div().flex().gap(rems(0.4)).pt(rems(0.85)).children(actions))
            .child(close)
    }
}

fn rule(p: &Paleta) -> Div {
    div().h(px(1.)).mx(rems(0.75)).my(rems(0.5)).bg(p.linha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(lang: Option<&str>, codec: &str, channels: Option<i64>) -> Track {
        Track { id: 3, kind: TrackKind::Audio, lang: lang.map(Into::into), title: None, codec: Some(codec.into()), channels, selected: false }
    }

    #[test]
    fn nomes_das_faixas() {
        for (code, name) in [("jpn", "Japonês"), ("ja", "Japonês"), ("pt-BR", "Português (Brasil)"), ("pob", "Português (Brasil)")] {
            assert_eq!(track_name(&track(Some(code), "aac", None)), name, "{code}");
        }
        assert_eq!(track_name(&track(Some("eng"), "aac", None)), "Inglês");
        assert_eq!(track_name(&track(Some("es-419"), "aac", None)), "Espanhol");
        assert_eq!(track_name(&track(Some("tha"), "aac", None)), "tha");
        assert_eq!(track_name(&track(None, "aac", None)), "Faixa 3");
        assert_eq!(audio_detail(&track(None, "aac", Some(2))), "AAC, estéreo");
        assert_eq!(audio_detail(&track(None, "eac3", Some(6))), "E-AC-3, 5.1");
        assert_eq!(audio_detail(&track(None, "flac", None)), "FLAC");
    }

    #[test]
    fn botao_de_pular() {
        let opening = Some((60., 150.));
        assert_eq!(jump_button(opening, false, 60., false), Some(Jump::Opening(150.)));
        assert_eq!(jump_button(opening, true, 147.9, true), Some(Jump::Opening(150.)));
        assert_eq!(jump_button(opening, true, 148., true), None);
        assert_eq!(jump_button(opening, true, 59., true), None);
        assert_eq!(jump_button(None, true, 10., true), Some(Jump::Ahead));
        assert_eq!(jump_button(None, true, 10., false), None);
        assert_eq!(jump_button(None, false, 10., true), None);
        assert_eq!(jump_button(None, true, 300., true), None);
    }

    #[test]
    fn a_legenda_sobe_o_que_falta() {
        // 9.25rem de 16 px numa janela de 900 px: a margem (37,5 px) já cobre parte
        assert_eq!(sub_pos(148., 900., 0., 30.), 87);
        assert_eq!(sub_pos(30., 900., 0., 30.), 100);
        // a faixa preta embaixo já afasta o ASS posicionado dentro do vídeo
        assert_eq!(sub_pos(148., 800., 160., 0.), 100);
        assert_eq!(sub_pos(148., 800., 40., 0.), 86);
    }

    #[test]
    fn nome_da_qualidade_antes_do_video() {
        assert_eq!(shown_name(Mode::Auto, None), "Automático");
        assert_eq!([Mode::Original, Mode::Soft, Mode::Sharp].map(|m| shown_name(m, None)), ["Original", "Suave", "Nítido"]);
        assert_eq!(shown_name(Mode::Auto, Some(Recipe::CA)), "Limpo");
    }

    #[test]
    fn linha_do_baixado() {
        let st = |downloaded| Stats { downloaded, uploaded: 0, total: 100, peers: 1, down_bps: 8_200_000 };
        assert_eq!(downloaded_line(Some(&st(61)), false).as_deref(), Some("Baixado: 61%, a 8,2 MB por segundo"));
        assert_eq!(downloaded_line(Some(&st(100)), false), None);
        assert_eq!(downloaded_line(Some(&st(61)), true), None);
        assert_eq!(downloaded_line(None, false), None);
    }
}
