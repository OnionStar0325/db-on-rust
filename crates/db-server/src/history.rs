//! 쿼리 실행 기록. 사용자가 실행한 문장(성공·실패)을 접속별로 최근 1000개까지 남긴다.
//!
//! - 저장 위치: 데이터 폴더의 `history/<접속 ID>.jsonl` (한 줄에 기록 하나). 저장이 꺼져 있으면 메모리에만 둔다.
//! - 기록은 실행 요청이 `history: true` 일 때만 남긴다 (앱이 내부적으로 실행하는 조회는 남기지 않는다).
//! - SQL 문에는 민감한 값이 들어 있을 수 있다: 접속 정보처럼 데이터 폴더 안에만 두고, 화면에서 지울 수 있다.

use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// 접속별로 남기는 최대 기록 수
pub const MAX_PER_CONNECTION: usize = 1000;
/// 파일이 이만큼 넘게 쌓이면 최근 MAX_PER_CONNECTION 개만 남기고 다시 쓴다 (매번 다시 쓰지 않도록)
const REWRITE_SLACK: usize = 200;
/// 오류 메시지는 이 길이까지만 남긴다
const MAX_ERROR: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// 실행 시각 (Unix ms)
    pub time_ms: u64,
    pub connection_id: String,
    pub sql: String,
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub duration_ms: u64,
    /// 조회 결과 행 수 (가져온 만큼)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    /// DML 이 반영한 행 수
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected: Option<u64>,
}

struct Slot {
    entries: VecDeque<HistoryEntry>,
    /// 파일의 줄 수 (다시 쓸 때를 정하는 데 쓴다)
    file_lines: usize,
}

#[derive(Default)]
pub struct HistoryStore {
    /// 저장 폴더 (None 이면 메모리에만)
    dir: Option<PathBuf>,
    slots: Mutex<HashMap<String, Slot>>,
}

