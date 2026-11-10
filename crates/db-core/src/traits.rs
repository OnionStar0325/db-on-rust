use crate::error::DbError;
use crate::model::{BoundValue, ColumnMeta, DatabaseKind, QueryResult, TableMeta};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

/// 단일 데이터베이스 연결 인스턴스 인터페이스
#[async_trait]
pub trait DbConnection: Send + Sync {
    /// 단일 쿼리 실행 (즉각 취소를 위한 CancellationToken 전달)
    async fn execute_query(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError>;

    /// DML/DDL 구문 실행 (영향받은 행 수 반환)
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
