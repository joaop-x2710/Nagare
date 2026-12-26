use crate::db::Db;
use crate::torrent::Engine;

pub const MIN_GB: u64 = 1;
pub const MAX_GB: u64 = 500;

pub fn cap_bytes(gb: u64) -> u64 {
    gb * 1024 * 1024 * 1024
}

pub struct CacheEntry {
    pub info_hash: String,
    pub bytes: u64,
    pub watched: bool,
    pub last_played: i64,
    pub active: bool,
}

/// Hashes a apagar para o cache caber no teto: assistidos primeiro, depois os não assistidos, do mais antigo ao mais novo.
/// Só o que está em reprodução nunca entra.
pub fn to_evict(entries: &[CacheEntry], cap: u64) -> Vec<String> {
    let mut total: u64 = entries.iter().map(|e| e.bytes).sum();
    let mut candidatos: Vec<&CacheEntry> = entries.iter().filter(|e| !e.active).collect();
    candidatos.sort_by_key(|e| (!e.watched, e.last_played));
    let mut apagar = Vec::new();
    for e in candidatos {
        if total <= cap {
            break;
        }
        total -= e.bytes;
        apagar.push(e.info_hash.clone());
    }
    apagar
}

/// Apaga do disco e do banco o que `to_evict` escolher (o que está tocando ou abrindo fica). Devolve os hashes apagados.
pub fn sweep(db: &Db, engine: &Engine, cap: u64) -> Vec<String> {
    let mut apagados = Vec::new();
    for h in to_evict(&db.cache_entries(&engine.streaming()), cap) {
        if engine.remove(&h, true).is_ok() && db.forget(&h).is_ok() {
            apagados.push(h);
        }
    }
    apagados
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(hash: &str, bytes: u64, watched: bool, last_played: i64, active: bool) -> CacheEntry {
        CacheEntry { info_hash: hash.into(), bytes, watched, last_played, active }
    }

    #[test]
    fn abaixo_ou_igual_ao_teto_nao_apaga_nada() {
        let v = [e("a", 40, true, 1, false), e("b", 60, true, 2, false)];
        assert!(to_evict(&v, 100).is_empty());
    }

    #[test]
    fn apaga_assistidos_mais_antigos_ate_caber() {
        let v = [
            e("novo", 40, true, 30, false),
            e("velho", 40, true, 10, false),
            e("medio", 40, true, 20, false),
        ];
        assert_eq!(to_evict(&v, 100), ["velho"]);
        assert_eq!(to_evict(&v, 70), ["velho", "medio"]);
    }

    #[test]
    fn apaga_nao_assistido_depois_dos_assistidos_e_nunca_o_ativo() {
        let v = [
            e("ativo", 100, true, 1, true),
            e("nao_visto_novo", 100, false, 4, false),
            e("nao_visto_velho", 100, false, 2, false),
            e("visto", 50, true, 3, false),
        ];
        assert_eq!(to_evict(&v, 300), ["visto"]);
        assert_eq!(to_evict(&v, 200), ["visto", "nao_visto_velho"]);
        assert_eq!(to_evict(&v, 10), ["visto", "nao_visto_velho", "nao_visto_novo"]);
    }
}
