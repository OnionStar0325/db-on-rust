//! 접속(URL)별 커넥션 풀.
//!
//! - 키는 접속 URL(비밀번호 포함) 하나. 접속 정보마다 최대 개수/유휴 시간을 따로 줄 수 있다 ([`PoolConfig`]).
//! - 빌린 연결([`PooledConnection`])은 drop 될 때 풀로 돌아간다. 상태가 의심스러운 연결은 `discard()` 로 버린다.
//! - 오래 쉬던 연결은 빌려줄 때 `ping` 으로 확인하고, 유휴 시간을 넘긴 연결은 닫는다(`prune_idle`).
//!   단, 가장 최근 연결 하나는 남겨 두고 주기적으로 `ping` 해서(`keepalive`) 접속을 끊기(`close`) 전까지 유지한다.
//!   (DB 서버나 방화벽의 유휴 끊김을 막고, 접속 상태 표시가 시간이 지났다고 꺼지지 않게)
//! - 행이 남은 커서가 연결을 계속 쓰는 경우 `into_cursor()` 로 커서에 연결을 맡긴다. 커서가 닫히면(다 읽었거나,
//!   다음 실행으로 버려지거나) 연결은 풀로 돌아온다. 커서가 쥔 연결은 풀 자리(최대 개수)를 차지하지 않으므로
//!   가져오는 중인 결과가 있어도 다른 실행은 계속 풀을 쓴다.

use async_trait::async_trait;
use db_core::{ColumnMeta, DatabaseKind, DbConnection, DbError, RowCursor, RowData};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::factory::DriverFactory;

/// 풀 설정 (접속 정보마다)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// 동시에 열 수 있는 최대 연결 수 (사용 중 + 유휴)
    pub max_size: usize,
    /// 이 시간 넘게 쉰 유휴 연결은 닫는다
    pub idle_timeout: Duration,
    /// 이 시간 넘게 쉰 연결은 빌려주기 전에 ping 으로 확인한다
    pub validate_after: Duration,
    /// 모든 연결이 사용 중일 때 기다리는 최대 시간
    pub acquire_timeout: Duration,
    /// 임시 연결: 최대 개수와 상관없이 새로 연결하고, 다 쓰면(커서가 닫히면) 풀에 두지 않고 닫는다.
    /// 가용 연결을 모두 쓰는 중에 사용자가 연결을 하나 더 열기로 한 실행에 쓴다
    pub extra: bool,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_size: 5,
            idle_timeout: Duration::from_secs(600),
            validate_after: Duration::from_secs(30),
            acquire_timeout: Duration::from_secs(30),
            extra: false,
        }
    }
}

struct Idle {
    conn: Box<dyn DbConnection>,
    since: Instant,
    /// 마지막으로 살아 있음을 확인한 시각 (반납 또는 keepalive ping)
    checked: Instant,
}

impl Idle {
    fn new(conn: Box<dyn DbConnection>) -> Self {
        let now = Instant::now();
        Self { conn, since: now, checked: now }
    }
}

struct Slot {
    idle: Vec<Idle>,
    sem: Arc<Semaphore>,
    max: usize,
    idle_timeout: Duration,
    in_use: usize,
    /// 열린 커서가 쥐고 있는 연결 수 (풀 자리는 차지하지 않음)
    fetching: usize,
    /// 열려 있는 임시 연결 수 (in_use/fetching 에도 들어 있다)
    extra: usize,
    /// 지금까지 새로 연 연결 수 (재사용 효과 확인용)
    opened: u64,
    /// 풀에서 꺼내 재사용한 횟수
    reused: u64,
}

impl Slot {
    fn new(cfg: &PoolConfig) -> Self {
        Self {
            idle: Vec::new(),
            sem: Arc::new(Semaphore::new(cfg.max_size.max(1))),
            max: cfg.max_size.max(1),
            idle_timeout: cfg.idle_timeout,
            in_use: 0,
            fetching: 0,
            extra: 0,
            opened: 0,
            reused: 0,
        }
    }
}

