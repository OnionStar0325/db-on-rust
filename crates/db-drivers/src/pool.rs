//! 접속(URL)별 커넥션 풀.
//!
//! - 키는 접속 URL(비밀번호 포함) 하나. 접속 정보마다 최대 개수/유휴 시간을 따로 줄 수 있다 ([`PoolConfig`]).
//! - 빌린 연결([`PooledConnection`])은 drop 될 때 풀로 돌아간다. 상태가 의심스러운 연결은 `discard()` 로 버린다.
//! - 오래 쉬던 연결은 빌려줄 때 `ping` 으로 확인하고, 유휴 시간을 넘긴 연결은 닫는다(`prune_idle`).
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
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_size: 5,
            idle_timeout: Duration::from_secs(600),
            validate_after: Duration::from_secs(30),
            acquire_timeout: Duration::from_secs(30),
        }
    }
}

struct Idle {
    conn: Box<dyn DbConnection>,
    since: Instant,
}

struct Slot {
    idle: Vec<Idle>,
    sem: Arc<Semaphore>,
    max: usize,
    idle_timeout: Duration,
    in_use: usize,
    /// 열린 커서가 쥐고 있는 연결 수 (풀 자리는 차지하지 않음)
    fetching: usize,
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
        drop(self);
        Box::new(PooledCursor {
            cursor: Some(cursor),
            conn: Some(conn),
            key,
            pool,
            keep,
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
                    match conn {
                        // 유휴 연결은 최대 개수까지만 보관
                        Some(c) if keep && slot.idle.len() < slot.max => slot.idle.push(Idle { conn: c, since: Instant::now() }),
                        other => closing = other,
                    }
                }
                None => closing = conn,
            }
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
                match conn {
                    Some(c) if self.keep && !self.in_flight => slot.idle.push(Idle { conn: c, since: Instant::now() }),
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
            return Ok(self.wrap(url, idle.conn, permit, true, start));
        }

        let conn = factory.get_driver(kind)?.connect(url).await?;
        self.mark(url, false);
        Ok(self.wrap(url, conn, permit, false, start))
    }

    fn wrap(
        self: &Arc<Self>,
        url: &str,
        conn: Box<dyn DbConnection>,
        permit: OwnedSemaphorePermit,
        reused: bool,
        start: Instant,
    ) -> PooledConnection {
        PooledConnection {
            conn: Some(conn),
            key: url.to_string(),
            pool: Arc::clone(self),
            _permit: Some(permit),
            keep: true,
            in_flight: false,
            handed_over: false,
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

    /// 유휴 시간을 넘긴 연결을 모두 닫는다 (주기적으로 호출)
    pub fn prune_idle(&self) {
        let expired: Vec<Idle> = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots.values_mut().flat_map(take_expired).collect()
        };
        drop(expired);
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
                (k.clone(), PoolStats { max_size: s.max, in_use: s.in_use, idle: s.idle.len(), fetching: s.fetching, opened: s.opened, reused: s.reused })
            })
            .collect()
    }
}

fn take_expired(slot: &mut Slot) -> Vec<Idle> {
    let timeout = slot.idle_timeout;
    let (keep, expired): (Vec<Idle>, Vec<Idle>) = std::mem::take(&mut slot.idle).into_iter().partition(|i| i.since.elapsed() < timeout);
    slot.idle = keep;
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
        drop(pool.acquire(&factory, DatabaseKind::Sqlite, &url, &short).await.unwrap());
        assert_eq!(pool.stats(&url).unwrap().idle, 1);
        tokio::time::sleep(Duration::from_millis(40)).await;
        pool.prune_idle();
        assert_eq!(pool.stats(&url).unwrap().idle, 0);
        pool.close(&url);
        assert!(pool.stats(&url).is_none());
    }

    #[test]
    fn log_urls_never_contain_passwords() {
        assert_eq!(redact_url("postgres://u:p%40ss@h:5432/db?sslmode=require"), "postgres://u@h:5432/db?sslmode=require");
        assert_eq!(redact_url("oracle://scott:ti@ger@host:1521/XE"), "oracle://scott@host:1521/XE");
        assert_eq!(redact_url("Server=db;User Id=sa;Password=secret;Encrypt=true"), "Server=db;User Id=sa;Encrypt=true");
        assert_eq!(redact_url("sqlite://C:/data/a.db"), "sqlite://C:/data/a.db");
    }
}
