use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui::{Context, EventEmitter, SharedString, Window};

use crate::{
    anilist::{self, AuthError, Change, Entry, ListEntry, Viewer},
    app::Shared,
    meta::Anime,
    ui::{self, account, library},
};

const STALE: Duration = Duration::from_secs(5 * 60);
const VIEWER_FILE: &str = "viewer.json";
const LIST_FILE: &str = "lista.json";

pub struct Data {
    pub viewer: Viewer,
    pub entries: Vec<Entry>,
}

pub enum Account {
    Loading,
    SignedOut,
    Failed(SharedString),
    Ready(Data),
}

pub struct Saved {
    pub media_id: i64,
    pub entry: Option<ListEntry>,
    pub invalid: bool,
}

pub struct Session {
    pub account: Account,
    pub saving: bool,
    /// Muda ao entrar e ao sair: resposta de antes disso não vale.
    pub generation: u64,
    loading: bool,
    loaded_at: Option<Instant>,
    /// Houve escrita com uma carga em curso: a resposta dela pode ser velha.
    reload: bool,
    disk: Arc<Mutex<u64>>,
}

impl EventEmitter<Saved> for Session {}

impl Session {
    pub fn new() -> Session {
        Session {
            account: Account::Loading,
            saving: false,
            generation: 0,
            loading: false,
            loaded_at: None,
            reload: false,
            disk: Arc::default(),
        }
    }

    pub fn data(&self) -> Option<&Data> {
        match &self.account {
            Account::Ready(data) => Some(data),
            _ => None,
        }
    }

    pub fn entry(&self, media_id: i64) -> Option<ListEntry> {
        self.data()?.entries.iter().find(|e| e.anime.id == media_id).map(|e| e.list)
    }

