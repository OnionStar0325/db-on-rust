use crate::cursor::{BufferedCursor, RowCursor};
use crate::error::DbError;
use crate::model::{BoundValue, ColumnMeta, DatabaseKind, PackageMeta, QueryResult, RoutineMeta, SequenceMeta, SynonymMeta, TableMeta};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

/// 실행 중인 문장을 DB 쪽에서 멈추는 수단. 문장을 실행하는 태스크와 다른 태스크에서 부른다
/// (연결을 빌려 쓰는 중이어도 부를 수 있도록 연결과 따로 둔다).
#[async_trait]
pub trait CancelHandle: Send + Sync {
    /// 지금 실행 중인 문장을 취소해 달라고 DB 에 요청한다. 실행 중인 문장이 없으면 아무 일도 하지 않는다.
    /// 취소된 문장은 원래 실행 호출에서 오류로 끝난다.
    async fn cancel(&self) -> Result<(), DbError>;

    /// 문장이 끝나 커밋을 보낸 뒤인지. 이때는 취소됐다고 알릴 수 없으므로 결과를 더 기다린다
    fn is_committing(&self) -> bool {
        false
    }
}

/// 취소한 뒤 끝나기를 기다리지 못하고 버린 문장의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbandonedStatement {
    /// 알 수 없다: 연결을 닫아야 한다
    Unknown,
    /// 아직 서버에서 실행 중이다. 끝나면 드라이버가 그 문장의 변경만 되돌린다
    Running,
    /// 끝났고 그 문장의 변경만 되돌렸다
    Undone,
    /// 문장이 스스로 트랜잭션을 끝낸 뒤여서 남은 변경을 모두 롤백했다
    AllRolledBack,
}

/// 단일 데이터베이스 연결 인스턴스 인터페이스
#[async_trait]
pub trait DbConnection: Send + Sync {
    /// 실행 중인 문장을 DB 쪽에서 취소할 수단. 지원하지 않는 드라이버는 None 이며,
    /// 그때 호출하는 쪽은 실행을 버리고 연결을 닫아서 멈춘다 (연결이 닫히면 DB 가 문장과 트랜잭션을 정리한다)
    fn cancel_handle(&self) -> Option<std::sync::Arc<dyn CancelHandle>> {
        None
    }

    /// 취소하면서 버린 문장이 지금 어떤 상태인지 (수동 커밋 세션이 그 전의 변경을 지킬 수 있는지 판단한다)
    fn abandoned_statement(&self) -> AbandonedStatement {
        AbandonedStatement::Unknown
    }

    /// 단일 쿼리 실행 (즉각 취소를 위한 CancellationToken 전달)
    async fn execute_query(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError>;

    /// 커서를 열어 결과를 청크 단위로 가져온다 (대용량 결과를 한 번에 메모리에 올리지 않기 위함).
    /// 기본 구현은 전체 결과를 읽은 뒤 잘라서 내보내며, 드라이버가 네이티브 스트리밍을 지원하면 재정의한다.
    async fn open_cursor(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let result = self.execute_query(sql, params, cancel_token).await?;
        Ok(Box::new(BufferedCursor::from_result(result)))
    }

    /// DML/DDL 구문 실행 (영향받은 행 수 반환). UPDATE 는 값이 그대로인 행도 센다: 그리드 변경이 행을 찾았는지 이 수로 판단한다.
    /// 사용자가 실행한 문장의 행 수(`execute_query`, `open_cursor`)는 DB 가 알려 주는 수 그대로다 (MySQL 은 바뀐 행만 센다)
    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<u64, DbError>;

    /// 트랜잭션 관리
    async fn begin_transaction(&mut self) -> Result<(), DbError>;
    async fn commit(&mut self) -> Result<(), DbError>;
    async fn rollback(&mut self) -> Result<(), DbError>;

    /// 지금 열린 트랜잭션이 있는지 (DB 의 실제 상태). 알려 주지 않는 드라이버는 None 이다.
    /// `ask` 가 false 면 마지막 응답으로 이미 아는 값을 쓰고 모를 때만 DB 에 묻는다. 문장이 실패한 뒤처럼 상태가 바뀌었을 수 있으면 true 로 부른다
    async fn transaction_open(&mut self, _ask: bool) -> Option<bool> {
        None
    }

    /// 자동 커밋 전환. `false` 면 수동 커밋 모드: 이후 문장은 commit/rollback 전까지 반영되지 않고,
    /// commit/rollback 뒤에도 수동 모드가 유지된다. 수동 모드에서 commit/rollback 은 열린 트랜잭션이 없어도 오류가 아니다.
    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError>;

    /// 현재 연결 생존 여부 체크
    async fn ping(&mut self) -> Result<(), DbError>;
}

/// 데이터베이스 메타데이터 및 스키마 탐색 인터페이스
#[async_trait]
pub trait SchemaProvider: Send + Sync {
    /// 데이터베이스/카탈로그 목록 조회
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError>;