/// 풀 하나의 상태
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolStats {
    pub max_size: usize,
    pub in_use: usize,
    pub idle: usize,
    /// 열린 커서(가져오는 중인 결과)가 쥐고 있는 연결
    pub fetching: usize,
    /// 최대 개수 밖에서 연 임시 연결 (in_use/fetching 에 포함)
    pub extra: usize,
    pub opened: u64,
    pub reused: u64,
}

#[derive(Default)]
pub struct ConnectionPool {
    slots: Mutex<HashMap<String, Slot>>,
}

/// 풀에서 빌린 연결. drop 되면 풀로 돌아간다 (discard 했으면 닫힌다).
pub struct PooledConnection {
    conn: Option<Box<dyn DbConnection>>,
    key: String,
    pool: Arc<ConnectionPool>,
    _permit: Option<OwnedSemaphorePermit>,
    keep: bool,
    /// 작업(문장 실행, 트랜잭션) 중인지. 작업 도중에 drop 되면(요청이 끊겨 future 가 버려짐)
    /// 연결이 문장 결과를 읽는 중이거나 트랜잭션이 열린 상태일 수 있으므로 풀에 돌려보내지 않고 닫는다
    in_flight: bool,
    /// into_cursor 로 연결을 커서에 넘겼는지
    handed_over: bool,
    /// 임시 연결 (풀 자리 없음, 다 쓰면 닫는다)
    temporary: bool,
    /// 유휴 연결을 재사용했는지 (false 면 새로 연결)
    pub reused: bool,
    /// 연결을 얻는 데 걸린 시간 (대기 + 확인 + 새 연결)
    pub acquire_time: Duration,
}

impl PooledConnection {
    pub fn conn(&mut self) -> &mut dyn DbConnection {
        self.conn.as_deref_mut().expect("connection present until drop")
    }

    /// 풀로 돌려보내지 않고 닫는다 (세션 상태가 바뀌었거나 연결이 끊긴 경우)
    pub fn discard(&mut self) {
        self.keep = false;
    }

    /// 작업을 시작한다. `end_op` 전에 drop 되면 연결을 닫는다 (작업 도중 버려진 연결은 다시 쓰지 않는다)
    pub fn begin_op(&mut self) {
        self.in_flight = true;
    }

    /// 작업이 끝나 연결이 깨끗한 상태임을 표시한다 (트랜잭션을 커밋/롤백했거나 열지 않았음)
    pub fn end_op(&mut self) {
        self.in_flight = false;
    }

    /// 풀에서 떼어 낸다: 연결 수 집계에서 빠지고, 마지막 참조(예: 열린 커서)가 사라질 때 닫힌다.
    pub fn detach(mut self) -> Box<dyn DbConnection> {
        self.keep = false;
        self.conn.take().expect("connection present until drop")
    }

    /// 행이 남은 커서에 이 연결을 맡긴다. 풀 자리(permit)는 바로 돌려주고, 커서가 닫힐 때 연결이 풀로 돌아온다.
    /// `clean_if_partial`: 끝까지 읽지 않고 닫아도 세션이 깨끗한 드라이버인지 (아니면 다 읽었을 때만 재사용)
    pub fn into_cursor(mut self, cursor: Box<dyn RowCursor>, clean_if_partial: bool) -> Box<dyn RowCursor> {
        let conn = self.conn.take().expect("connection present until drop");
        let keep = self.keep && !self.in_flight;
        {
            let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = slots.get_mut(&self.key) {
                slot.in_use = slot.in_use.saturating_sub(1);
                slot.fetching += 1;
            }
        }
        // 이 뒤의 drop 은 permit 만 반납한다 (집계는 위에서 fetching 으로 옮김)
        self.handed_over = true;
        let key = self.key.clone();
        let pool = Arc::clone(&self.pool);
        let temporary = self.temporary;
        drop(self);
        Box::new(PooledCursor {
            cursor: Some(cursor),
            conn: Some(conn),
            key,
            pool,
            keep: keep && !temporary,
            temporary,
            finished: false,
            clean_if_partial,
        })
    }
}

