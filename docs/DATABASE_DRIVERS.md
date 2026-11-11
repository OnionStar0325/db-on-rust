# 멀티 데이터베이스 드라이버 연동 가이드 (Database Drivers)

본 문서는 지원 DBMS의 프로토콜 연동 방식 및 신규 데이터베이스 드라이버를 추가하는 절차를 설명합니다.

---

## 1. 기본 지원 데이터베이스

| DBMS | Rust Crate | 드라이버 연결 방식 및 프로토콜 특징 |
| :--- | :--- | :--- |
| **PostgreSQL** | `tokio-postgres` | 순수 Rust 비동기 프로토콜. Binary 파이프라이닝 및 Cancel Token 지원. |
| **MySQL / MariaDB** | `mysql_async` | 비동기 MySQL 네이티브 프로토콜. SSL/TLS 핸드셰이크 지원. |
| **Microsoft SQL Server** | `tiberius` | 순수 Rust 기반 TDS(Tabular Data Stream) 비동기 클라이언트. |
| **SQLite** | `rusqlite` | 임베디드 C 라이브러리 바인딩. Tokio 블로킹 스레드풀에서 구동. |
| **Oracle** | `oracle` / ODPI-C | Oracle Instant Client 라이브러리와 동적 링킹. |

---

## 2. 드라이버 핵심 트레이트

모든 DBMS 드라이버는 `crates/db-core/src/traits.rs`의 3가지 핵심 Trait을 구현합니다.

### 2.1 `DbConnection` (연결 인스턴스)
```rust
#[async_trait]
pub trait DbConnection: Send + Sync {
    async fn execute_query(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError>;

    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<u64, DbError>;

    async fn begin_transaction(&mut self) -> Result<(), DbError>;
    async fn commit(&mut self) -> Result<(), DbError>;
    async fn rollback(&mut self) -> Result<(), DbError>;
    async fn ping(&mut self) -> Result<(), DbError>;
}
```

### 2.2 `SchemaProvider` (메타데이터 조회)
```rust
#[async_trait]
pub trait SchemaProvider: Send + Sync {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError>;
    async fn get_schemas(&mut self, database: &str) -> Result<Vec<String>, DbError>;
    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError>;
    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError>;
    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError>;
}
```

### 2.3 `DbDriver` (드라이버 팩토리)
```rust
#[async_trait]
pub trait DbDriver: Send + Sync {
    fn kind(&self) -> DatabaseKind;
    fn display_name(&self) -> &'static str;
    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError>;
    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError>;
}
```

---

## 3. 신규 DBMS 확장 절차 (예: DuckDB 또는 ClickHouse 추가)

1. `crates/db-core/src/model.rs`의 `DatabaseKind` 열거형에 신규 종류 추가:
   ```rust
   pub enum DatabaseKind {
       // ...
       ClickHouse,
   }
   ```
2. `crates/db-drivers/src/` 아래에 `clickhouse.rs` 신규 파일 생성 후 `DbConnection`, `SchemaProvider`, `DbDriver` 구현.
3. `crates/db-drivers/src/factory.rs`의 `DriverFactory::default()`에 신규 드라이버 등록:
   ```rust
   factory.register(Arc::new(ClickHouseDriver));
   ```
4. 컴파일 후 즉시 멀티 DB 병렬 쿼리 및 UI에서 사용 가능.

## Oracle

- 구현: `crates/db-drivers/src/oracle.rs` (ODPI-C 기반 `oracle` 크레이트). `db-server` 는 기본으로 `oracle` 기능을 켠다. 이 기능이 꺼진 빌드는 가짜 결과 대신 명확한 오류를 반환한다.
- 런타임에 **Oracle Instant Client**(Windows `oci.dll`, Linux `libclntsh.so`)가 PATH 에 있어야 한다. 19c 클라이언트는 11.2 ~ 26ai 서버와 호환된다.
- 접속 URL: `oracle://사용자:비밀번호@호스트:1521/서비스명` (비밀번호의 특수문자는 퍼센트 인코딩).
- 동작: 콘솔은 Auto-Commit, Grid Apply 는 트랜잭션(커밋/롤백), 후행 `;` 는 자동 제거(PL/SQL 블록 제외), 커서는 전용 스레드에서 청크 단위로 읽는다.
- 라이브 테스트 (접속 정보는 환경변수로만 전달):

```
ORACLE_TEST_URL='oracle://user:pass@host:1521/SERVICE' \
  cargo test -p db-drivers --features oracle --test oracle_live_test -- --nocapture
```
