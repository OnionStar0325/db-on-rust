use crate::cancel::run_cancellable;
use crate::mssql::MssqlDriver;
use crate::mysql::MysqlDriver;
use crate::oracle::OracleDriver;
use crate::postgres::PostgresDriver;
use crate::pool::{ConnectionPool, PoolConfig, PooledConnection};
use crate::sqlite::SqliteDriver;
use db_core::{BoundValue, DatabaseKind, DbConnection, DbDriver, DbError, QueryResult, RowCursor};
use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// 드라이버 레지스트리 및 팩토리 (복제해도 드라이버는 공유)
#[derive(Clone)]
pub struct DriverFactory {
    drivers: HashMap<DatabaseKind, Arc<dyn DbDriver>>,
}

impl Default for DriverFactory {
    fn default() -> Self {
        let mut factory = Self {
            drivers: HashMap::new(),
        };

        factory.register(Arc::new(PostgresDriver));
        factory.register(Arc::new(MysqlDriver));
        factory.register(Arc::new(SqliteDriver));
        factory.register(Arc::new(MssqlDriver));
        factory.register(Arc::new(OracleDriver));

        factory
    }
}

impl DriverFactory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, driver: Arc<dyn DbDriver>) {
        self.drivers.insert(driver.kind(), driver);
    }

    pub fn get_driver(&self, kind: DatabaseKind) -> Result<Arc<dyn DbDriver>, DbError> {
        self.drivers
            .get(&kind)
            .cloned()
            .ok_or_else(|| DbError::UnsupportedDriver(format!("{:?}", kind)))
    }
}

/// 멀티 DB 동시 병렬 쿼리 실행기
pub struct ParallelQueryExecutor;

#[derive(Debug)]
pub struct QueryTarget {
    pub id: String,
    pub kind: DatabaseKind,
    pub connection_url: String,
    pub sql: String,
    pub params: Vec<BoundValue>,
    /// 본 쿼리 직전에 같은 세션에서 실행할 문장들 (예: Oracle `EXPLAIN PLAN FOR ...`)
    pub pre: Vec<String>,
    /// 커넥션 풀 설정. None 이면 풀을 쓰지 않고 새로 연결한다 (접속 테스트, CLI)
    pub pool: Option<PoolConfig>,
}

/// 실행에 쓸 연결: 풀에서 빌렸거나 새로 연 것
enum Checkout {
    Pooled(PooledConnection),
    Fresh(Box<dyn DbConnection>),
}

impl Checkout {
    fn conn(&mut self) -> &mut dyn DbConnection {
        match self {
            Checkout::Pooled(p) => p.conn(),
            Checkout::Fresh(c) => c.as_mut(),
        }
    }

    /// 풀 연결이면 작업 시작을 표시한다 (작업 도중 버려지면 풀에 돌아가지 않음)
    fn begin_op(&mut self) {
        if let Checkout::Pooled(p) = self {
            p.begin_op();
        }
    }
}

async fn checkout(
    factory: &DriverFactory,
    pool: Option<&Arc<ConnectionPool>>,
    target: &QueryTarget,
) -> Result<(Checkout, Duration), DbError> {
    let start = Instant::now();
    match (pool, &target.pool) {
        (Some(pool), Some(cfg)) => {
            let c = pool.acquire(factory, target.kind, &target.connection_url, cfg).await?;
            let t = c.acquire_time;
            Ok((Checkout::Pooled(c), t))
        }
        _ => {
            let c = factory.get_driver(target.kind)?.connect(&target.connection_url).await?;
            Ok((Checkout::Fresh(c), start.elapsed()))
        }
    }
}