/// 연결을 쥐고 있는 커서. 닫히면(drop) 커서를 먼저 닫고 연결을 풀로 돌려준다.
struct PooledCursor {
    cursor: Option<Box<dyn RowCursor>>,
    conn: Option<Box<dyn DbConnection>>,
    key: String,
    pool: Arc<ConnectionPool>,
    keep: bool,
    /// 임시 연결이면 닫힐 때 풀에 두지 않고 닫는다
    temporary: bool,
    finished: bool,
    clean_if_partial: bool,
}

#[async_trait]
impl RowCursor for PooledCursor {
    fn columns(&self) -> &[ColumnMeta] {
        self.cursor.as_ref().map(|c| c.columns()).unwrap_or(&[])
    }

    fn affected_rows(&self) -> Option<u64> {
        self.cursor.as_ref().and_then(|c| c.affected_rows())
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let cursor = self.cursor.as_mut().ok_or_else(|| DbError::Other("cursor closed".into()))?;
        // 가져오는 도중에 버려지면(요청이 끊김) 결과를 읽다 만 연결이므로 다시 쓰지 않는다
        let keep = std::mem::replace(&mut self.keep, false);
        match cursor.fetch(n).await {
            Ok((rows, done)) => {
                self.keep = keep;
                self.finished |= done;
                Ok((rows, done))
            }
            Err(e) => {
                self.keep = false; // 가져오다 실패한 세션은 재사용하지 않는다
                Err(e)
            }
        }
    }
}

impl Drop for PooledCursor {
    fn drop(&mut self) {
        // 커서(문장/스트림)를 먼저 닫아야 연결을 다른 실행에 줄 수 있다
        drop(self.cursor.take());
        let conn = self.conn.take();
        let keep = self.keep && (self.finished || self.clean_if_partial);
        let mut closing = None;
        {
            let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
            match slots.get_mut(&self.key) {
                Some(slot) => {
                    slot.fetching = slot.fetching.saturating_sub(1);
                    if self.temporary {
                        slot.extra = slot.extra.saturating_sub(1);
                    }
                    match conn {
                        // 유휴 연결은 최대 개수까지만 보관
                        Some(c) if keep && slot.idle.len() < slot.max => slot.idle.push(Idle::new(c)),
                        other => closing = other,
                    }
                }
                None => closing = conn,
            }
        }
        if self.temporary {
            tracing::info!(target: "db_drivers::pool", "closed temporary connection {}", redact_url(&self.key));
        }
        drop(closing);
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let conn = self.conn.take();
        if conn.is_none() && self.handed_over {
            return; // into_cursor 로 커서에 넘김: 집계는 이미 옮겼다 (permit 만 반납됨)
        }
        let mut closing = None;
        {
            let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = slots.get_mut(&self.key) {
                slot.in_use = slot.in_use.saturating_sub(1);
                if self.temporary {
                    slot.extra = slot.extra.saturating_sub(1);
                }
                match conn {
                    Some(c) if self.keep && !self.in_flight && !self.temporary => slot.idle.push(Idle::new(c)),
                    other => closing = other,
                }
            } else {
                closing = conn; // 풀이 닫힌 뒤 돌아온 연결
            }
        }
        // 실제 연결 종료(네트워크)는 잠금 밖에서
        if closing.is_some() {
            tracing::info!(target: "db_drivers::pool", "closed connection {} (not returned to the pool{})", redact_url(&self.key), if self.in_flight { ": dropped mid-operation" } else { "" });
        }
        drop(closing);
    }
}

