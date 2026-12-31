//! 수동 커밋 모드 세션 (콘솔 탭마다 하나).
//!
//! - 커넥션 풀과 분리되어 있다: 풀에서 빌리지 않고 직접 연결하며, 풀의 한도/집계에 들어가지 않고 풀로 돌아가지도 않는다.
//!   (열린 트랜잭션을 쥔 연결이 풀에 섞이면 다른 실행이 그 트랜잭션 안에서 돌게 된다)
//! - 세션이 닫히면(마지막 참조가 drop) 연결이 닫히고, 커밋하지 않은 변경은 DB 가 롤백한다.

use db_core::{
    ends_transaction_sql, fate_of_ended_transaction, is_commit_sql, is_read_only_sql, mentions_transaction_end, AbandonedStatement, BufferedCursor, DataValue, DatabaseKind, DbConnection, DbError, QueryResult, RowCursor,
    TransactionFate,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use crate::cancel::run_cancellable;
use crate::factory::{DriverFactory, QueryTarget};

pub struct TxSession {
    pub kind: DatabaseKind,
    pub url: String,
    conn: Box<dyn DbConnection>,
    /// 커밋/롤백하지 않은 변경이 있을 수 있는지 (조회만 했으면 false)
    pub pending: bool,
    /// 이 세션 연결을 쓰는 서버 커서 ID. 다음 실행/커밋/롤백 전에 닫아야 한다 (커서가 연결을 잡고 있을 수 있음)
    pub cursor_id: Option<String>,
    /// 세션을 연 뒤 첫 실행에 한 번 보고할 연결 시간
    connect_time: Option<Duration>,
    /// 작업(실행/Apply/커밋/롤백) 중인지. 작업 도중 요청이 끊겨 future 가 버려지면 true 로 남는다
    in_flight: bool,
    /// 취소하면서 실행을 버려 연결 상태를 알 수 없음 (다시 쓰지 않고 닫는다)
    broken: bool,
    /// 취소한 문장이 서버에서 아직 끝나지 않았을 수 있다. 끝나면 그 문장만 되돌려지므로, 그 전의 변경을 지키려고 세션을 남긴다
    abandoned: bool,
    /// 버린 문장이 Apply 의 문장이었다: 끝나면 그 Apply 전체를 되돌려야 한다
    undo_apply_later: bool,
    /// 앞선 문장이 실패하면서 DB 가 커밋하지 않은 변경을 롤백했다: 새로 바꾼 것 없이 커밋하면 성공이라고 하지 않는다
    lost: bool,
    /// 상태를 알 수 없던 이전 세션을 닫고 새로 연 세션인지 (다음 응답에서 한 번 알린다)
    reset_notice: bool,
}

pub type SharedTxSession = Arc<tokio::sync::Mutex<TxSession>>;

/// 커서를 끝까지 읽지 않고 닫아도 세션이 깨끗하고, 커서가 세션 연결을 함께 쓸 수 있는 드라이버.
/// 나머지(MySQL/MSSQL)는 결과를 모두 읽은 뒤 잘라서 돌려준다.
fn streams_in_session(kind: DatabaseKind) -> bool {
    matches!(kind, DatabaseKind::Postgres | DatabaseKind::Oracle | DatabaseKind::Sqlite)
}

impl TxSession {
    /// 이전 작업이 도중에 버려졌거나 취소로 실행을 버린 세션: 연결 상태를 알 수 없으므로 닫아야 한다
    pub fn is_unusable(&self) -> bool {
        self.in_flight || self.broken
    }

    /// 쉬고 있는 세션 연결을 ping 해서 살려 둔다 (DB 서버나 방화벽의 유휴 끊김 방지).
    /// 열린 트랜잭션은 건드리지 않는다. ping 오류(예: 실패한 트랜잭션 안)는 무시하고,
    /// 응답이 없어 ping 을 버렸으면 연결 상태를 알 수 없으므로 다음 사용 때 새로 연다
    pub async fn keepalive_ping(&mut self, timeout: Duration) -> bool {
        if self.is_unusable() || self.abandoned || self.cursor_id.is_some() {
            return false;
        }
        match tokio::time::timeout(timeout, self.conn.ping()).await {
            Ok(r) => r.is_ok(),
            Err(_) => {
                self.broken = true;
                false
            }
        }
    }

    /// 상태를 알 수 없던 세션을 닫고 새로 열었으면 true (한 번만)
    pub fn take_reset_notice(&mut self) -> bool {
        std::mem::take(&mut self.reset_notice)
    }

    /// 작업 시작: 취소 수단을 받아 두고 작업 중으로 표시한다
    fn begin_work(&mut self) -> Option<std::sync::Arc<dyn db_core::CancelHandle>> {
        self.in_flight = true;
        self.conn.cancel_handle()
    }

    /// 작업 끝: 취소하면서 실행을 버렸으면(clean=false) 세션을 못 쓰게 표시한다.
    /// 그 전에 커밋하지 않은 변경이 있고 드라이버가 버린 문장만 되돌려 줄 수 있으면(Oracle) 세션을 남긴다
    fn end_work(&mut self, clean: bool) {
        self.in_flight = false;
        if !clean {
            if self.pending && self.conn.abandoned_statement() != AbandonedStatement::Unknown {
                self.abandoned = true;
            } else {
                self.broken = true;
            }
        }
    }

    /// 취소한 문장이 서버에서 아직 실행 중인지 (잠금을 기다리는 중 등)
    pub fn is_waiting_for_cancelled(&self) -> bool {
        self.abandoned && self.conn.abandoned_statement() == AbandonedStatement::Running
    }

    /// 세션을 쓰기 전에: 버린 문장이 끝났는지 확인하고, 아직이면 기다리지 않고 오류를 돌려준다
    async fn settle_abandoned(&mut self) -> Result<(), DbError> {
        if !self.abandoned {
            return Ok(());
        }
        match self.conn.abandoned_statement() {
            AbandonedStatement::Running => return Err(DbError::TransactionError(STILL_WAITING.into())),
            AbandonedStatement::AllRolledBack => self.pending = false,
            AbandonedStatement::Undone if self.undo_apply_later => self.undo_apply(true).await?,
            AbandonedStatement::Undone | AbandonedStatement::Unknown => {}
        }
        (self.abandoned, self.undo_apply_later) = (false, false);
        Ok(())
    }

    /// 취소한 실행의 결과를 사실에 맞춘다
    fn cancel_result<T>(&mut self, cancel: &CancellationToken, result: Result<T, DbError>) -> Result<T, DbError> {
        if self.abandoned {
            return Err(DbError::CancelledWithNote(STILL_WAITING.into()));
        }
        if result.is_err() && cancel.is_cancelled() && !self.broken && self.conn.abandoned_statement() == AbandonedStatement::AllRolledBack {
            self.pending = false;
        }
        result
    }

    /// 실행한 문장들로 대기 중인 변경 여부를 갱신한다 (실패한 쓰기도 트랜잭션 상태를 바꿀 수 있어 포함)
    fn track(&mut self, sqls: &[&str]) {
        for s in sqls {
            if ends_transaction_sql(s) {
                self.pending = false;
            } else if !is_read_only_sql(s) {
                self.pending = true;
            }
        }
    }

    /// DB 에 열린 트랜잭션이 있는지 묻는다. 묻는 도중 요청이 끊기거나 답이 없으면 연결을 다시 쓰지 않는다
    async fn transaction_open(&mut self, ask: bool) -> Option<bool> {
        let working = std::mem::replace(&mut self.in_flight, true);
        let open = tokio::time::timeout(STATE_WAIT, self.conn.transaction_open(ask)).await;
        self.in_flight = working;
        open.unwrap_or_else(|_| {
            self.broken = true;
            None
        })
    }

    /// 문장을 실행하기 전에: 커밋하지 않은 변경이 있는 트랜잭션이 정말 열려 있는지 (문장이 실패하면 잃을 것이 있는지)
    async fn has_changes(&mut self) -> bool {
        self.pending && self.transaction_open(false).await == Some(true)
    }

    /// 실행한 뒤 대기 중인 변경 여부를 DB 의 실제 상태에 맞춘다. `had` 는 실행하기 전의 `has_changes` 다.
    /// 문장이 실패하면서 트랜잭션이 사라졌으면 앞선 변경이 어떻게 됐는지 오류에 덧붙인다
    async fn settle_transaction<T>(&mut self, had: bool, sql: &str, result: Result<T, DbError>) -> Result<T, DbError> {
        if self.broken || self.abandoned {
            return result;
        }
        let e = match result {
            Ok(v) => {
                if mentions_transaction_end(sql) {
                    self.lost = false;
                }
                // SQL Server: 겹친 트랜잭션의 COMMIT 과 저장점으로 돌아가는 ROLLBACK 은 트랜잭션을 끝내지 않는다
                if self.kind == DatabaseKind::Mssql && ends_transaction_sql(sql) {
                    self.pending = self.transaction_open(true).await == Some(true);
                }
                return Ok(v);
            }
            Err(e) => e,
        };
        match self.transaction_open(true).await {
            Some(true) => {
                // 실패한 COMMIT, ROLLBACK (SQLite 의 database is locked 등): 변경은 그대로 남아 있다
                self.pending |= had;
                return Err(e);
            }
            Some(false) => self.pending = false,
            None => return Err(e),
        }
        let note = match fate_of_ended_transaction(self.kind, sql) {
            _ if !had => return Err(e),
            TransactionFate::Committed => return Err(e),
            TransactionFate::RolledBack => ALL_ROLLED_BACK,
            TransactionFate::Unsure => TRANSACTION_ENDED,
        };
        self.lost = true;
        Err(DbError::TransactionLost(Box::new(e), note))
    }

    /// 커밋하기 전에: 앞선 변경이 이미 롤백됐고 그 뒤로 커밋할 것이 없으면 오류를 돌려준다
    async fn check_lost(&mut self) -> Result<(), DbError> {
        if std::mem::take(&mut self.lost) && (!self.pending || self.transaction_open(true).await == Some(false)) {
            self.pending = false;
            return Err(DbError::RolledBack(LOST_BEFORE.into()));
        }
        Ok(())
    }

    /// 실행을 시작하기 전에 확인할 것. 잃을 변경이 있는지 돌려준다
    async fn prepare_run(&mut self, target: &QueryTarget) -> Result<bool, DbError> {
        self.settle_abandoned().await?;
        if self.lost && is_commit_sql(&target.sql) {
            self.check_lost().await?;
        }
        Ok(self.has_changes().await)
    }

    async fn run_pre(&mut self, target: &QueryTarget, cancel: &CancellationToken) -> Result<(), DbError> {
        for stmt in &target.pre {
            self.conn.execute_statement(stmt, &[], cancel.clone()).await?;
        }
        Ok(())
    }

    fn sqls(target: &QueryTarget) -> Vec<&str> {
        target.pre.iter().map(String::as_str).chain(std::iter::once(target.sql.as_str())).collect()
    }

    /// 전체 결과를 한 번에 가져온다
    pub async fn execute(&mut self, target: &QueryTarget, cancel: CancellationToken) -> Result<QueryResult, DbError> {
        let had = self.prepare_run(target).await?;
        let start = Instant::now();
        let handle = self.begin_work();
        let run = run_cancellable(handle, &cancel, async {
            self.run_pre(target, &cancel).await?;
            let db_start = Instant::now();
            let mut r = self.conn.execute_query(&target.sql, &target.params, cancel.clone()).await?;
            r.db_time_ms = db_start.elapsed().as_millis() as u64;
            Ok::<_, DbError>(r)
        })
        .await;
        self.end_work(run.clean);
        self.track(&Self::sqls(target));
        let result = self.cancel_result(&cancel, run.result);
        let result = self.settle_transaction(had, &target.sql, result).await;
        let connect = self.connect_time.take().unwrap_or_default();
        result.map(|mut r| {
            r.connect_time_ms = connect.as_millis() as u64;
            r.execution_time_ms = (start.elapsed() + connect).as_millis() as u64;
            r
        })
    }

    /// 첫 `fetch_size` 행만 가져온다. 남은 행이 있으면 커서를 함께 돌려준다 (커서는 세션 연결을 함께 쓴다).
    pub async fn execute_first_chunk(
        &mut self,
        target: &QueryTarget,
        fetch_size: usize,
        cancel: CancellationToken,
    ) -> Result<(QueryResult, Option<Box<dyn RowCursor>>), DbError> {
        let had = self.prepare_run(target).await?;
        let start = Instant::now();
        let handle = self.begin_work();
        let kind = self.kind;
        let run = run_cancellable(handle, &cancel, async {
            self.run_pre(target, &cancel).await?;
            let db_start = Instant::now();
            let mut cursor: Box<dyn RowCursor> = if streams_in_session(kind) {
                self.conn.open_cursor(&target.sql, &target.params, cancel.clone()).await?
            } else {
                let r = self.conn.execute_query(&target.sql, &target.params, cancel.clone()).await?;
                if r.columns.is_empty() {
                    // 결과 집합이 없는 문장: 영향받은 행 수를 그대로 돌려준다
                    return Ok((None, r, db_start.elapsed()));
                }
                Box::new(BufferedCursor::new(r.columns, r.rows))
            };
            let (rows, done) = cursor.fetch(fetch_size).await?;
            let columns = cursor.columns().to_vec();
            let affected_rows = cursor.affected_rows().unwrap_or(0);
            let result = QueryResult { total_rows: rows.len(), columns, rows, affected_rows, ..Default::default() };
            Ok::<_, DbError>(((!done).then_some(cursor), result, db_start.elapsed()))
        })
        .await;
        self.end_work(run.clean);
        self.track(&Self::sqls(target));
        let opened = self.cancel_result(&cancel, run.result);
        let opened = self.settle_transaction(had, &target.sql, opened).await;
        let connect = self.connect_time.take().unwrap_or_default();
        let (cursor, mut result, db_time) = opened?;
        result.db_time_ms = db_time.as_millis() as u64;
        result.connect_time_ms = connect.as_millis() as u64;
        result.execution_time_ms = (start.elapsed() + connect).as_millis() as u64;
        Ok((result, cursor))
    }

    pub async fn commit(&mut self) -> Result<(), DbError> {
        self.settle_abandoned().await?;
        self.check_lost().await?;
        self.in_flight = true;
        let r = self.conn.commit().await;
        self.in_flight = false;
        // 서버가 모두 롤백했으면 커밋은 실패지만 남은 변경도 없다
        if matches!(r, Ok(()) | Err(DbError::RolledBack(_))) {
            self.pending = false;
        }
        r
    }

    pub async fn rollback(&mut self) -> Result<(), DbError> {
        self.settle_abandoned().await?;
        self.in_flight = true;
        let r = self.conn.rollback().await;
        self.in_flight = false;
        r?;
        (self.pending, self.lost) = (false, false);
        Ok(())
    }

    async fn stmt(&mut self, sql: &str) -> Result<u64, DbError> {
        self.conn.execute_statement(sql, &[], CancellationToken::new()).await
    }

    /// Apply 전에 세이브포인트를 건다. 걸었으면 true.
    /// MSSQL 은 열린 트랜잭션이 없으면 세이브포인트를 걸 수 없으므로 false (그때 롤백하면 이번 Apply 만 버려진다).
    async fn set_savepoint(&mut self) -> Result<bool, DbError> {
        match self.kind {
            DatabaseKind::Mssql => {
                let r = self.conn.execute_query("SELECT @@TRANCOUNT", &[], CancellationToken::new()).await?;
                let open = matches!(r.rows.first().and_then(|row| row.values.first()), Some(DataValue::Int(n)) if *n > 0);
                if open {
                    self.stmt(&format!("SAVE TRANSACTION {APPLY_SAVEPOINT}")).await?;
                }
                Ok(open)
            }
            // PostgreSQL/SQLite 는 드라이버가 SAVEPOINT 앞에서 트랜잭션을 연다 (수동 커밋 모드)
            _ => self.stmt(&format!("SAVEPOINT {APPLY_SAVEPOINT}")).await.map(|_| true),
        }
    }

    /// 이번 Apply 의 변경만 되돌린다
    async fn undo_apply(&mut self, savepoint: bool) -> Result<(), DbError> {
        if !savepoint {
            return self.conn.rollback().await;
        }
        let sql = match self.kind {
            DatabaseKind::Mssql => format!("ROLLBACK TRANSACTION {APPLY_SAVEPOINT}"),
            _ => format!("ROLLBACK TO SAVEPOINT {APPLY_SAVEPOINT}"),
        };
        self.stmt(&sql).await.map(|_| ())
    }

    /// 그리드 변경 SQL 을 이 세션의 트랜잭션 안에서 실행한다 (커밋하지 않는다).
    /// 각 문장은 정확히 1행에 반영되어야 하고, 아니면 이번 Apply 의 변경만 세이브포인트로 되돌린다
    /// (그 전에 세션에서 실행한 변경은 그대로 남는다).
    pub async fn apply(&mut self, sqls: Vec<String>) -> ApplyOutcome {
        self.apply_cancellable(sqls, &CancellationToken::new()).await
    }

    /// `apply` 와 같되, `cancel` 이 취소되면 남은 문장을 실행하지 않고 이번 Apply 의 변경을 되돌린다.
    /// 실행 중인 문장은 DB 쪽에서 멈출 수 있는 드라이버(취소 수단이 있음)면 멈추고, 아니면(SQL Server) 끝날 때까지 기다린다:
    /// 중간에 끊으면 연결 상태를 알 수 없어 세이브포인트로 되돌릴 수 없고,
    /// 세션 전체(그 전의 커밋하지 않은 변경 포함)를 버려야 하기 때문이다.
    pub async fn apply_cancellable(&mut self, sqls: Vec<String>, cancel: &CancellationToken) -> ApplyOutcome {
        let stmts = sqls.into_iter().map(|s| (s, Vec::new())).collect();
        self.apply_bound(stmts, cancel, &|_| {}).await
    }

    /// `apply_cancellable` 와 같되 문장마다 바인드 값을 함께 받고(문장 재사용), 각 문장을 실행하기 직전에
    /// `progress(순번)` 을 부른다 (화면의 진행 표시용)
    pub async fn apply_bound(
        &mut self,
        stmts: Vec<(String, Vec<db_core::BoundValue>)>,
        cancel: &CancellationToken,
        progress: &(dyn Fn(usize) + Send + Sync),
    ) -> ApplyOutcome {
        self.in_flight = true;
        let out = self.apply_inner(stmts, cancel, progress).await;
        self.in_flight = false;
        out
    }

    async fn apply_inner(
        &mut self,
        stmts: Vec<(String, Vec<db_core::BoundValue>)>,
        cancel: &CancellationToken,
        progress: &(dyn Fn(usize) + Send + Sync),
    ) -> ApplyOutcome {
        let can_cancel = self.conn.cancel_handle().is_some();
        let mut done = Vec::new();
        if let Err(e) = self.settle_abandoned().await {
            return ApplyOutcome { statements: done, error: Some(e.to_string()) };
        }
        let had = self.has_changes().await;
        let savepoint = match self.set_savepoint().await {
            Ok(s) => s,
            Err(e) => return ApplyOutcome { statements: done, error: Some(e.to_string()) },
        };
        let opened = self.transaction_open(false).await == Some(true);
        let mut failure = None;
        for (i, (sql, params)) in stmts.into_iter().enumerate() {
            if cancel.is_cancelled() {
                failure = Some(APPLY_CANCELLED.to_string());
                break;
            }
            progress(i);
            let run = if can_cancel {
                let handle = self.conn.cancel_handle();
                let r = run_cancellable(handle, cancel, self.conn.execute_statement(&sql, &params, cancel.clone())).await;
                if !r.clean {
                    self.end_work(false);
                    self.in_flight = true;
                }
                r.result
            } else {
                self.conn.execute_statement(&sql, &params, CancellationToken::new()).await
            };
            match run {
                Ok(1) => done.push((sql, 1)),
                Err(DbError::Cancelled) => {
                    done.push((sql, 0));
                    failure = Some(APPLY_CANCELLED.to_string());
                    break;
                }
                Ok(n) => {
                    done.push((sql, n));
                    failure = Some(format!("{n} row(s) affected (expected 1): the row was changed or deleted by someone else."));
                    break;
                }
                Err(e) => {
                    done.push((sql, 0));
                    failure = Some(e.to_string());
                    break;
                }
            }
        }
        // 마지막 문장 뒤에 취소된 경우도 되돌린다 (아직 커밋하지 않았으므로 되돌릴 수 있다)
        if failure.is_none() && cancel.is_cancelled() {
            failure = Some(APPLY_CANCELLED.to_string());
        }
        let Some(msg) = failure else {
            // 세이브포인트 해제 (Oracle/MSSQL 은 해제 문장이 없다). 실패해도 결과에는 영향 없다
            if !matches!(self.kind, DatabaseKind::Oracle | DatabaseKind::Mssql) {
                let _ = self.stmt(&format!("RELEASE SAVEPOINT {APPLY_SAVEPOINT}")).await;
            }
            self.pending = true;
            return ApplyOutcome { statements: done, error: None };
        };
        if self.abandoned {
            self.undo_apply_later = true;
            return ApplyOutcome { statements: done, error: Some(format!("{msg} {STILL_WAITING}")) };
        }
        if self.broken {
            // 실행을 버린 연결은 되돌릴 수 없다: 세션을 닫으면 DB 가 트랜잭션 전체를 롤백한다
            self.pending = false;
            return ApplyOutcome {
                statements: done,
                error: Some(format!("{msg} {SESSION_CLOSED}")),
            };
        }
        // DB 가 트랜잭션 전체를 롤백했으면 되돌릴 세이브포인트도 없다
        if opened && self.transaction_open(true).await == Some(false) {
            (self.pending, self.lost) = (false, had);
            let note = if had { ALL_ROLLED_BACK } else { "Rolled back." };
            return ApplyOutcome { statements: done, error: Some(format!("{msg} {note}")) };
        }
        let error = match self.undo_apply(savepoint).await {
            Ok(()) if savepoint => format!("{msg} This apply was rolled back; earlier changes in the transaction are kept."),
            Ok(()) => {
                self.pending = false;
                format!("{msg} Rolled back.")
            }
            Err(e) => {
                self.pending = true;
                format!("{msg} Could not roll back this apply ({e}): commit or roll back the transaction yourself.")
            }
        };
        ApplyOutcome { statements: done, error: Some(error) }
    }
}

/// 취소한 문장이 서버에서 끝나지 않은 세션의 안내
const STILL_WAITING: &str = "The server has not stopped the cancelled statement yet (it is probably waiting for another session's lock). \
    It will be undone when it ends, and your earlier uncommitted changes are kept. Commit again after that, or roll back now to discard everything";

/// 트랜잭션 상태를 물을 때 답을 기다리는 시간
const STATE_WAIT: Duration = Duration::from_secs(10);

/// 연결 상태를 알 수 없어 세션을 닫았을 때 오류 메시지에 붙이는 안내
pub const SESSION_CLOSED: &str = "The session connection was closed; all uncommitted changes in this console were rolled back.";

// 위 문장과 아래 세 문장은 화면이 그대로 찾아 번역한다 (frontend/src/utils/serverNotes.ts)
const ALL_ROLLED_BACK: &str = "The database rolled back the whole transaction: all uncommitted changes, including earlier ones, were discarded";
const TRANSACTION_ENDED: &str = "The database ended the transaction while running this statement: changes it had not committed by then were discarded. Check the data";
const LOST_BEFORE: &str = "the database had already rolled back the transaction when an earlier statement failed or was cancelled";

const APPLY_SAVEPOINT: &str = "dbtool_apply";

/// 사용자가 Apply 를 취소했을 때의 오류 메시지 (뒤에 롤백 결과가 붙는다)
pub const APPLY_CANCELLED: &str = "Cancelled by user.";

/// 세션 안에서 실행한 Apply 결과
#[derive(Debug)]
pub struct ApplyOutcome {
    /// (실행한 SQL, 영향받은 행 수)
    pub statements: Vec<(String, u64)>,
    pub error: Option<String>,
}

struct Entry {
    /// 접속 URL (세션 잠금 없이 찾을 수 있게 따로 둔다)
    url: String,
    session: SharedTxSession,
    /// 마지막으로 브라우저가 이 세션을 쓰거나 살아 있다고 알린 시각
    last_seen: Instant,
    /// 마지막으로 이 세션을 알린 브라우저(페이지) ID
    client: Option<String>,
}

/// 비활성 브라우저 때문에 강제로 닫은 세션
pub struct ReapedSession {
    pub id: String,
    pub client: Option<String>,
    pub session: SharedTxSession,
}

/// 콘솔 탭(세션 ID)별 수동 커밋 세션
#[derive(Default)]
pub struct TxSessions {
    map: Mutex<HashMap<String, Entry>>,
}

impl TxSessions {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 세션을 찾는다. 찾으면 사용 시각을 갱신한다 (브라우저가 쓰고 있다는 뜻)
    pub fn get(&self, id: &str) -> Option<SharedTxSession> {
        self.map().get_mut(id).map(|e| {
            e.last_seen = Instant::now();
            Arc::clone(&e.session)
        })
    }

    /// `id` 의 세션을 돌려준다. 없으면 새로 연결해 수동 커밋 모드로 연다.
    /// 다른 접속에 묶인 세션이 있으면: 대기 중인 변경이 없을 때만 닫고 새로 열며, 있으면 오류다.
    pub async fn open(&self, factory: &DriverFactory, id: &str, kind: DatabaseKind, url: &str) -> Result<SharedTxSession, DbError> {
        let mut reset = false;
        if let Some(existing) = self.get(id) {
            let s = existing.lock().await;
            if s.is_unusable() {
                // 이전 작업이 도중에 버려졌거나 취소로 실행을 버린 세션: 연결 상태를 알 수 없으므로 닫고 새로 연다
                // (닫히면 DB 가 커밋하지 않은 변경을 롤백한다)
                drop(s);
                self.remove(id);
                reset = true;
            } else if s.url == url && s.kind == kind {
                drop(s);
                return Ok(existing);
            } else if s.pending {
                return Err(DbError::TransactionError(
                    "this console has uncommitted changes on another connection. Commit or roll back first.".into(),
                ));
            } else {
                drop(s);
                self.remove(id);
            }
        }

        let start = Instant::now();
        let mut conn = factory.get_driver(kind)?.connect(url).await?;
        conn.set_auto_commit(false).await?;
        let session = Arc::new(tokio::sync::Mutex::new(TxSession {
            kind,
            url: url.to_string(),
            conn,
            pending: false,
            cursor_id: None,
            connect_time: Some(start.elapsed()),
            in_flight: false,
            broken: false,
            abandoned: false,
            undo_apply_later: false,
            lost: false,
            reset_notice: reset,
        }));
        // 동시에 같은 세션을 연 쪽이 있으면 먼저 들어간 것을 쓴다 (이쪽 연결은 닫힌다)
        let mut map = self.map();
        let entry = map
            .entry(id.to_string())
            .or_insert(Entry { url: url.to_string(), session, last_seen: Instant::now(), client: None });
        Ok(Arc::clone(&entry.session))
    }

    /// 세션을 목록에서 뺀다. 마지막 참조가 사라지면 연결이 닫힌다 (커밋하지 않은 변경은 DB 가 롤백).
    pub fn remove(&self, id: &str) -> Option<SharedTxSession> {
        self.map().remove(id).map(|e| e.session)
    }

    /// 조건에 맞는 접속 URL 의 세션을 모두 닫는다 (접속 정보 수정/삭제)
    pub fn close_where(&self, pred: impl Fn(&str) -> bool) {
        let removed: Vec<Entry> = {
            let mut map = self.map();
            let ids: Vec<String> = map.iter().filter(|(_, e)| pred(&e.url)).map(|(k, _)| k.clone()).collect();
            ids.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        drop(removed);
    }

    /// 접속 URL 이 조건에 맞는 세션 목록 (세션 ID, 세션). 목록에서 빼지는 않는다.
    pub fn find_where(&self, pred: impl Fn(&str) -> bool) -> Vec<(String, SharedTxSession)> {
        self.map().iter().filter(|(_, e)| pred(&e.url)).map(|(k, e)| (k.clone(), Arc::clone(&e.session))).collect()
    }

    /// 브라우저가 살아 있다고 알린다: 그 브라우저가 가진 세션들의 시각과 소유 브라우저를 갱신하고,
    /// 열려 있는 세션을 돌려준다 (없는 ID 는 빠진다: 닫혔거나 강제 종료됨)
    pub fn heartbeat(&self, client: &str, ids: &[String]) -> Vec<(String, SharedTxSession)> {
        let now = Instant::now();
        let mut map = self.map();
        ids.iter()
            .filter_map(|id| {
                let e = map.get_mut(id)?;
                e.last_seen = now;
                e.client = Some(client.to_string());
                Some((id.clone(), Arc::clone(&e.session)))
            })
            .collect()
    }

    /// `timeout` 동안 브라우저가 쓰지도 알리지도 않은 세션을 목록에서 빼서 돌려준다.
    /// 호출한 쪽이 롤백하고 버리면 연결이 닫힌다.
    pub fn reap_inactive(&self, timeout: Duration) -> Vec<ReapedSession> {
        let mut map = self.map();
        let ids: Vec<String> = map.iter().filter(|(_, e)| e.last_seen.elapsed() >= timeout).map(|(k, _)| k.clone()).collect();
        ids.into_iter()
            .filter_map(|id| map.remove(&id).map(|e| ReapedSession { id, client: e.client, session: e.session }))
            .collect()
    }

    /// 실행 중이 아닌 세션을 모두 ping 한다 (주기적으로 호출). 응답한 세션 수를 돌려준다
    pub async fn keepalive(&self, ping_timeout: Duration) -> usize {
        let sessions: Vec<SharedTxSession> = self.map().values().map(|e| Arc::clone(&e.session)).collect();
        let mut alive = 0;
        for session in sessions {
            // 실행 중인 세션은 건너뛴다 (그 실행이 연결을 쓰고 있음)
            let Ok(mut s) = session.try_lock() else { continue };
            if s.keepalive_ping(ping_timeout).await {
                alive += 1;
            }
        }
        alive
    }

    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::{ConnectionPool, PoolConfig};

    fn sqlite_url(tag: &str) -> String {
        let p = std::env::temp_dir().join(format!("dbtool-tx-{tag}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        format!("sqlite://{}", p.to_string_lossy().replace('\\', "/"))
    }

    fn target(url: &str, sql: &str) -> QueryTarget {
        QueryTarget {
            id: "t".into(),
            kind: DatabaseKind::Sqlite,
            connection_url: url.into(),
            sql: sql.into(),
            params: vec![],
            pre: vec![],
            pool: None,
        }
    }

    async fn count(factory: &DriverFactory, url: &str) -> i64 {
        let mut c = factory.get_driver(DatabaseKind::Sqlite).unwrap().connect(url).await.unwrap();
        let r = c.execute_query("SELECT COUNT(*) FROM t", &[], CancellationToken::new()).await.unwrap();
        match &r.rows[0].values[0] {
            db_core::DataValue::Int(n) => *n,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn manual_session_holds_changes_until_commit_and_rolls_back() {
        let factory = DriverFactory::new();
        let url = sqlite_url("manual");
        {
            let mut c = factory.get_driver(DatabaseKind::Sqlite).unwrap().connect(&url).await.unwrap();
            c.execute_statement("CREATE TABLE t (a INTEGER)", &[], CancellationToken::new()).await.unwrap();
        }
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab-1", DatabaseKind::Sqlite, &url).await.unwrap();
        let mut g = s.lock().await;

        g.execute(&target(&url, "SELECT * FROM t"), CancellationToken::new()).await.unwrap();
        assert!(!g.pending, "a read does not leave pending changes");

        g.execute(&target(&url, "INSERT INTO t VALUES (1)"), CancellationToken::new()).await.unwrap();
        assert!(g.pending);
        g.rollback().await.unwrap();
        assert!(!g.pending);
        assert_eq!(count(&factory, &url).await, 0, "rolled back");

        // 커밋 뒤에도 수동 모드가 유지된다
        g.execute(&target(&url, "INSERT INTO t VALUES (2)"), CancellationToken::new()).await.unwrap();
        g.commit().await.unwrap();
        g.execute(&target(&url, "INSERT INTO t VALUES (3)"), CancellationToken::new()).await.unwrap();
        assert!(g.pending);
        drop(g);
        drop(s);
        // 세션을 닫으면 커밋하지 않은 변경은 버려진다
        sessions.remove("tab-1");
        assert_eq!(count(&factory, &url).await, 1);
    }

    #[tokio::test]
    async fn sessions_do_not_touch_the_pool() {
        let factory = DriverFactory::new();
        let pool = ConnectionPool::new();
        let url = sqlite_url("isolated");
        drop(pool.acquire(&factory, DatabaseKind::Sqlite, &url, &PoolConfig::default()).await.unwrap());
        let before = pool.stats(&url).unwrap();

        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab-1", DatabaseKind::Sqlite, &url).await.unwrap();
        s.lock().await.execute(&target(&url, "CREATE TABLE x (a INTEGER)"), CancellationToken::new()).await.unwrap();
        drop(s);
        sessions.remove("tab-1");

        assert_eq!(pool.stats(&url).unwrap(), before, "pool counters unchanged");
    }

    #[tokio::test]
    async fn rebinding_to_another_connection_needs_no_pending_changes() {
        let factory = DriverFactory::new();
        let (a, b) = (sqlite_url("bind-a"), sqlite_url("bind-b"));
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &a).await.unwrap();
        s.lock().await.execute(&target(&a, "CREATE TABLE t (a INTEGER)"), CancellationToken::new()).await.unwrap();
        drop(s);
        assert!(sessions.open(&factory, "tab", DatabaseKind::Sqlite, &b).await.is_err());
        sessions.get("tab").unwrap().lock().await.commit().await.unwrap();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &b).await.unwrap();
        assert_eq!(s.lock().await.url, b);
        assert_eq!(sessions.len(), 1);
    }

    #[tokio::test]
    async fn first_chunk_cursor_shares_the_session() {
        let factory = DriverFactory::new();
        let url = sqlite_url("chunk");
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &url).await.unwrap();
        let mut g = s.lock().await;
        g.execute(&target(&url, "CREATE TABLE t (a INTEGER)"), CancellationToken::new()).await.unwrap();
        g.execute(&target(&url, "INSERT INTO t VALUES (1),(2),(3)"), CancellationToken::new()).await.unwrap();
        let (r, cursor) = g.execute_first_chunk(&target(&url, "SELECT a FROM t"), 2, CancellationToken::new()).await.unwrap();
        assert_eq!(r.rows.len(), 2, "uncommitted rows are visible in the session");
        let mut cursor = cursor.expect("one row left");
        assert_eq!(cursor.fetch(10).await.unwrap().0.len(), 1);
        drop(cursor);
        g.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn apply_keeps_earlier_changes_and_undoes_only_a_failed_apply() {
        let factory = DriverFactory::new();
        let url = sqlite_url("apply");
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &url).await.unwrap();
        let mut g = s.lock().await;
        g.execute(&target(&url, "CREATE TABLE t (a INTEGER)"), CancellationToken::new()).await.unwrap();
        g.commit().await.unwrap();
        g.execute(&target(&url, "INSERT INTO t VALUES (1)"), CancellationToken::new()).await.unwrap();

        // 성공한 Apply: 커밋하지 않고 대기
        let ok = g.apply(vec!["INSERT INTO t VALUES (2)".into()]).await;
        assert!(ok.error.is_none(), "{:?}", ok.error);
        assert!(g.pending);

        // 실패한 Apply (0행): 이번 Apply 만 되돌린다
        let bad = g.apply(vec!["INSERT INTO t VALUES (3)".into(), "UPDATE t SET a = 9 WHERE a = 100".into()]).await;
        assert!(bad.error.as_deref().unwrap().contains("0 row(s)"), "{:?}", bad.error);
        let r = g.execute(&target(&url, "SELECT a FROM t ORDER BY a"), CancellationToken::new()).await.unwrap();
        assert_eq!(r.rows.len(), 2, "rows 1 and 2 stay, 3 is undone");
        assert!(g.pending);

        g.commit().await.unwrap();
        drop(g);
        assert_eq!(count(&factory, &url).await, 2);
    }

    #[tokio::test]
    async fn cancelled_apply_is_undone_and_earlier_changes_stay() {
        let factory = DriverFactory::new();
        let url = sqlite_url("apply_cancel");
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &url).await.unwrap();
        let mut g = s.lock().await;
        g.execute(&target(&url, "CREATE TABLE t (a INTEGER)"), CancellationToken::new()).await.unwrap();
        g.commit().await.unwrap();
        g.execute(&target(&url, "INSERT INTO t VALUES (1)"), CancellationToken::new()).await.unwrap();

        // 시작 전에 취소된 Apply: 아무 문장도 반영되지 않는다
        let cancel = CancellationToken::new();
        cancel.cancel();
        let out = g.apply_cancellable(vec!["INSERT INTO t VALUES (2)".into()], &cancel).await;
        assert!(out.error.as_deref().unwrap().starts_with(APPLY_CANCELLED), "{:?}", out.error);
        assert!(out.statements.is_empty());
        let r = g.execute(&target(&url, "SELECT a FROM t"), CancellationToken::new()).await.unwrap();
        assert_eq!(r.rows.len(), 1, "earlier uncommitted row stays, cancelled apply adds nothing");
        assert!(g.pending);

        g.commit().await.unwrap();
        drop(g);
        assert_eq!(count(&factory, &url).await, 1);
    }

    #[tokio::test]
    async fn inactive_sessions_are_reaped_and_heartbeat_keeps_them() {
        let factory = DriverFactory::new();
        let url = sqlite_url("reap");
        let sessions = TxSessions::new();
        sessions.open(&factory, "a", DatabaseKind::Sqlite, &url).await.unwrap();
        sessions.open(&factory, "b", DatabaseKind::Sqlite, &url).await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let alive = sessions.heartbeat("client-1", &["a".to_string(), "gone".to_string()]);
        assert_eq!(alive.len(), 1);
        let reaped = sessions.reap_inactive(Duration::from_millis(50));
        assert_eq!(reaped.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["b"]);
        assert!(sessions.get("a").is_some());
        assert!(sessions.get("b").is_none());
    }

    #[tokio::test]
    async fn find_where_lists_sessions_by_url_and_close_where_closes_them() {
        let factory = DriverFactory::new();
        let sessions = TxSessions::new();
        let (a, b) = (sqlite_url("find-a"), sqlite_url("find-b"));
        sessions.open(&factory, "tab-1", DatabaseKind::Sqlite, &a).await.unwrap();
        sessions.open(&factory, "tab-2", DatabaseKind::Sqlite, &a).await.unwrap();
        sessions.open(&factory, "tab-3", DatabaseKind::Sqlite, &b).await.unwrap();

        let mut ids: Vec<String> = sessions.find_where(|u| u == a).into_iter().map(|(id, _)| id).collect();
        ids.sort();
        assert_eq!(ids, vec!["tab-1", "tab-2"]);
        assert_eq!(sessions.len(), 3, "find_where does not remove");

        sessions.close_where(|u| u == a);
        assert!(sessions.find_where(|u| u == a).is_empty());
        assert!(sessions.get("tab-3").is_some(), "other connection untouched");
    }

    #[tokio::test]
    async fn keepalive_pings_idle_sessions_without_touching_open_transactions() {
        let factory = DriverFactory::new();
        let url = sqlite_url("keepalive");
        let sessions = TxSessions::new();
        let s = sessions.open(&factory, "tab", DatabaseKind::Sqlite, &url).await.unwrap();
        {
            let mut g = s.lock().await;
            g.execute(&target(&url, "CREATE TABLE t (a INTEGER)"), CancellationToken::new()).await.unwrap();
            g.commit().await.unwrap();
            g.execute(&target(&url, "INSERT INTO t VALUES (1)"), CancellationToken::new()).await.unwrap();
            assert!(g.pending);
        }
        assert_eq!(sessions.keepalive(Duration::from_secs(5)).await, 1);
        // 실행 중(잠긴) 세션은 건너뛴다
        let held = s.lock().await;
        assert_eq!(sessions.keepalive(Duration::from_secs(5)).await, 0);
        drop(held);
        // 대기 중인 변경은 그대로 남아 커밋된다
        let mut g = s.lock().await;
        assert!(g.pending && !g.is_unusable());
        g.commit().await.unwrap();
        drop(g);
        assert_eq!(count(&factory, &url).await, 1);
    }
}
