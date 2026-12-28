//! 실행 취소: 실행 중인 문장을 취소 신호(CancellationToken)와 경쟁시켜, 취소되면 DB 쪽에서 멈추게 한다.
//!
//! 드라이버가 취소 수단(`DbConnection::cancel_handle`)을 주면 DB 에 취소를 요청하고 실행이 오류로 끝나기를 기다린다.
//! 이때 연결은 그대로 쓸 수 있다. 취소 수단이 없거나(SQL Server) 정해진 시간 안에 멈추지 않으면 실행을 버린다.
//! 드라이버가 이미 커밋을 보냈으면(`CancelHandle::is_committing`) "취소됨"이라고 할 수 없으므로 더 기다린다.
//! 버린 실행의 연결은 상태를 알 수 없으므로 부른 쪽이 닫아야 한다 (연결이 닫히면 DB 가 문장과 트랜잭션을 정리한다).

use db_core::{CancelHandle, DbError};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 취소를 요청한 뒤 실행이 끝나기를 기다리는 최대 시간
pub const CANCEL_WAIT: Duration = Duration::from_secs(10);
/// 취소 요청을 다시 보내는 간격. 요청이 문장 시작보다 먼저 도착하면 DB 는 아무것도 멈추지 않으므로 끝날 때까지 다시 보낸다
const CANCEL_RETRY: Duration = Duration::from_millis(500);

/// 취소하는 동안 이미 커밋을 보냈을 때 결과를 더 기다리는 시간
const COMMIT_WAIT: Duration = Duration::from_secs(3);

/// 취소와 경쟁시킨 실행 결과
pub struct Cancellable<T> {
    pub result: Result<T, DbError>,
    /// false 면 실행을 끝까지 기다리지 못하고 버렸다: 연결 상태를 알 수 없으니 닫아야 한다
    pub clean: bool,
}

/// `fut` 을 실행하다가 `token` 이 취소되면 `handle` 로 DB 에 취소를 요청한다.
/// 취소되어 오류로 끝난 실행은 `DbError::Cancelled` 로 돌려준다. 취소가 닿기 전에 끝난 실행은 원래 결과를 돌려준다.
pub async fn run_cancellable<T, F>(handle: Option<Arc<dyn CancelHandle>>, token: &CancellationToken, fut: F) -> Cancellable<T>
where
    F: Future<Output = Result<T, DbError>>,
{
    run_within(handle, token, fut, CANCEL_WAIT, COMMIT_WAIT).await
}

async fn run_within<T, F>(handle: Option<Arc<dyn CancelHandle>>, token: &CancellationToken, fut: F, cancel_wait: Duration, commit_wait: Duration) -> Cancellable<T>
where
    F: Future<Output = Result<T, DbError>>,
{
    tokio::pin!(fut);
    tokio::select! {
        biased;
        r = &mut fut => return Cancellable { result: r, clean: true },
        _ = token.cancelled() => {}
    }
    let Some(handle) = handle else {
        return Cancellable { result: Err(DbError::Cancelled), clean: false };
    };
    let mut deadline = tokio::time::Instant::now() + cancel_wait;
    let mut commit_seen = false;
    loop {
        // 취소 요청 자체가 멈춰도 기다리는 시간은 넘기지 않는다
        let _ = tokio::time::timeout(CANCEL_RETRY, handle.cancel()).await;
        let wait = tokio::time::Instant::now() + CANCEL_RETRY;
        match tokio::time::timeout_at(wait.min(deadline), &mut fut).await {
            Ok(Ok(v)) => return Cancellable { result: Ok(v), clean: true },
            // 사실을 더 알려 주는 오류는 그대로 둔다
            Ok(Err(e @ (DbError::CancelledWithNote(_) | DbError::CommitUnknown(_) | DbError::RolledBack(_)))) => return Cancellable { result: Err(e), clean: true },
            Ok(Err(_)) => return Cancellable { result: Err(DbError::Cancelled), clean: true },
            Err(_) if tokio::time::Instant::now() >= deadline && handle.is_committing() => {
                if commit_seen {
                    return Cancellable { result: Err(DbError::CommitUnknown("the database did not answer".into())), clean: false };
                }
                commit_seen = true;
                deadline += commit_wait;
            }
            Err(_) if tokio::time::Instant::now() >= deadline => {
                return Cancellable { result: Err(DbError::Cancelled), clean: false };
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counting(Arc<AtomicUsize>, CancellationToken);
    #[async_trait]
    impl CancelHandle for Counting {
        async fn cancel(&self) -> Result<(), DbError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.cancel(); // "DB" 가 문장을 멈춘다
            Ok(())
        }
    }

    #[tokio::test]
    async fn finished_work_is_returned_as_is() {
        let token = CancellationToken::new();
        let r = run_cancellable(None, &token, async { Ok::<_, DbError>(7) }).await;
        assert!(r.clean);
        assert_eq!(r.result.unwrap(), 7);
    }

    #[tokio::test]
    async fn cancel_with_handle_stops_the_statement_and_keeps_the_connection() {
        let token = CancellationToken::new();
        let stopped = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let handle: Arc<dyn CancelHandle> = Arc::new(Counting(calls.clone(), stopped.clone()));
        let work = async move {
            stopped.cancelled().await;
            Err::<(), _>(DbError::QueryError("canceling statement due to user request".into()))
        };
        let t = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            t.cancel();
        });
        let r = run_cancellable(Some(handle), &token, work).await;
        assert!(r.clean, "the driver stopped the statement: connection is still usable");
        assert!(matches!(r.result, Err(DbError::Cancelled)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// 커밋을 보낸 뒤 응답이 없는 드라이버
    struct Committing;
    #[async_trait]
    impl CancelHandle for Committing {
        async fn cancel(&self) -> Result<(), DbError> {
            Ok(())
        }
        fn is_committing(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_commit_already_sent_is_not_reported_as_cancelled() {
        let token = CancellationToken::new();
        token.cancel();
        let ms = Duration::from_millis;
        // 기다리는 시간을 조금 넘겨 끝난 커밋: 원래 결과
        let late = async {
            tokio::time::sleep(ms(300)).await;
            Ok::<_, DbError>(7)
        };
        let r = run_within(Some(Arc::new(Committing)), &token, late, ms(100), ms(5000)).await;
        assert!(r.clean && matches!(r.result, Ok(7)));
        // 끝내 답이 없음: 취소됐다고 하지 않는다
        let r = run_within(Some(Arc::new(Committing)), &token, std::future::pending::<Result<(), DbError>>(), ms(50), ms(50)).await;
        assert!(!r.clean && matches!(r.result, Err(DbError::CommitUnknown(_))));
    }

    #[tokio::test]
    async fn cancel_without_handle_abandons_the_work() {
        let token = CancellationToken::new();
        token.cancel();
        let r = run_cancellable(None, &token, std::future::pending::<Result<(), DbError>>()).await;
        assert!(!r.clean, "work was dropped: the connection must be closed");
        assert!(matches!(r.result, Err(DbError::Cancelled)));
    }
}
