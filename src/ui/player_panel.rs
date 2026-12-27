use std::{ops::Range, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, FontWeight, ScrollStrategy, Stateful, Window, div,
    ease_out_quint, prelude::*, px, relative, rems, uniform_list,
};

use super::{
    art,
    episodes::{badge, display_order},
    icon,
    player_bar::button,
    player_view::PlayerView,
    shell,
    theme::{self, Paleta},
};

const ROUNDED: &str = "Rounded Mplus 1c";
const WIDTH: f32 = 30.;
/// Folga do painel até a borda da janela.
pub(super) const PANEL_GAP: f32 = 0.75;
const ENTER: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Panel {
    Episodes,
    Releases,
    Files,
}

impl PlayerView {
    /// Quanto a barra e o resto cedem à direita, em rem.
    pub(super) fn side(&self) -> f32 {
        if self.panel.is_some() { WIDTH + PANEL_GAP } else { 0. }
    }

    pub(super) fn toggle_panel(&mut self, panel: Panel, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(panel) { self.drop_layers(window, cx) } else { self.open_panel(panel, keyboard, window, cx) }
    }

    pub(super) fn open_panel(&mut self, panel: Panel, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_layers(window, cx);
        self.panel = Some(panel);
        self.panel_opens += 1;
        self.panel_row = match panel {
            Panel::Episodes => self.episode.saturating_sub(1) as usize,
            Panel::Releases => display_order(&self.releases).iter().position(|&i| i == self.current).unwrap_or(0),
            Panel::Files => 0,
        };
        self.panel_scroll.scroll_to_item_strict(self.panel_row, ScrollStrategy::Center);
        if keyboard {
            window.focus(&self.panel_focus, cx);
        }
        self.bar.poke();
        cx.notify();
    }

    fn rows(&self, cx: &Context<Self>) -> usize {
        match self.panel {
            Some(Panel::Episodes) => self.episodes.as_ref().map_or(0, |e| e.read(cx).count(cx) as usize),
            Some(Panel::Releases) => self.releases.len() + usize::from(self.other_seasons() > 0),
            Some(Panel::Files) => self.choices.as_ref().map_or(0, Vec::len),
            None => 0,
        }
    }

    pub(super) fn move_row(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.rows(cx).saturating_sub(1);
        self.panel_row = if down { (self.panel_row + 1).min(last) } else { self.panel_row.saturating_sub(1) };
        self.panel_scroll.scroll_to_item(self.panel_row, ScrollStrategy::Top);
        window.focus(&self.panel_focus, cx);
        cx.notify();
    }

    /// Base de toda linha: altura fixa (a lista é virtual) e o foco do teclado na linha atual.
    fn row(&self, index: usize, height: f32, current: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Paleta::get(cx);
        shell::item(("linha", index), rems(1.1), cx)
            .when(index == self.panel_row, |d| d.track_focus(&self.panel_focus))
            .aria_selected(current)
            .w_full()
            .h(rems(height))
            .flex()
            .items_center()
            .gap(rems(0.85))
            .px(rems(0.5))
            .when(current, |d| d.bg(p.alto))
            .hover(|d| d.bg(p.alto))
    }