    pub fn open(&mut self, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        if !shared.demo {
            let (dir, generation) = (shared.dir.clone(), self.generation);
            let cached = cx.background_executor().spawn(async move { read_cache(&dir) });
            cx.spawn(async move |this, cx| {
                let Some(data) = cached.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.generation == generation && matches!(this.account, Account::Loading) {
                        this.account = Account::Ready(data);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.load(shared, window, cx);
    }

    pub fn refresh_if_stale(&mut self, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        if self.loaded_at.is_none_or(|at| at.elapsed() > STALE) {
            self.load(shared, window, cx);
        }
    }

    pub fn load(&mut self, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        // no modo de demonstração reler os arquivos desfaria o que foi "salvo"
        if self.loading || (shared.demo && self.data().is_some()) {
            return;
        }
        self.loading = true;
        if !matches!(self.account, Account::Ready(_)) {
            self.account = Account::Loading;
        }
        let generation = self.generation;
        if shared.demo {
            let dir = shared.dir.clone();
            let read = cx.background_executor().spawn(async move { read_cache(&dir) });
            cx.spawn(async move |this, cx| {
                let data = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.loading = false;
                    this.loaded_at = Some(Instant::now());
                    if this.generation == generation {
                        this.account = data.map_or(Account::SignedOut, Account::Ready);
                        cx.notify();
                    }
                });
            })
            .detach();
            return cx.notify();
        }
        let Some(read) = account::read_token(shared.demo, cx) else { return };
        let shared = shared.clone();
        cx.spawn_in(window, async move |this, cx| {
            let fetched = match read.await {
                Ok(Some(token)) => {
                    let http = shared.http.clone();
                    shared.net(async move { anilist::account(&http, &token).await }).await.map(Some)
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match fetched {
                    Ok(Some((viewer, entries, raw))) => {
                        this.write_cache(&shared, Some(raw), cx);
                        this.account = Account::Ready(Data { viewer, entries });
                        this.loaded_at = Some(Instant::now());
                        if std::mem::take(&mut this.reload) {
                            this.load(&shared, window, cx);
                        }
                    }
                    Ok(None) => {
                        this.write_cache(&shared, None, cx);
                        this.account = Account::SignedOut;
                    }
                    Err(AuthError::Invalid) => {
                        ui::toast("O login do AniList venceu. Entre de novo.", window, cx);
                        // Se não apagar, a próxima carga tenta de novo.
                        if let Some(delete) = account::delete_token(shared.demo, cx) {
                            delete.detach();
                        }
                        this.write_cache(&shared, None, cx);
                        this.account = Account::SignedOut;
                    }
                    Err(AuthError::Other(msg)) => {
                        if matches!(this.account, Account::Ready(_)) {
                            ui::toast(msg, window, cx);
                        } else {
                            this.account = Account::Failed(msg.into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn new_generation(&mut self) {
        self.generation += 1;
        *self.disk.lock().unwrap() = self.generation;
        self.loading = false;
        self.loaded_at = None;
        self.reload = false;
    }

    fn write_cache(&self, shared: &Shared, raw: Option<[String; 2]>, cx: &mut Context<Self>) {
        if shared.demo {
            return;
        }
        let (dir, disk, generation) = (shared.dir.clone(), self.disk.clone(), self.generation);
        cx.background_executor()
            .spawn(async move {
                let current = disk.lock().unwrap();
                if *current != generation {
                    return;
                }
                match raw {
                    Some([viewer, list]) => {
                        // shortcut: cópia cortada no meio é ignorada na leitura e refeita na próxima carga
                        let _ = std::fs::write(dir.join(VIEWER_FILE), viewer);
                        let _ = std::fs::write(dir.join(LIST_FILE), list);
                    }
                    None => {
                        let _ = std::fs::remove_file(dir.join(VIEWER_FILE));
                        let _ = std::fs::remove_file(dir.join(LIST_FILE));
                    }
                }
            })
            .detach();
    }

    pub fn signed_in(&mut self, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        self.new_generation();
        self.write_cache(shared, None, cx);
        self.account = Account::Loading;
        self.load(shared, window, cx);
    }

    pub fn sign_out(&mut self, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        let previous = std::mem::replace(&mut self.account, Account::Loading);
        self.new_generation();
        let Some(delete) = account::delete_token(shared.demo, cx) else {
            self.account = Account::SignedOut;
            return cx.notify();
        };
        let shared = shared.clone();
        cx.spawn_in(window, async move |this, cx| {
            let deleted = delete.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match deleted {
                    Ok(()) => {
                        // quem leu o login antes de ele ser apagado responde para uma conta que já saiu
                        this.new_generation();
                        this.write_cache(&shared, None, cx);
                        this.account = Account::SignedOut;
                    }
                    Err(e) => {
                        ui::toast(format!("Não consegui sair: {e}"), window, cx);
                        this.account = previous;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Só chamar a partir de um clique (ou Enter) da pessoa: escreve na conta dela. `before` é o que estava na tela.
    pub fn save(
        &mut self,
        shared: &Shared,
        anime: Anime,
        before: Option<ListEntry>,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        let Some(read) = account::read_token(shared.demo, cx) else {
            return self.finish(shared, anime, before, change, Ok(applied(before, change)), window, cx);
        };
        self.saving = true;
        let (shared, id, generation) = (shared.clone(), anime.id, self.generation);
        // Solta: sair da tela no meio não pode perder o aviso nem a atualização da lista.
        cx.spawn_in(window, async move |this, cx| {
            let saved = match read.await {
                Ok(Some(token)) => {
                    let http = shared.http.clone();
                    shared.net(async move { anilist::save(&http, &token, id, before, change).await }).await
                }
                Ok(None) => Err(AuthError::Invalid),
                Err(e) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                if this.generation == generation {
                    this.finish(&shared, anime, before, change, saved, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish(
        &mut self,
        shared: &Shared,
        anime: Anime,
        before: Option<ListEntry>,
        change: Change,
        saved: Result<ListEntry, AuthError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let media_id = anime.id;
        let (entry, invalid) = match saved {
            Ok(after) => {
                let message = saved_message(before, change, after);
                match undo(before, change, after) {
                    Some(back) => {
                        let (shared, anime, session, generation) = (shared.clone(), anime.clone(), cx.entity(), self.generation);
                        ui::toast_action(message, "Desfazer", window, cx, move |window, cx| {
                            session.update(cx, |s, cx| {
                                // a conta pode ter mudado com o aviso na tela
                                if s.generation == generation {
                                    s.save(&shared, anime.clone(), Some(after), back, window, cx);
                                }
                            });
                        });
                    }
                    None => ui::toast(message, window, cx),
                }
                self.reload |= self.loading;
                if let Account::Ready(data) = &mut self.account {
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                    set_entry(&mut data.entries, anime, after, now);
                }
                (Some(after), false)
            }
            Err(AuthError::Invalid) => {
                ui::toast("O login do AniList venceu. Entre de novo em Configurações.", window, cx);
                (None, true)
            }
            Err(AuthError::Other(msg)) => {
                // o pedido pode ter chegado mesmo sem resposta: a próxima visita à lista busca de novo
                self.loaded_at = None;
                ui::toast(msg, window, cx);
                (None, false)
            }
        };
        cx.emit(Saved { media_id, entry, invalid });
        cx.notify();
    }
}

pub fn ask_seen(entry: Option<Option<ListEntry>>, episode: u32) -> bool {
    entry.is_some_and(|e| episode > e.map_or(0, |e| e.progress))
}

// Fora da lista não tem volta: desfazer seria remover.
fn undo(before: Option<ListEntry>, change: Change, after: ListEntry) -> Option<Change> {
    let before = before?;
    if matches!(change, Change::Score(_)) {
        None
    } else if after.progress != before.progress {
        Some(Change::Progress { progress: before.progress, status: before.status })
    } else {
        (after.status != before.status).then_some(Change::Status(before.status))
    }
}

fn read_cache(dir: &Path) -> Option<Data> {
    let read = |name| std::fs::read_to_string(dir.join(name)).ok();
    let viewer = anilist::parse_viewer(200, &read(VIEWER_FILE)?).ok()?;
    let entries = anilist::parse_list(200, &read(LIST_FILE)?).ok()?;
    Some(Data { viewer, entries })
}

fn applied(before: Option<ListEntry>, change: Change) -> ListEntry {
    let mut entry = before.unwrap_or_default();
    match change {
        Change::Status(status) => entry.status = status,
        Change::Progress { progress, status } => (entry.progress, entry.status) = (progress, status),
        Change::Score(raw) => entry.score = (raw > 0).then(|| f64::from(raw) / 10.0),
    }
    entry
}

fn set_entry(entries: &mut Vec<Entry>, anime: Anime, list: ListEntry, now: i64) {
    match entries.iter_mut().find(|e| e.anime.id == anime.id) {
        Some(e) => (e.list, e.updated_at) = (list, now),
        None => entries.push(Entry { anime, list, updated_at: now, added_at: now, ..Default::default() }),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anilist::Status;

    fn have(status: Status, progress: u32, score: Option<f64>) -> ListEntry {
        ListEntry { status, progress, score }
    }

    #[test]
    fn escrita_atualiza_a_lista_ou_poe_o_anime_nela() {
        let anime = |id| Anime { id, ..Default::default() };
        let mut entries = Vec::new();
        set_entry(&mut entries, anime(1), have(Status::Current, 1, None), 10);
        set_entry(&mut entries, anime(2), have(Status::Paused, 3, None), 20);
        set_entry(&mut entries, anime(1), have(Status::Completed, 12, Some(9.0)), 30);
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].list, entries[0].updated_at, entries[0].added_at), (have(Status::Completed, 12, Some(9.0)), 30, 10));
        assert_eq!(entries[1].list, have(Status::Paused, 3, None));
    }

    #[test]
    fn demonstracao_produz_a_entrada_da_mudanca() {
        let base = have(Status::Current, 4, Some(7.0));
        assert_eq!(applied(Some(base), Change::Status(Status::Paused)), have(Status::Paused, 4, Some(7.0)));
        assert_eq!(applied(None, Change::Progress { progress: 1, status: Status::Current }), have(Status::Current, 1, None));
        assert_eq!(applied(Some(base), Change::Score(85)).score, Some(8.5));
        assert_eq!(applied(Some(base), Change::Score(0)).score, None);
    }

    #[test]
    fn copia_em_disco_ida_e_volta_e_ilegivel_e_ignorada() {
        let dir = std::env::temp_dir().join(format!("nagare-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_cache(&dir).is_none());
        std::fs::write(dir.join(VIEWER_FILE), r#"{"data":{"Viewer":{"id":1,"name":"demo","avatar":null,"statistics":{"anime":{"count":0,"episodesWatched":0,"minutesWatched":0,"meanScore":0}}}}}"#).unwrap();
        std::fs::write(dir.join(LIST_FILE), r#"{"data":{"MediaListCollection":{"lists":[]}}}"#).unwrap();
        assert_eq!(read_cache(&dir).map(|d| d.viewer.name), Some("demo".into()));
        std::fs::write(dir.join(LIST_FILE), "{").unwrap();
        assert!(read_cache(&dir).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn desfazer_grava_o_progresso_e_o_status_de_antes() {
        let watching = have(Status::Current, 4, None);
        let mark = Change::Progress { progress: 12, status: Status::Completed };
        assert_eq!(undo(Some(watching), mark, have(Status::Completed, 12, None)), Some(Change::Progress { progress: 4, status: Status::Current }));
        let paused = Change::Status(Status::Paused);
        assert_eq!(undo(Some(watching), paused, have(Status::Paused, 4, None)), Some(Change::Status(Status::Current)));
        let done = Change::Status(Status::Completed);
        assert_eq!(undo(Some(watching), done, have(Status::Completed, 12, None)), Some(Change::Progress { progress: 4, status: Status::Current }));
        assert_eq!(undo(None, mark, have(Status::Completed, 12, None)), None);
        assert_eq!(undo(Some(watching), Change::Score(85), have(Status::Current, 4, Some(8.5))), None);
        assert_eq!(undo(Some(watching), Change::Status(Status::Current), watching), None);
    }

    #[test]
    fn quando_perguntar_se_foi_visto() {
        assert!(!ask_seen(None, 1));
        assert!(ask_seen(Some(None), 1));
        let seen = Some(Some(have(Status::Current, 4, None)));
        assert!(ask_seen(seen, 5) && !ask_seen(seen, 4) && !ask_seen(seen, 3));
    }

    #[test]
    fn avisos_depois_de_salvar() {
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
}
