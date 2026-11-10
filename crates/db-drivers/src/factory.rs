use crate::mssql::MssqlDriver;
use crate::mysql::MysqlDriver;
use crate::oracle::OracleDriver;
use crate::postgres::PostgresDriver;
use crate::sqlite::SqliteDriver;
use db_core::{BoundValue, DatabaseKind, DbDriver, DbError, QueryResult};
use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// 드라이버 레지스트리 및 팩토리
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
}

#[derive(Debug)]
pub struct ExecutionOutcome {
    pub target_id: String,
    pub result: Result<QueryResult, DbError>,
}

impl ParallelQueryExecutor {
    /// 여러 대상 DB에 동시에 쿼리를 발송하고 비동기로 결과를 수집
    pub async fn execute_parallel(
        factory: &DriverFactory,
        targets: Vec<QueryTarget>,
        cancel_token: CancellationToken,
    ) -> Vec<ExecutionOutcome> {
        let mut tasks = Vec::new();

        for target in targets {
            let driver_result = factory.get_driver(target.kind);
            let token = cancel_token.clone();

            tasks.push(tokio::spawn(async move {
                let outcome = match driver_result {
                    Ok(driver) => match driver.connect(&target.connection_url).await {
                        Ok(mut conn) => {
                            let res = conn.execute_query(&target.sql, &target.params, token).await;
                            ExecutionOutcome {
                                target_id: target.id,
                                result: res,
                            }
                        }
                        Err(e) => ExecutionOutcome {
                            target_id: target.id,
                            result: Err(e),
                        },
                    },
                    Err(e) => ExecutionOutcome {
                        target_id: target.id,
                        result: Err(e),
                    },
                };
                outcome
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