impl ConnectionPool {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// 연결을 빌린다: 쓸 수 있는 유휴 연결이 있으면 재사용, 없으면 새로 연다.
    /// 최대 개수만큼 사용 중이면 `acquire_timeout` 까지 기다린다.
    pub async fn acquire(
        self: &Arc<Self>,
        factory: &DriverFactory,
        kind: DatabaseKind,
        url: &str,
        cfg: &PoolConfig,
    ) -> Result<PooledConnection, DbError> {
        let start = Instant::now();
        if cfg.extra {
            // 임시 연결: 풀 자리를 기다리지 않고 새로 연다 (유휴 연결도 쓰지 않음)
            let conn = factory.get_driver(kind)?.connect(url).await?;
            {
                let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
                let slot = slots.entry(url.to_string()).or_insert_with(|| Slot::new(cfg));
                slot.in_use += 1;
                slot.extra += 1;
                slot.opened += 1;
                tracing::info!(target: "db_drivers::pool", "opened temporary connection {} (in use {}, fetching {}, max {})", redact_url(url), slot.in_use, slot.fetching, slot.max);
            }
            let mut c = self.wrap(url, conn, None, false, start);
            c.temporary = true;
            return Ok(c);
        }
        let sem = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            let slot = slots.entry(url.to_string()).or_insert_with(|| Slot::new(cfg));
            // 설정이 바뀌었으면 새 한도로 (이미 빌려 간 연결은 이전 한도에서 반납된다)
            if slot.max != cfg.max_size.max(1) {
                slot.max = cfg.max_size.max(1);
                slot.sem = Arc::new(Semaphore::new(slot.max));
            }
            slot.idle_timeout = cfg.idle_timeout;
            Arc::clone(&slot.sem)
        };
        let permit = match tokio::time::timeout(cfg.acquire_timeout, sem.acquire_owned()).await {
            Ok(Ok(p)) => p,
            _ => {
                return Err(DbError::ConnectionError(format!(
                    "connection pool exhausted: all {} connections are in use (waited {}s)",
                    cfg.max_size.max(1),
                    cfg.acquire_timeout.as_secs()
                )))
            }
        };

        // 유휴 연결: 최근에 반납된 것부터. 오래된 것은 닫고, 한동안 쉰 것은 ping 으로 확인
        loop {
            let (candidate, expired) = {
                let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
                let slot = slots.entry(url.to_string()).or_insert_with(|| Slot::new(cfg));
                let expired = take_expired(slot);
                (slot.idle.pop(), expired)
            };
            drop(expired);
            let Some(mut idle) = candidate else { break };
            if idle.since.elapsed() >= cfg.validate_after && idle.conn.ping().await.is_err() {
                continue; // 끊긴 연결은 버리고 다음 후보
            }
            self.mark(url, true);
            return Ok(self.wrap(url, idle.conn, Some(permit), true, start));
        }

