use crate::cursor::{BufferedCursor, RowCursor};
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

    /// 커서를 열어 결과를 청크 단위로 가져온다 (대용량 결과를 한 번에 메모리에 올리지 않기 위함).
    /// 기본 구현은 전체 결과를 읽은 뒤 잘라서 내보내며, 드라이버가 네이티브 스트리밍을 지원하면 재정의한다.
    async fn open_cursor(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let result = self.execute_query(sql, params, cancel_token).await?;
        Ok(Box::new(BufferedCursor::new(result.columns, result.rows)))
    }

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

    /// 스키마 전체의 (테이블명, 컬럼명) 목록. 구문 검사/자동완성용.
    /// 기본 구현은 테이블마다 `get_columns` 를 호출하므로 왕복이 많은 DB 는 한 번의 쿼리로 재정의한다.
    async fn get_schema_columns(&mut self, schema: &str) -> Result<Vec<(String, String)>, DbError> {
        let mut out = Vec::new();
        for table in self.get_tables(schema).await? {
            for col in self.get_columns(&table.schema, &table.name).await.unwrap_or_default() {
                out.push((table.name.clone(), col.name));
            }
        }
        Ok(out)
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