fn safe_name(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

impl HistoryStore {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, slots: Mutex::new(HashMap::new()) }
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{}.jsonl", safe_name(id))))
    }

    /// 파일에서 읽어 둔다 (처음 쓸 때 한 번)
    fn load<'a>(&self, slots: &'a mut HashMap<String, Slot>, id: &str) -> &'a mut Slot {
        slots.entry(id.to_string()).or_insert_with(|| {
            let mut entries = VecDeque::new();
            let mut file_lines = 0;
            if let Some(text) = self.path(id).and_then(|p| std::fs::read_to_string(p).ok()) {
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    file_lines += 1;
                    if let Ok(e) = serde_json::from_str::<HistoryEntry>(line) {
                        entries.push_back(e);
                    }
                }
                while entries.len() > MAX_PER_CONNECTION {
                    entries.pop_front();
                }
            }
            Slot { entries, file_lines }
        })
    }

    /// 기록을 하나 더한다 (파일에는 한 줄을 덧붙이고, 너무 길어지면 최근 것만 남겨 다시 쓴다)
    pub fn add(&self, mut entry: HistoryEntry) {
        if let Some(e) = entry.error.as_mut() {
            if e.chars().count() > MAX_ERROR {
                *e = e.chars().take(MAX_ERROR).collect();
            }
        }
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let id = entry.connection_id.clone();
        let path = self.path(&id);
        let slot = self.load(&mut slots, &id);
        slot.entries.push_back(entry.clone());
        while slot.entries.len() > MAX_PER_CONNECTION {
            slot.entries.pop_front();
        }
        let Some(path) = path else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if slot.file_lines + 1 > MAX_PER_CONNECTION + REWRITE_SLACK {
            let body: String = slot.entries.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
            if crate::store::atomic_write(&path, body.as_bytes()).is_ok() {
                slot.file_lines = slot.entries.len();
            }
        } else if let Ok(line) = serde_json::to_string(&entry) {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                if writeln!(f, "{line}").is_ok() {
                    slot.file_lines += 1;
                }
            }
        }
    }

    /// 기록이 있는 접속 ID 들 (파일 + 메모리)
    fn ids(&self, slots: &HashMap<String, Slot>) -> Vec<String> {
        let mut ids: Vec<String> = slots.keys().cloned().collect();
        if let Some(dir) = &self.dir {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if let Some(id) = name.strip_suffix(".jsonl") {
                        if !ids.iter().any(|x| safe_name(x) == id) {
                            ids.push(id.to_string());
                        }
                    }
                }
            }
        }
        ids
    }

    /// 최근 것부터. connection 이 없으면 모든 접속. query 는 SQL 부분 일치 (대소문자 무시)
    pub fn list(&self, connection: Option<&str>, query: Option<&str>, limit: usize) -> Vec<HistoryEntry> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let ids = match connection {
            Some(id) => vec![id.to_string()],
            None => self.ids(&slots),
        };
        let needle = query.map(str::to_lowercase).filter(|q| !q.trim().is_empty());
        let mut out: Vec<HistoryEntry> = Vec::new();
        for id in ids {
            let slot = self.load(&mut slots, &id);
            out.extend(slot.entries.iter().filter(|e| needle.as_deref().is_none_or(|n| e.sql.to_lowercase().contains(n))).cloned());
        }
        out.sort_by(|a, b| b.time_ms.cmp(&a.time_ms));
        out.truncate(limit);
        out
    }

    /// 기록을 지운다 (connection 이 없으면 전부)
    pub fn clear(&self, connection: Option<&str>) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let ids = match connection {
            Some(id) => vec![id.to_string()],
            None => self.ids(&slots),
        };
        for id in ids {
            slots.remove(&id);
            if let Some(p) = self.path(&id) {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// 접속을 지우면 그 접속의 기록도 지운다
    pub fn remove_connection(&self, id: &str) {
        self.clear(Some(id));
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[derive(Deserialize)]
pub struct HistoryListRequest {
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub async fn history_list(State(state): State<AppState>, Json(req): Json<HistoryListRequest>) -> Json<Vec<HistoryEntry>> {
    let limit = req.limit.unwrap_or(500).clamp(1, MAX_PER_CONNECTION * 10);
    Json(state.history.list(req.connection_id.as_deref(), req.query.as_deref(), limit))
}

#[derive(Deserialize)]
pub struct HistoryClearRequest {
    #[serde(default)]
    connection_id: Option<String>,
}

pub async fn history_clear(State(state): State<AppState>, Json(req): Json<HistoryClearRequest>) -> StatusCode {
    state.history.clear(req.connection_id.as_deref());
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(conn: &str, sql: &str, t: u64) -> HistoryEntry {
        HistoryEntry { time_ms: t, connection_id: conn.into(), sql: sql.into(), success: true, error: None, duration_ms: 1, rows: Some(1), affected: None }
    }

    #[test]
    fn keeps_latest_per_connection_and_persists() {
        let dir = std::env::temp_dir().join(format!("dbtool-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let h = HistoryStore::new(Some(dir.clone()));
        for i in 0..(MAX_PER_CONNECTION + REWRITE_SLACK + 5) as u64 {
            h.add(entry("a", &format!("SELECT {i}"), i));
        }
        h.add(entry("b", "select from b", 99_999));
        let a = h.list(Some("a"), None, 5000);
        assert_eq!(a.len(), MAX_PER_CONNECTION);
        assert_eq!(a[0].sql, format!("SELECT {}", MAX_PER_CONNECTION + REWRITE_SLACK + 4), "newest first");

        // 다시 열어도 그대로 (파일에서 읽음)
        let h2 = HistoryStore::new(Some(dir.clone()));
        assert_eq!(h2.list(Some("a"), None, 5000).len(), MAX_PER_CONNECTION);
        let all = h2.list(None, None, 5);
        assert_eq!(all[0].connection_id, "b", "all connections, newest first");
        assert_eq!(h2.list(None, Some("FROM B"), 10).len(), 1, "search ignores case");

        h2.clear(Some("a"));
        assert!(h2.list(Some("a"), None, 10).is_empty());
        assert_eq!(HistoryStore::new(Some(dir.clone())).list(None, None, 10).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_only_when_not_persisting() {
        let h = HistoryStore::new(None);
        h.add(entry("x", "SELECT 1", 1));
        assert_eq!(h.list(Some("x"), None, 10).len(), 1);
    }
}