        let conn = match factory.get_driver(kind)?.connect(url).await {
            Ok(c) => c,
            Err(e) => {
                self.forget_if_never_connected(url);
                return Err(e);
            }
        };
        self.mark(url, false);
        Ok(self.wrap(url, conn, Some(permit), false, start))
    }

    /// 첫 연결부터 실패한 풀은 지운다: 빈 풀이 남으면 접속 상태가 "접속됨"으로 보인다.
    /// 한 번이라도 연결했던 풀이나 다른 요청이 쓰고 있는 풀은 그대로 둔다
    fn forget_if_never_connected(&self, url: &str) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let unused = slots.get(url).is_some_and(|s| {
            // 실패한 요청이 쥔 자리 하나만 빠져 있어야 한다 (다른 요청이 연결 중이면 남긴다)
            s.opened == 0 && s.in_use == 0 && s.fetching == 0 && s.extra == 0 && s.idle.is_empty() && s.sem.available_permits() + 1 >= s.max
        });
        if unused {
            slots.remove(url);
        }
    }

    fn wrap(
        self: &Arc<Self>,
        url: &str,
        conn: Box<dyn DbConnection>,
        permit: Option<OwnedSemaphorePermit>,
        reused: bool,
        start: Instant,
    ) -> PooledConnection {
        PooledConnection {
            conn: Some(conn),
            key: url.to_string(),
            pool: Arc::clone(self),
            _permit: permit,
            keep: true,
            in_flight: false,
            handed_over: false,
            temporary: false,
            reused,
            acquire_time: start.elapsed(),
        }
    }

    fn mark(&self, url: &str, reused: bool) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.get_mut(url) {
            slot.in_use += 1;
            if reused {
                slot.reused += 1;
            } else {
                slot.opened += 1;
                tracing::info!(target: "db_drivers::pool", "opened connection {} (in use {}/{})", redact_url(url), slot.in_use, slot.max);
            }
        }
    }

    /// 유휴 시간을 넘긴 연결을 닫는다 (주기적으로 호출). 접속마다 가장 최근 연결 하나는 남긴다
    pub fn prune_idle(&self) {
        let expired: Vec<Idle> = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots.values_mut().flat_map(take_expired).collect()
        };
        drop(expired);
    }

    /// `every` 넘게 확인하지 않은 유휴 연결을 ping 해서 살려 둔다 (주기적으로 호출).
    /// 끊긴 연결은 버린다: 풀(접속 상태)은 그대로 두고 다음 실행이 새로 연결한다. 버린 연결 수를 돌려준다.
    pub async fn keepalive(&self, every: Duration, ping_timeout: Duration) -> usize {
        // 잠금을 쥔 채 기다릴 수 없으므로 확인할 연결을 꺼냈다가 돌려 놓는다
        let due: Vec<(String, Idle)> = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            let mut due = Vec::new();
            for (key, slot) in slots.iter_mut() {
                let (stale, fresh): (Vec<Idle>, Vec<Idle>) = std::mem::take(&mut slot.idle).into_iter().partition(|i| i.checked.elapsed() >= every);
                slot.idle = fresh;
                due.extend(stale.into_iter().map(|i| (key.clone(), i)));
            }
            due
        };
        let mut dropped = 0;
        for (key, mut idle) in due {
            let alive = matches!(tokio::time::timeout(ping_timeout, idle.conn.ping()).await, Ok(Ok(())));
            if !alive {
                tracing::info!(target: "db_drivers::pool", "closed idle connection {} (keepalive ping failed)", redact_url(&key));
                dropped += 1;
                continue;
            }
            idle.checked = Instant::now();
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            match slots.get_mut(&key) {
                // 오래 쉰 것부터 앞에 둔다 (빌려줄 때는 뒤에서, 즉 최근 반납된 것부터 꺼낸다)
                Some(slot) if slot.idle.len() < slot.max => slot.idle.insert(0, idle),
                _ => {} // 그 사이 풀이 닫혔거나 가득 참: 닫는다
            }
        }
        dropped
    }

    /// 접속 하나의 풀을 닫는다 (유휴 연결 종료, 사용 중인 연결은 반납될 때 닫힘)
    pub fn close(&self, url: &str) {
        let slot = self.slots.lock().unwrap_or_else(|e| e.into_inner()).remove(url);
        drop(slot);
    }

    /// 조건에 맞는 키의 풀을 모두 닫는다 (예: 비밀번호를 뺀 URL 이 같은 것)
    pub fn close_where(&self, pred: impl Fn(&str) -> bool) {
        let removed: Vec<Slot> = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<String> = slots.keys().filter(|k| pred(k)).cloned().collect();
            keys.into_iter().filter_map(|k| slots.remove(&k)).collect()
        };
        drop(removed);
    }

    pub fn stats(&self, url: &str) -> Option<PoolStats> {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(url).map(|s| PoolStats {
            max_size: s.max,
            in_use: s.in_use,
            idle: s.idle.len(),
            fetching: s.fetching,
            extra: s.extra,
            opened: s.opened,
            reused: s.reused,
        })
    }

    /// 모든 풀 상태 (키 = URL)
    pub fn all_stats(&self) -> Vec<(String, PoolStats)> {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .iter()
            .map(|(k, s)| {
                (k.clone(), PoolStats { max_size: s.max, in_use: s.in_use, idle: s.idle.len(), fetching: s.fetching, extra: s.extra, opened: s.opened, reused: s.reused })
            })
            .collect()
    }
}