    fn episode_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Paleta::get(cx);
        let ep = index as u32 + 1;
        let current = ep == self.episode;
        let Some(data) = self.episodes.as_ref().map(|e| e.read(cx).panel_ep(ep, cx)) else {
            return self.row(index, 6.35, current, cx);
        };
        let color = theme::tinta(self.anime.color.as_deref());
        let (w, h) = (rems(9.5), rems(9.5 * 9. / 16.));
        let picture = art::picture(&self.shared.art, &data.image, color, w, h, rems(0.75), window, cx);
        // no que está tocando a linha acompanha o vídeo
        let ratio = if current {
            self.state.time.zip(self.state.duration).map(|(t, d)| (t / d.max(1.)) as f32)
        } else {
            data.paused
        };
        let released = data.airs.is_none();
        let figure = div()
            .relative()
            .flex_shrink_0()
            .w(w)
            .h(h)
            .rounded(rems(0.75))
            .overflow_hidden()
            .bg(gpui::black())
            .child(picture.when(data.seen && !current, |d| d.opacity(0.45)))
            .children(ratio.map(|r| div().absolute().left_0().bottom_0().h(px(3.)).w(relative(r.clamp(0., 1.))).bg(p.acento)));
        let detail = data.airs.or_else(|| if current { Some("Tocando agora".into()) } else { data.title });
        let text = div()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::SEMIBOLD).when(current, |d| d.text_color(p.acento)).child(format!("Episódio {ep}")))
            .children(detail.map(|t| div().text_size(rems(0.9)).line_height(rems(1.25)).text_color(p.suave).line_clamp(2).child(t)));
        let row = self
            .row(index, 6.35, current, cx)
            .child(figure)
            .child(text)
            .children((data.seen && !current).then(|| icon("check").size(rems(1.15)).mr(rems(0.35)).text_color(p.suave)));
        if !released {
            return row.opacity(0.6).cursor_default().hover(|d| d.bg(gpui::transparent_black()));
        }
        row.on_click(cx.listener(move |this, _, window, cx| {
            this.drop_layers(window, cx);
            if ep != this.episode {
                this.request_episode(ep, window, cx);
            }
        }))
    }

    fn release_line(&self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Paleta::get(cx);
        let Some(&i) = display_order(&self.releases).get(index) else {
            let label = format!("Mostrar outras temporadas ({})", self.other_seasons());
            return self
                .row(index, 4.5, false, cx)
                .justify_center()
                .text_color(p.suave)
                .child(label)
                .on_click(cx.listener(|this, _, _, cx| this.add_other_seasons(cx)));
        };
        let c = &self.releases[i];
        let current = i == self.current;
        let detail = if current {
            "Tocando agora".to_string()
        } else {
            let trusted = c.item.trusted.then(|| "Confiável".to_string());
            let size = Some(c.item.size.clone()).filter(|s| !s.is_empty());
            size.into_iter().chain(trusted).chain([c.release.title.clone()]).collect::<Vec<_>>().join(", ")
        };
        let group = c.release.group.clone().unwrap_or_else(|| "sem grupo".into());
        let small = |text: String| div().flex_shrink_0().text_size(rems(0.95)).text_color(p.suave).child(text);
        self.row(index, 4.5, current, cx)
            .gap(rems(1.))
            .px(rems(0.85))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap(rems(0.5))
                            .child(div().min_w_0().truncate().child(group))
                            .children(badge(&c.release).map(small)),
                    )
                    .child(div().text_size(rems(0.875)).text_color(p.suave).truncate().child(detail)),
            )
            .child(small(c.release.resolution.map_or("?".into(), |r| format!("{r}p"))))
            .child(small(format!("{} enviando", c.item.seeders)))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_release(i, window, cx)))
    }

    fn file_line(&self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Paleta::get(cx);
        let row = self.row(index, 3.5, false, cx).gap(rems(1.)).px(rems(0.85));
        let Some((file, name, size)) = self.choices.as_ref().and_then(|c| c.get(index)) else { return row };
        let file = *file;
        row.child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .child(div().flex_shrink_0().text_color(p.suave).child(format!("{} MB", size / 1_000_000)))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_file(file, window, cx)))
    }

    fn panel_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        range
            .map(|i| match self.panel {
                Some(Panel::Releases) => self.release_line(i, cx),
                Some(Panel::Files) => self.file_line(i, cx),
                _ => self.episode_row(i, window, cx),
            })
            .collect()
    }

    pub(super) fn panel_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.panel?;
        let p = Paleta::get(cx);
        let (title, subtitle) = match panel {
            Panel::Episodes => {
                let (seen, total) = self.episodes.as_ref().map_or((0, 0), |e| e.read(cx).seen_count(cx));
                ("Episódios".to_string(), Some(format!("{seen} de {total} vistos")))
            }
            Panel::Releases => ("Trocar release".to_string(), Some("O vídeo volta no mesmo ponto".to_string())),
            Panel::Files => (format!("Qual arquivo é o episódio {}?", self.episode), None),
        };
        let close = button("painel-fechar", "Fechar (Esc)", cx)
            .size(rems(2.25))
            .on_click(cx.listener(|this, _, window, cx| this.drop_layers(window, cx)))
            .child(icon("x").size(rems(1.1)));
        let header = div()
            .flex()
            .items_center()
            .gap(rems(0.5))
            .pt(rems(1.))
            .pr(rems(0.85))
            .pb(rems(0.75))
            .pl(rems(1.35))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_family(ROUNDED).font_weight(FontWeight::EXTRA_BOLD).text_size(rems(1.05)).child(title))
                    .children(subtitle.map(|s| div().text_size(rems(0.9)).text_color(p.suave).child(s))),
            )
            .child(close);
        let playing = self.file_name().filter(|_| panel == Panel::Releases).map(|name| {
            div().px(rems(1.35)).pb(rems(0.5)).text_size(rems(0.875)).text_color(p.suave).truncate().child(format!("Arquivo: {name}"))
        });
        let list = uniform_list(("painel-lista", panel as usize), self.rows(cx), cx.processor(Self::panel_rows))
            .track_scroll(&self.panel_scroll)
            .size_full();
        let aside = div()
            .absolute()
            .top(rems(PANEL_GAP))
            .bottom(rems(PANEL_GAP))
            .right(rems(PANEL_GAP))
            .w(rems(WIDTH))
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .rounded(rems(1.5))
            .bg(p.cartao)
            .border_1()
            .border_color(p.linha)
            .text_color(p.texto)
            .child(header)
            .children(playing)
            .child(div().flex_1().min_h_0().px(rems(0.6)).pb(rems(0.75)).child(list));
        if cx.reduce_motion() {
            return Some(aside.into_any_element());
        }
        let entering = Animation::new(ENTER).with_easing(ease_out_quint());
        Some(
            aside
                .with_animation(("painel", self.panel_opens), entering, |d, t| d.right(rems(PANEL_GAP - (1. - t) * (WIDTH + 1.5))))
                .into_any_element(),
        )
    }
}