/// 세션 상태를 바꾸는 문장인지. 이런 연결은 풀에 돌려보내지 않는다
/// (풀이 없을 때처럼 문장마다 깨끗한 세션에서 실행되도록: 열린 트랜잭션/세션 설정이 다른 실행에 섞이지 않게).
pub fn alters_session(kind: DatabaseKind, sql: &str) -> bool {
    let head: String = sql
        .trim_start()
        .chars()
        .take(40)
        .collect::<String>()
        .to_ascii_lowercase();
    let starts = |w: &str| head.starts_with(w) && head[w.len()..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
    // Oracle 의 BEGIN 은 PL/SQL 블록 (자동 커밋), 다른 DB 의 BEGIN 은 트랜잭션 시작
    (kind != DatabaseKind::Oracle && starts("begin"))
        || starts("start")
        || starts("set")
        || starts("use")
        || starts("savepoint")
        || starts("lock")
        || head.starts_with("alter session")
        || head.starts_with("pragma")
        || head.starts_with("attach")
        || head.starts_with("detach")
        || head.starts_with("create temp")
        || head.starts_with("create global temporary")
        || head.starts_with("declare global temporary")
}

/// 커서를 끝까지 읽지 않고 닫아도 세션이 깨끗한 드라이버인지.
/// - Oracle/SQLite: 커서를 닫으면 문장이 정리된다.
/// - Postgres: 커서를 `BEGIN` + `DECLARE` 로 열고 끝까지 읽어야 `COMMIT` 하므로, 중간에 닫으면 트랜잭션이 남는다.
/// - MySQL/MSSQL: 남은 결과 스트림을 버리는 동작이 드라이버마다 달라 확실하지 않다.
fn clean_if_partial(kind: DatabaseKind) -> bool {
    matches!(kind, DatabaseKind::Oracle | DatabaseKind::Sqlite)
}

/// 취소됐다고 알릴 결과를 사실에 맞춘다: Oracle 의 DDL 과 PL/SQL 은 스스로 커밋하므로 되돌리지 못할 수 있다
pub(crate) fn explain_cancel<T>(kind: DatabaseKind, sql: &str, result: Result<T, DbError>) -> Result<T, DbError> {
    match result {
        Err(DbError::Cancelled) if kind == DatabaseKind::Oracle && db_core::oracle_can_commit_itself(sql) => Err(DbError::CancelledWithNote(
            "DDL and PL/SQL can commit on their own: changes this statement already committed remain, and it may still finish on the server. Check the data".into(),
        )),
        r => r,
    }
}

/// 실행이 끝난 연결 정리: 세션을 바꿨거나 취소됐거나 오류 후 응답이 없으면 풀에서 버린다
async fn settle(mut c: Checkout, kind: DatabaseKind, sqls: &[&str], cancelled: bool, failed: bool) {
    if let Checkout::Pooled(p) = &mut c {
        p.end_op();
        let mut drop_it = cancelled || sqls.iter().any(|s| alters_session(kind, s));
        if !drop_it && failed {
            drop_it = tokio::time::timeout(Duration::from_secs(5), p.conn().ping()).await.map_or(true, |r| r.is_err());
        }
        if drop_it {
            p.discard();
        }
    }
}

#[derive(Debug)]
pub struct ExecutionOutcome {
    pub target_id: String,
    pub result: Result<QueryResult, DbError>,
}

impl ParallelQueryExecutor {
    /// 여러 대상 DB에 동시에 쿼리를 발송하고 비동기로 결과를 수집 (풀 없이 매번 새로 연결)
    pub async fn execute_parallel(
        factory: &DriverFactory,
        targets: Vec<QueryTarget>,
        cancel_token: CancellationToken,
    ) -> Vec<ExecutionOutcome> {
        Self::execute_parallel_pooled(factory, None, targets, cancel_token).await
    }

    /// 여러 대상 DB에 동시에 쿼리를 발송한다. `pool` 과 대상의 풀 설정이 있으면 풀에서 연결을 빌린다.
    pub async fn execute_parallel_pooled(
        factory: &DriverFactory,
        pool: Option<&Arc<ConnectionPool>>,
        targets: Vec<QueryTarget>,
        cancel_token: CancellationToken,
    ) -> Vec<ExecutionOutcome> {
        let mut tasks = Vec::new();

        for target in targets {
            let token = cancel_token.clone();
            let factory = factory.clone();
            let pool = pool.cloned();

            tasks.push(tokio::spawn(async move {
                let result = run_one(&factory, pool.as_ref(), &target, token).await;
                ExecutionOutcome { target_id: target.id, result }
            }));
        }

        let mut results = Vec::new();
        for task in tasks {
            if let Ok(outcome) = task.await {
                results.push(outcome);
            }
        }

        results
    }
}

/// 대상 하나 실행: 연결 확보 → 선행 문장 → 본 문장. 시간은 전체/DB/연결로 나눠 채운다.
async fn run_one(
    factory: &DriverFactory,
    pool: Option<&Arc<ConnectionPool>>,
    target: &QueryTarget,
    token: CancellationToken,
) -> Result<QueryResult, DbError> {
    let start = Instant::now();
    let (mut c, connect_time) = checkout(factory, pool, target).await?;
    c.begin_op();
    // 취소 신호가 오면 DB 쪽에서 문장을 멈춘다 (cancel.rs). 취소되면 settle 이 연결을 풀에 돌려보내지 않는다
    let handle = c.conn().cancel_handle();
    let run = run_cancellable(handle, &token, async {
        run_pre(c.conn(), &target.pre, &token).await?;
        let db_start = Instant::now();
        let mut r = c.conn().execute_query(&target.sql, &target.params, token.clone()).await?;
        r.db_time_ms = db_start.elapsed().as_millis() as u64;
        Ok::<_, DbError>(r)
    })
    .await;
    let result = explain_cancel(target.kind, &target.sql, run.result);
    let sqls: Vec<&str> = target.pre.iter().map(String::as_str).chain(std::iter::once(target.sql.as_str())).collect();
    settle(c, target.kind, &sqls, token.is_cancelled() || !run.clean, result.is_err()).await;
    result.map(|mut r| {
        r.connect_time_ms = connect_time.as_millis() as u64;
        r.execution_time_ms = start.elapsed().as_millis() as u64;
        r
    })
}

/// 커서를 열어 첫 `fetch_size` 행만 가져온다 (풀 없이 새로 연결).
/// 남은 행이 있으면 열려 있는 커서를 함께 돌려주고, 모두 읽었으면 `None` 이다.
pub async fn execute_first_chunk(
    factory: &DriverFactory,
    target: &QueryTarget,
    fetch_size: usize,
    cancel_token: CancellationToken,
) -> Result<(QueryResult, Option<Box<dyn RowCursor>>), DbError> {
    execute_first_chunk_pooled(factory, None, target, fetch_size, cancel_token).await
}

/// 커서를 열어 첫 `fetch_size` 행만 가져온다. 풀이 있으면 연결을 빌리고,
/// 커서가 남으면(행이 더 있음) 그 연결은 커서가 계속 쓰므로 풀에서 떼어 낸다.
pub async fn execute_first_chunk_pooled(
    factory: &DriverFactory,
    pool: Option<&Arc<ConnectionPool>>,
    target: &QueryTarget,
    fetch_size: usize,
    cancel_token: CancellationToken,
) -> Result<(QueryResult, Option<Box<dyn RowCursor>>), DbError> {
    let start = Instant::now();
    let (mut c, connect_time) = checkout(factory, pool, target).await?;
    c.begin_op();
    let handle = c.conn().cancel_handle();
    let run = run_cancellable(handle, &cancel_token, async {
        run_pre(c.conn(), &target.pre, &cancel_token).await?;
        let db_start = Instant::now();
        let mut cursor = c.conn().open_cursor(&target.sql, &target.params, cancel_token.clone()).await?;
        let (rows, done) = cursor.fetch(fetch_size).await?;
        Ok::<_, DbError>((cursor, rows, done, db_start.elapsed()))
    })
    .await;
    // 취소되어 실행을 버렸으면 연결 상태를 알 수 없다
    let cancelled = cancel_token.is_cancelled() || !run.clean;
    let opened = explain_cancel(target.kind, &target.sql, run.result);

    let sqls: Vec<&str> = target.pre.iter().map(String::as_str).chain(std::iter::once(target.sql.as_str())).collect();
    let (cursor, rows, done, db_time) = match opened {
        Ok(v) => v,
        Err(e) => {
            settle(c, target.kind, &sqls, cancelled, true).await;
            return Err(e);
        }
    };
    let columns = cursor.columns().to_vec();
    // 결과 집합이 없는 문장(DML 등)의 반영 행 수
    let affected_rows = cursor.affected_rows().unwrap_or(0);
    if done {
        // 끝난 커서를 먼저 닫고 연결을 돌려준다
        drop(cursor);
        settle(c, target.kind, &sqls, cancelled, false).await;
        let result = QueryResult {
            columns,
            total_rows: rows.len(),
            rows,
            affected_rows,
            execution_time_ms: start.elapsed().as_millis() as u64,
            db_time_ms: db_time.as_millis() as u64,
            connect_time_ms: connect_time.as_millis() as u64,
        };
        return Ok((result, None));
    }
    // 커서가 연결(세션)을 계속 쓴다: 커서에 연결을 맡기고(풀 자리는 반납), 커서가 닫히면 풀로 돌아온다.
    // 세션을 바꾼 문장이면 재사용하지 않는다.
    let cursor = match c {
        Checkout::Pooled(mut p) => {
            p.end_op();
            if cancelled || sqls.iter().any(|s| alters_session(target.kind, s)) {
                p.discard();
            }
            p.into_cursor(cursor, clean_if_partial(target.kind))
        }
        Checkout::Fresh(conn) => {
            drop(conn);
            cursor
        }
    };

    let result = QueryResult {
        columns,
        total_rows: rows.len(),
        rows,
        affected_rows,
        execution_time_ms: start.elapsed().as_millis() as u64,
        db_time_ms: db_time.as_millis() as u64,
        connect_time_ms: connect_time.as_millis() as u64,
    };
    Ok((result, Some(cursor)))
}

/// 선행 문장들을 같은 연결에서 순서대로 실행한다.
async fn run_pre(
    conn: &mut dyn db_core::DbConnection,
    pre: &[String],
    cancel: &CancellationToken,
) -> Result<(), DbError> {
    for stmt in pre {
        conn.execute_statement(stmt, &[], cancel.clone()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_altering_statements_are_not_returned_to_the_pool() {
        use DatabaseKind::*;
        for (kind, sql) in [
            (Postgres, "BEGIN"),
            (Mysql, "START TRANSACTION"),
            (Postgres, "SET search_path TO hr"),
            (Mysql, "use shop"),
            (Oracle, "ALTER SESSION SET CURRENT_SCHEMA = HR"),
            (Sqlite, "PRAGMA foreign_keys = ON"),
            (Postgres, "  lock table t in exclusive mode"),
        ] {
            assert!(alters_session(kind, sql), "{kind:?}: {sql}");
        }
        for (kind, sql) in [
            (Oracle, "BEGIN NULL; END;"), // PL/SQL 블록 (자동 커밋)
            (Postgres, "SELECT * FROM settings"),
            (Postgres, "UPDATE users SET a = 1"),
            (Mysql, "SELECT user_settings FROM t"),
            (Oracle, "beginning_balance"), // 단어 일부는 아님
        ] {
            assert!(!alters_session(kind, sql), "{kind:?}: {sql}");
        }
    }
}