    /// 특정 데이터베이스의 스키마 목록 조회
    async fn get_schemas(&mut self, database: &str) -> Result<Vec<String>, DbError>;

    /// 스키마 내 테이블 및 뷰 목록 조회
    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError>;

    /// 테이블 컬럼 메타데이터 상세 조회
    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError>;

    /// 스키마의 테이블/뷰와 컬럼(키 여부 포함)을 한 번에 조회한다 (캐시 적재용).
    /// 기본 구현은 테이블마다 `get_columns` 를 호출하므로 왕복이 많은 DB 는 쿼리 몇 번으로 재정의한다.
    async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let mut tables = self.get_tables(schema).await?;
        for t in &mut tables {
            t.columns = self.get_columns(&t.schema, &t.name).await.unwrap_or_default();
        }
        Ok(tables)
    }

    /// 스키마의 저장 프로시저/함수 목록 (캐시 적재용). 지원하지 않는 드라이버는 빈 목록.
    async fn get_routines(&mut self, _schema: &str) -> Result<Vec<RoutineMeta>, DbError> {
        Ok(Vec::new())
    }

    /// 프로시저/함수 정의(실행하면 다시 만들 수 있는 `CREATE OR REPLACE ...` 문)
    async fn get_routine_source(&mut self, _schema: &str, _name: &str, _is_function: bool) -> Result<String, DbError> {
        Err(DbError::UnsupportedDriver("routine source is not supported for this database".to_string()))
    }

    /// 스키마와 관련된 시노님 (캐시 적재용): 그 스키마가 소유한 것과, 그 스키마의 오브젝트를 가리키는
    /// 공용/현재 사용자 시노님. 지원하지 않는 드라이버는 빈 목록.
    async fn get_synonyms(&mut self, _schema: &str) -> Result<Vec<SynonymMeta>, DbError> {
        Ok(Vec::new())
    }

    /// 뷰 정의 (`CREATE VIEW ... AS SELECT ...`). 지원하지 않거나 권한이 없으면 오류
    async fn get_view_source(&mut self, _schema: &str, _name: &str) -> Result<String, DbError> {
        Err(DbError::UnsupportedDriver("view source is not supported for this database".to_string()))
    }

    /// 스키마 없이 쓴 이름이 시노님이면 그 대상 (소유자, 이름). 접속 사용자 스키마에 같은 이름의 테이블/뷰가 있으면
    /// 그것이 우선이므로 None. 시노님이 다른 시노님을 가리키면 끝까지 따라간다. 시노님이 없는 DB 는 None
    async fn resolve_synonym(&mut self, _name: &str) -> Result<Option<(String, String)>, DbError> {
        Ok(None)
    }

    /// 스키마를 생략한 이름이 가리키는 현재 스키마 (PostgreSQL search_path 첫 스키마, MySQL 현재 데이터베이스,
    /// SQL Server 기본 스키마). 모르면 None (호출하는 쪽이 정한다)
    async fn current_schema(&mut self) -> Result<Option<String>, DbError> {
        Ok(None)
    }

    /// 스키마의 패키지와 서브프로그램 이름 (캐시 적재용, Oracle). 지원하지 않는 드라이버는 빈 목록.
    async fn get_packages(&mut self, _schema: &str) -> Result<Vec<PackageMeta>, DbError> {
        Ok(Vec::new())
    }

    /// 스키마의 시퀀스 (캐시 적재용). 지원하지 않는 드라이버는 빈 목록.
    async fn get_sequences(&mut self, _schema: &str) -> Result<Vec<SequenceMeta>, DbError> {
        Ok(Vec::new())
    }

    /// 테이블의 기본 키(Primary Key) 컬럼명 목록 조회
    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError>;
}

/// 드라이버 팩토리 인터페이스
#[async_trait]
pub trait DbDriver: Send + Sync {
    fn kind(&self) -> DatabaseKind;
    fn display_name(&self) -> &'static str;

    /// 새로운 커넥션 생성
    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError>;

    /// 메타데이터 전용 스키마 프로바이더 생성
    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError>;
}
