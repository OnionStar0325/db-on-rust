//! 접속(URL)별 커넥션 풀.
//!
//! - 키는 접속 URL(비밀번호 포함) 하나. 접속 정보마다 최대 개수/유휴 시간을 따로 줄 수 있다 ([`PoolConfig`]).
//! - 빌린 연결([`PooledConnection`])은 drop 될 때 풀로 돌아간다. 상태가 의심스러운 연결은 `discard()` 로 버린다.
//! - 오래 쉬던 연결은 빌려줄 때 `ping` 으로 확인하고, 유휴 시간을 넘긴 연결은 닫는다(`prune_idle`).
//! - 남은 커서가 연결을 계속 쓰는 경우에는 `detach()` 로 풀에서 떼어 낸다 (커서가 끝나면 닫힘).

use db_core::{DatabaseKind, DbConnection, DbError};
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

    /// 풀에서 떼어 낸다: 연결 수 집계에서 빠지고, 마지막 참조(예: 열린 커서)가 사라질 때 닫힌다.
    pub fn detach(mut self) -> Box<dyn DbConnection> {
        self.keep = false;
        self.conn.take().expect("connection present until drop")
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let conn = self.conn.take();
        let mut closing = None;
        {
            let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = slots.get_mut(&self.key) {
                slot.in_use = slot.in_use.saturating_sub(1);
                match conn {
                    Some(c) if self.keep => slot.idle.push(Idle { conn: c, since: Instant::now() }),
                    other => closing = other,
                }
            } else {
                closing = conn; // 풀이 닫힌 뒤 돌아온 연결
            }
        }
        // 실제 연결 종료(네트워크)는 잠금 밖에서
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
                (k.clone(), PoolStats { max_size: s.max, in_use: s.in_use, idle: s.idle.len(), opened: s.opened, reused: s.reused })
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
}
