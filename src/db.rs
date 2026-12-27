use crate::cache::CacheEntry;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Db(Mutex<Connection>);

pub fn watched(pos: f64, dur: f64) -> bool {
    dur > 0.0 && pos / dur >= 0.85
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        let versao = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
        // user_version 0 = banco novo: cria as tabelas, sem nenhum grupo liberado
        if versao == 0 {
            conn.execute_batch(
                "CREATE TABLE groups (position INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE progress (
                     info_hash TEXT PRIMARY KEY, anilist_id INTEGER NOT NULL, episode INTEGER NOT NULL,
                     pos REAL NOT NULL, dur REAL NOT NULL, last_played INTEGER NOT NULL);
                 PRAGMA user_version = 1;",
            )?;
        }
        // v2: tamanho de cada torrent fica fora de progress, que o save_progress regrava inteiro
        if versao < 2 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE cache (info_hash TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        // v3: progresso por (torrent, episódio), pra um batch guardar cada episódio à parte
        if versao < 3 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE progress_new (
                     info_hash TEXT NOT NULL, anilist_id INTEGER NOT NULL, episode INTEGER NOT NULL,
                     pos REAL NOT NULL, dur REAL NOT NULL, last_played INTEGER NOT NULL,
                     PRIMARY KEY (info_hash, episode));
                 INSERT INTO progress_new SELECT info_hash, anilist_id, episode, pos, dur, last_played FROM progress;
                 DROP TABLE progress;
                 ALTER TABLE progress_new RENAME TO progress;
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        if versao < 4 {
            conn.execute_batch("PRAGMA user_version = 4;")?;
        }
        if versao < 5 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 PRAGMA user_version = 5;
                 COMMIT;",
            )?;
        }
        Ok(Db(Mutex::new(conn)))
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.0.lock().unwrap().execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", params![key, value])?;
        Ok(())
    }

    pub fn cache_cap_gb(&self) -> u64 {
        self.0
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key = 'cache_cap_gb'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2)
    }

    pub fn set_cache_cap_gb(&self, gb: u64) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT OR REPLACE INTO settings VALUES ('cache_cap_gb', ?1)",
            params![gb.to_string()],
        )?;
        Ok(())
    }

    pub fn allow_upload(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key = 'allow_upload'", [], |r| r.get::<_, String>(0))
            .is_ok_and(|v| v == "1")
    }

    pub fn set_allow_upload(&self, on: bool) -> Result<()> {
        self.0.lock().unwrap().execute(
            "INSERT OR REPLACE INTO settings VALUES ('allow_upload', ?1)",
            params![if on { "1" } else { "0" }],
        )?;
        Ok(())
    }

    /// Ligado até a pessoa desligar.
    pub fn aniskip(&self) -> bool {
        self.setting("aniskip").as_deref() != Some("0")
    }

    pub fn set_aniskip(&self, on: bool) -> Result<()> {
        self.set_setting("aniskip", if on { "1" } else { "0" })
    }

    pub fn groups(&self) -> Vec<String> {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT name FROM groups ORDER BY position") else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    pub fn set_groups(&self, g: &[String]) -> Result<()> {
        let mut conn = self.0.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM groups", [])?;
        let mut seen = Vec::<String>::new();
        for name in g {
            if seen.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                continue;
            }
            let i = seen.len();
            seen.push(name.clone());
            tx.execute("INSERT INTO groups VALUES (?1, ?2)", params![i as i64, name])?;
        }
        Ok(tx.commit()?)
    }

    pub fn save_progress(&self, info_hash: &str, anilist_id: i64, episode: u32, pos: f64, dur: f64) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
        self.0.lock().unwrap().execute(
            "INSERT OR REPLACE INTO progress VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![info_hash, anilist_id, episode, pos, dur, now],
        )?;
        Ok(())
    }

    pub fn is_watched(&self, info_hash: &str, episode: u32) -> bool {
        self.progress(info_hash, episode).is_some_and(|(pos, dur)| watched(pos, dur))
    }

    /// Algum episódio desse torrent foi assistido (um batch guarda vários).
    pub fn any_watched(&self, info_hash: &str) -> bool {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT pos, dur FROM progress WHERE info_hash = ?1") else {
            return false;
        };
        stmt.query_map([info_hash], |r| Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?)))
            .is_ok_and(|rows| rows.flatten().any(|(pos, dur)| watched(pos, dur)))
    }

    /// (pos, dur) salvos desse episódio do torrent, pra retomar de onde parou.
    pub fn progress(&self, info_hash: &str, episode: u32) -> Option<(f64, f64)> {
        let conn = self.0.lock().unwrap();
        conn.query_row(
            "SELECT pos, dur FROM progress WHERE info_hash = ?1 AND episode = ?2",
            params![info_hash, episode],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    }

    pub fn positions(&self, anilist_id: i64) -> HashMap<u32, (f64, f64)> {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT episode, pos, dur FROM progress WHERE anilist_id = ?1 ORDER BY last_played") else {
            return HashMap::new();
        };
        stmt.query_map([anilist_id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// (pos, dur, quando) por (anime, episódio), do banco inteiro. Vale o release tocado por último.
    pub fn all_positions(&self) -> HashMap<(i64, u32), (f64, f64, i64)> {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT anilist_id, episode, pos, dur, last_played FROM progress ORDER BY last_played") else {
            return HashMap::new();
        };
        stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?, r.get(4)?))))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Episódios assistidos do anime, pra marca na lista (qualquer release do episódio conta).
    pub fn watched_episodes(&self, anilist_id: i64) -> Vec<u32> {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT episode, pos, dur FROM progress WHERE anilist_id = ?1") else {
            return Vec::new();
        };
        stmt.query_map([anilist_id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?)))
            .map(|rows| rows.flatten().filter(|&(_, pos, dur)| watched(pos, dur)).map(|(ep, _, _)| ep).collect())
            .unwrap_or_default()
    }

    pub fn record_size(&self, info_hash: &str, bytes: u64) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute("INSERT OR REPLACE INTO cache VALUES (?1, ?2)", params![info_hash, bytes as i64])?;
        Ok(())
    }

    pub fn cache_entries(&self, active: &[String]) -> Vec<CacheEntry> {
        let conn = self.0.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(
            "SELECT c.info_hash, c.bytes, p.pos, p.dur, p.last_played
             FROM cache c LEFT JOIN (
                 SELECT info_hash, pos, dur, MAX(last_played) AS last_played FROM progress GROUP BY info_hash
             ) p USING (info_hash)",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            let info_hash: String = r.get(0)?;
            let (pos, dur) = (r.get::<_, Option<f64>>(2)?, r.get::<_, Option<f64>>(3)?);
            Ok(CacheEntry {
                bytes: r.get::<_, i64>(1)? as u64,
                watched: watched(pos.unwrap_or(0.0), dur.unwrap_or(0.0)),
                last_played: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                active: active.contains(&info_hash),
                info_hash,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Tira o torrent do cache, mantendo o progresso (o episódio continua marcado como visto).
    pub fn forget(&self, info_hash: &str) -> Result<()> {
        self.0.lock().unwrap().execute("DELETE FROM cache WHERE info_hash = ?1", [info_hash])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    #[test]
    fn banco_novo_nao_tem_grupo_nenhum() {
        assert!(db().groups().is_empty());
    }

    #[test]
    fn upload_desligado_por_padrao_e_grava() {
        let db = db();
        assert!(!db.allow_upload());
        db.set_allow_upload(true).unwrap();
        assert!(db.allow_upload());
        db.set_allow_upload(false).unwrap();
        assert!(!db.allow_upload());
    }

    #[test]
    fn set_groups_remove_duplicados() {
        let db = db();
        db.set_groups(&["GroupB".into(), "groupb".into(), "GroupA".into()]).unwrap();
        assert_eq!(db.groups(), ["GroupB", "GroupA"]);
    }

    #[test]
    fn set_groups_mantem_a_ordem() {
        let db = db();
        db.set_groups(&["Zeta".into(), "Alfa".into(), "Mid".into()]).unwrap();
        assert_eq!(db.groups(), ["Zeta", "Alfa", "Mid"]);
        db.set_groups(&[]).unwrap();
        assert!(db.groups().is_empty());
    }

    #[test]
    fn grupos_sobrevivem_a_reabrir_sem_voltar_ao_padrao() {
        let path = std::env::temp_dir().join(format!("nagare-db-test-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Db::open(&path).unwrap().set_groups(&[]).unwrap();
        assert!(Db::open(&path).unwrap().groups().is_empty());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn is_watched_a_partir_de_85_por_cento() {
        let db = db();
        assert!(!db.is_watched("h", 3));
        db.save_progress("h", 1, 3, 84.0, 100.0).unwrap();
        assert!(!db.is_watched("h", 3));
        db.save_progress("h", 1, 3, 85.0, 100.0).unwrap();
        assert!(db.is_watched("h", 3));
    }

    #[test]
    fn progress_e_episodios_assistidos() {
        let db = db();
        assert_eq!(db.progress("h", 3), None);
        db.save_progress("h", 7, 3, 42.5, 100.0).unwrap();
        assert_eq!(db.progress("h", 3), Some((42.5, 100.0)));
        db.save_progress("x", 7, 1, 90.0, 100.0).unwrap();
        db.save_progress("z", 8, 4, 99.0, 100.0).unwrap();
        assert_eq!(db.watched_episodes(7), [1]);
        assert!(db.watched_episodes(9).is_empty());
        assert!(db.positions(9).is_empty());
        assert!(db.positions(7).contains_key(&1));
        assert_eq!(db.all_positions()[&(8, 4)].0, 99.0);
    }

    #[test]
    fn migra_banco_v1_para_v2_sem_perder_progresso() {
        let path = std::env::temp_dir().join(format!("nagare-db-v1-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE groups (position INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE progress (
                     info_hash TEXT PRIMARY KEY, anilist_id INTEGER NOT NULL, episode INTEGER NOT NULL,
                     pos REAL NOT NULL, dur REAL NOT NULL, last_played INTEGER NOT NULL);
                 INSERT INTO groups VALUES (0, 'GroupB');
                 INSERT INTO progress VALUES ('h', 1, 3, 90.0, 100.0, 5);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.groups(), ["GroupB"]);
        assert!(db.is_watched("h", 3));
        db.record_size("h", 1234).unwrap();
        assert_eq!(db.cache_entries(&[]).len(), 1);
        drop(db);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn cache_entries_junta_tamanho_progresso_e_ativo() {
        let db = db();
        db.record_size("a", 100).unwrap();
        db.save_progress("a", 1, 1, 90.0, 100.0).unwrap();
        db.record_size("b", 200).unwrap();
        db.record_size("c", 300).unwrap();
        db.save_progress("d", 1, 1, 10.0, 100.0).unwrap();
        let mut entries = db.cache_entries(&["b".to_string()]);
        entries.sort_by(|x, y| x.info_hash.cmp(&y.info_hash));
        assert_eq!(entries.len(), 3);
        assert_eq!((entries[0].bytes, entries[0].watched, entries[0].active), (100, true, false));
        assert!(entries[0].last_played > 0);
        assert_eq!((entries[1].bytes, entries[1].watched, entries[1].active), (200, false, true));
        assert_eq!((entries[2].bytes, entries[2].watched, entries[2].last_played), (300, false, 0));
    }

    #[test]
    fn forget_tira_do_cache_e_mantem_progresso() {
        let db = db();
        db.record_size("a", 100).unwrap();
        db.save_progress("a", 1, 1, 90.0, 100.0).unwrap();
        db.forget("a").unwrap();
        assert!(db.cache_entries(&[]).is_empty());
        assert!(db.is_watched("a", 1));
    }

    #[test]
    fn migra_banco_v2_para_v3_mantendo_progresso_e_assistido() {
        let path = std::env::temp_dir().join(format!("nagare-db-v2-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE groups (position INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE progress (
                     info_hash TEXT PRIMARY KEY, anilist_id INTEGER NOT NULL, episode INTEGER NOT NULL,
                     pos REAL NOT NULL, dur REAL NOT NULL, last_played INTEGER NOT NULL);
                 CREATE TABLE cache (info_hash TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
                 INSERT INTO progress VALUES ('h', 1, 3, 90.0, 100.0, 5), ('k', 1, 4, 10.0, 100.0, 6);
                 INSERT INTO cache VALUES ('h', 10);
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        let db = Db::open(&path).unwrap();
        assert!(db.is_watched("h", 3));
        assert_eq!(db.progress("k", 4), Some((10.0, 100.0)));
        assert_eq!(db.watched_episodes(1), [3]);
        assert_eq!(db.cache_entries(&[]).len(), 1);
        db.save_progress("h", 1, 4, 5.0, 100.0).unwrap();
        assert!(db.is_watched("h", 3));
        drop(db);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn teto_do_cache_padrao_2_e_grava() {
        let db = db();
        assert_eq!(db.cache_cap_gb(), 2);
        db.set_cache_cap_gb(10).unwrap();
        assert_eq!(db.cache_cap_gb(), 10);
    }

    #[test]
    fn episodios_do_mesmo_hash_tem_progresso_independente() {
        let db = db();
        db.record_size("b", 100).unwrap();
        db.save_progress("b", 1, 1, 90.0, 100.0).unwrap();
        db.save_progress("b", 1, 2, 10.0, 100.0).unwrap();
        assert!(db.is_watched("b", 1) && !db.is_watched("b", 2));
        assert_eq!(db.progress("b", 2), Some((10.0, 100.0)));
        assert!(db.any_watched("b") && !db.any_watched("x"));
        assert_eq!(db.cache_entries(&[]).len(), 1);
    }
}