/// 유휴 시간을 넘긴 연결을 꺼낸다. 남는 연결이 없으면 가장 최근 것 하나는 남긴다
/// (접속을 끊기 전까지 연결을 유지: keepalive 가 살려 두고, 빌려줄 때 ping 으로 확인한다)
fn take_expired(slot: &mut Slot) -> Vec<Idle> {
    let timeout = slot.idle_timeout;
    let (keep, mut expired): (Vec<Idle>, Vec<Idle>) = std::mem::take(&mut slot.idle).into_iter().partition(|i| i.since.elapsed() < timeout);
    slot.idle = keep;
    if slot.idle.is_empty() {
        if let Some(newest) = expired.iter().enumerate().max_by_key(|(_, i)| i.since).map(|(n, _)| n) {
            slot.idle.push(expired.swap_remove(newest));
        }
    }
    expired
}

/// 로그용 접속 URL: 비밀번호를 뺀다 (`scheme://user:pw@host` → `scheme://user@host`, ADO 형식의 Password=…)
fn redact_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (auth, tail) = rest.split_at(end);
        return match auth.rfind('@') {
            Some(at) => {
                let user = auth[..at].split(':').next().unwrap_or("");
                format!("{scheme}://{user}@{}{tail}", &auth[at + 1..])
            }
            None => url.to_string(),
        };
    }
    url.split(';')
        .filter(|p| !matches!(p.split('=').next().unwrap_or("").trim().to_ascii_lowercase().as_str(), "password" | "pwd"))
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(max: usize) -> PoolConfig {
        PoolConfig { max_size: max, acquire_timeout: Duration::from_millis(200), ..Default::default() }
    }

    fn sqlite_url(tag: &str) -> String {
        let p = std::env::temp_dir().join(format!("dbtool-pool-{tag}-{}.db", std::process::id()));
        format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"))
    }

    #[tokio::test]
    async fn reuses_returned_connections_and_counts() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("reuse");
        {
            let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
            assert!(!c.reused);
            assert_eq!(pool.stats(&url).unwrap().in_use, 1);
        }
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.idle, s.opened), (0, 1, 1));
        let mut c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
        assert!(c.reused);
        c.conn().ping().await.unwrap();
        drop(c);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.idle, s.opened, s.reused), (1, 1, 1));
    }

    #[tokio::test]
    async fn failed_first_connect_leaves_no_pool() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        // 파일 아래 경로는 열 수 없다
        let file = std::env::temp_dir().join(format!("dbtool-pool-notdir-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let url = format!("sqlite://{}/x.db", file.to_string_lossy().replace('\\', "/"));
        assert!(pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.is_err());
        assert!(pool.stats(&url).is_none(), "a pool that never connected must not look connected");
        std::fs::remove_file(&file).ok();
    }

    #[tokio::test]
    async fn discard_and_detach_do_not_return_to_pool() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("discard");
        let mut c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
        c.discard();
        drop(c);
        assert_eq!(pool.stats(&url).unwrap().idle, 0);
        let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
        let raw = c.detach();
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.idle), (0, 0), "detached connection is not counted");
        drop(raw);
    }

    #[tokio::test]
    async fn connection_dropped_mid_operation_is_closed_not_reused() {
        // 요청이 끊겨 작업 도중 버려진 연결(트랜잭션이 열렸을 수 있음)은 풀에 돌아가지 않는다
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("inflight");
        let mut c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
        c.begin_op();
        c.conn().begin_transaction().await.unwrap();
        drop(c); // end_op 없이 버려짐
        assert_eq!(pool.stats(&url).unwrap().idle, 0, "in-flight connection must be closed");
        let mut c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(2)).await.unwrap();
        assert!(!c.reused, "a fresh connection is opened");
        // 끝낸 작업은 그대로 반납된다
        c.begin_op();
        c.conn().ping().await.unwrap();
        c.end_op();
        drop(c);
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
    }

    #[tokio::test]
    async fn waits_when_exhausted_and_times_out() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("max");
        let a = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(1)).await.unwrap();
        let err = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(1)).await.err().unwrap();
        assert!(err.to_string().contains("pool exhausted"), "{err}");
        // 반납하면 기다리던 쪽이 받는다
        let p2 = Arc::clone(&pool);
        let u2 = url.clone();
        let waiter = tokio::spawn(async move {
            let f = DriverFactory::new();
            p2.acquire(&f, DatabaseKind::Sqlite, &u2, &PoolConfig { max_size: 1, acquire_timeout: Duration::from_secs(5), ..Default::default() })
                .await
                .map(|c| c.reused)
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(a);
        assert!(waiter.await.unwrap().unwrap(), "waiter gets the returned connection");
    }

    #[tokio::test]
    async fn extra_connection_opens_beyond_max_and_closes_after_use() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("extra");
        let a = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(1)).await.unwrap();
        // 풀이 다 찼어도 임시 연결은 기다리지 않고 열린다
        let extra = PoolConfig { extra: true, ..cfg(1) };
        let t = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &extra).await.unwrap();
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.extra), (2, 1));
        // 커서로 넘겨도 임시 연결로 센다
        let cursor = t.into_cursor(Box::new(Rows(10, vec![])), true);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.fetching, s.extra), (1, 1, 1));
        // 닫으면 풀에 두지 않는다
        drop(cursor);
        drop(a);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.fetching, s.extra, s.idle), (0, 0, 0, 1));
        // 임시 연결 없이 바로 반납한 경우도 닫는다
        let t = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &extra).await.unwrap();
        assert!(!t.reused, "temporary connection is always new");
        drop(t);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.extra, s.idle), (0, 0, 1));
    }

    struct Rows(usize, Vec<ColumnMeta>);

    #[async_trait]
    impl RowCursor for Rows {
        fn columns(&self) -> &[ColumnMeta] {
            &self.1
        }
        async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
            let take = n.min(self.0);
            self.0 -= take;
            Ok(((0..take).map(|_| RowData { values: vec![] }).collect(), self.0 == 0))
        }
    }

    #[tokio::test]
    async fn cursor_holds_connection_without_a_slot_and_returns_it_on_close() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("cursor");
        let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(1)).await.unwrap();
        let cursor = c.into_cursor(Box::new(Rows(10, vec![])), true);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.fetching, s.idle), (0, 1, 0));
        // 가져오는 중인 결과가 있어도 (max 1) 다른 실행이 풀을 쓴다
        let other = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(1)).await.unwrap();
        assert!(!other.reused);
        drop(other);
        // 커서를 닫으면 연결이 돌아오지만, 유휴 최대(1)를 넘으면 닫는다
        drop(cursor);
        let s = pool.stats(&url).unwrap();
        assert_eq!((s.in_use, s.fetching, s.idle), (0, 0, 1));
    }

    #[tokio::test]
    async fn partially_read_cursor_is_reused_only_when_the_driver_is_clean() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("partial");
        // 끝까지 읽지 않음 + 깨끗하지 않은 드라이버(예: Postgres 트랜잭션 커서) → 닫음
        let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(3)).await.unwrap();
        let mut cur = c.into_cursor(Box::new(Rows(10, vec![])), false);
        cur.fetch(3).await.unwrap();
        drop(cur);
        assert_eq!(pool.stats(&url).unwrap().idle, 0);
        // 끝까지 읽으면 재사용
        let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(3)).await.unwrap();
        let mut cur = c.into_cursor(Box::new(Rows(5, vec![])), false);
        assert!(cur.fetch(10).await.unwrap().1);
        drop(cur);
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
        // 깨끗한 드라이버(Oracle/SQLite)는 중간에 닫아도 재사용
        let c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &cfg(3)).await.unwrap();
        assert!(c.reused);
        let mut cur = c.into_cursor(Box::new(Rows(10, vec![])), true);
        cur.fetch(3).await.unwrap();
        drop(cur);
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
    }

    #[tokio::test]
    async fn prunes_idle_connections_after_timeout() {
        let pool = ConnectionPool::new();
        let factory = DriverFactory::new();
        let url = sqlite_url("prune");
        let short = PoolConfig { idle_timeout: Duration::from_millis(20), ..cfg(2) };
        let a = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &short).await.unwrap();
        let b = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &short).await.unwrap();
        drop(a);
        drop(b);
        assert_eq!(pool.stats(&url).unwrap().idle, 2);
        tokio::time::sleep(Duration::from_millis(40)).await;
        pool.prune_idle();
        // 유휴 시간이 지나도 접속을 끊기 전까지 연결 하나는 남는다
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
        pool.prune_idle();
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
        let mut c = pool.acquire(&factory, DatabaseKind::Sqlite, &url, &short).await.unwrap();
        assert!(c.reused, "the kept connection is reused (validated by ping)");
        c.conn().ping().await.unwrap();
        drop(c);
        pool.close(&url);
        assert!(pool.stats(&url).is_none());
    }

    struct FlakyConn(Arc<std::sync::atomic::AtomicBool>, Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait]
    impl DbConnection for FlakyConn {
        async fn ping(&mut self) -> Result<(), DbError> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                Err(DbError::ConnectionError("gone".into()))
            }
        }
        async fn execute_query(&mut self, _: &str, _: &[db_core::BoundValue], _: tokio_util::sync::CancellationToken) -> Result<db_core::QueryResult, DbError> {
            Err(DbError::Other("unused".into()))
        }
        async fn execute_statement(&mut self, _: &str, _: &[db_core::BoundValue], _: tokio_util::sync::CancellationToken) -> Result<u64, DbError> {
            Err(DbError::Other("unused".into()))
        }
        async fn begin_transaction(&mut self) -> Result<(), DbError> {
            Ok(())
        }
        async fn commit(&mut self) -> Result<(), DbError> {
            Ok(())
        }
        async fn rollback(&mut self) -> Result<(), DbError> {
            Ok(())
        }
        async fn set_auto_commit(&mut self, _: bool) -> Result<(), DbError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn keepalive_pings_idle_connections_and_drops_dead_ones() {
        let pool = ConnectionPool::new();
        let url = "test://keepalive".to_string();
        let healthy = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let pings = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        {
            let mut slots = pool.slots.lock().unwrap();
            let slot = slots.entry(url.clone()).or_insert_with(|| Slot::new(&PoolConfig::default()));
            slot.idle.push(Idle::new(Box::new(FlakyConn(Arc::clone(&healthy), Arc::clone(&pings)))));
        }
        // 최근에 확인한 연결은 건드리지 않는다
        assert_eq!(pool.keepalive(Duration::from_secs(60), Duration::from_secs(1)).await, 0);
        assert_eq!(pings.load(std::sync::atomic::Ordering::SeqCst), 0);
        // 오래 확인하지 않은 연결은 ping 하고 돌려 놓는다
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(pool.keepalive(Duration::from_millis(10), Duration::from_secs(1)).await, 0);
        assert_eq!(pings.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
        // 끊긴 연결은 버리지만 풀(접속 상태)은 남는다
        healthy.store(false, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(pool.keepalive(Duration::from_millis(10), Duration::from_secs(1)).await, 1);
        assert_eq!(pool.stats(&url).unwrap().idle, 0);
        assert!(pool.stats(&url).is_some());
    }

    #[test]
    fn log_urls_never_contain_passwords() {
        assert_eq!(redact_url("postgres://u:p%40ss@h:5432/db?sslmode=require"), "postgres://u@h:5432/db?sslmode=require");
        assert_eq!(redact_url("oracle://scott:ti@ger@host:1521/XE"), "oracle://scott@host:1521/XE");
        assert_eq!(redact_url("Server=db;User Id=sa;Password=secret;Encrypt=true"), "Server=db;User Id=sa;Encrypt=true");
        assert_eq!(redact_url("sqlite://C:/data/a.db"), "sqlite://C:/data/a.db");
    }
}
