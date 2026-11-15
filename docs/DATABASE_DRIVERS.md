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

> 아래는 드라이버 등록까지의 요약입니다. 필수 API 의 동작, 함께 고쳐야 하는 서버·프론트엔드 위치, 필수 테스트는
> [ADDING_A_DRIVER.md](ADDING_A_DRIVER.md) 에 있습니다. 2장의 트레이트 목록도 그 문서의 것이 최신입니다.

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
4. 이어서 [ADDING_A_DRIVER.md](ADDING_A_DRIVER.md) 3장의 나머지 위치(서버의 URL 판별·방언, 프론트엔드의 종류 판별과 접속 관리자 등)를 고친다.
   고치지 않으면 새 접속이 MSSQL 로 판별된다.

## Oracle

- 구현: `crates/db-drivers/src/oracle.rs` (ODPI-C 기반 `oracle` 크레이트). `db-server` 는 기본으로 `oracle` 기능을 켠다. 이 기능이 꺼진 빌드는 가짜 결과 대신 명확한 오류를 반환한다.
- 런타임에 **Oracle Instant Client**(Windows `oci.dll`, Linux `libclntsh.so`)가 PATH 에 있어야 한다. 19c 클라이언트는 11.2 ~ 26ai 서버와 호환된다.
- 접속 URL: `oracle://사용자:비밀번호@호스트:1521/서비스명` (비밀번호의 특수문자는 퍼센트 인코딩).
- `@` 뒤에는 Easy Connect 대신 다음도 쓸 수 있다. 접속 정보 가져오기(JSON)의 `connection_url` 에도 같은 형식을 쓴다.
  - TNS 별칭: `oracle://사용자:비밀번호@MY_TNS_ALIAS` — 별칭 이름만 저장하고, 접속할 때 Oracle Client 가
    `TNS_ADMIN`(없으면 Instant Client 의 `network/admin`)의 `tnsnames.ora` 에서 찾는다. 앱을 실행하는 PC 에 그 파일이 있어야 한다.
  - TNS 별칭 + 파일 위치: `oracle://사용자:비밀번호@MY_TNS_ALIAS?tns_admin=<퍼센트 인코딩한 경로>` — 경로는 `tnsnames.ora`
    파일 또는 그 파일이 있는 폴더. 접속할 때 앱이 그 파일(IFILE 포함)에서 별칭을 찾아 연결 기술자로 바꿔 넘기므로 접속마다 다른 파일을 쓸 수 있다.
    접속 관리자에서 Oracle 의 "접속 정보 입력 방법"을 **TNS** 로 고르고 *TNS 파일 위치*와 *TNS_NAME* 을 입력하면 이 형식으로 저장된다
    (**Connection String** 은 호스트/포트/서비스명 입력).
  - 연결 기술자: `oracle://사용자:비밀번호@(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=db1)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=ORCL)))`
- 스키마 캐시: 테이블/뷰/컬럼 외에 독립 프로시저/함수(파라미터 포함, `ALL_ARGUMENTS`)와 시노님(그 스키마 소유 +
  그 스키마 오브젝트를 가리키는 PUBLIC/접속 사용자 시노님)을 함께 적재한다. 자동완성은 다른 스키마 오브젝트에
  `SCHEMA.` 를 붙이되, 같은 이름으로 그 오브젝트를 가리키는 PUBLIC/접속 사용자 시노님이 있으면 생략한다.
  사이드바에서 프로시저/함수를 더블클릭하면 `DBMS_METADATA.GET_DDL`(권한이 없으면 `ALL_SOURCE`)로 만든 정의를 새 탭에 연다.
- 공용 캐시: 접속 정보의 "공용 캐시"에 같은 이름을 지정한 접속들은 캐시 영역 하나(`shared:<이름>`)를 함께 쓰고,
  스키마 이름이 같은 캐시 정보를 공유한다(다른 접속이 이미 적재한 스키마는 DB 를 다시 읽지 않음). 파일은
  `cache/shared-<이름>-<해시>.json`. 갱신 규칙은 로컬 캐시와 같다: DDL 실행 후 자동, 그 외에는 캐시 관리 창에서 수동.
- 프로시저/함수 정의 캐시: 처음 열 때 정의를 캐시에 저장하고, 다음에 열 때 DB 정의와 비교한다(줄 끝 공백/CRLF 무시).
  다르면 캐시를 DB 정의로 갱신할지 묻는다(탭에는 항상 DB 정의). 캐시 갱신 시 `LAST_DDL_TIME` 이 바뀐 루틴은 정의를 다시 읽는다.
  DB 를 읽지 못하면 캐시된 정의를 연다.
- 커넥션 풀 (모든 DB 공통, `crates/db-drivers/src/pool.rs`): 쿼리 실행과 그리드 반영은 접속(URL)별 풀에서 연결을 빌린다.
  접속 정보에서 최대 연결 수(기본 5)와 유휴 유지 시간(기본 10분)을 지정한다. 30초 넘게 쉰 연결은 빌려주기 전에 ping 으로 확인하고,
  유휴 시간이 지난 연결은 30초마다 닫는다. 세션을 바꾸는 문장(`BEGIN`/`START TRANSACTION`(Oracle 제외), `SET`, `USE`,
  `ALTER SESSION`, `PRAGMA`, `LOCK` 등)을 실행했거나, 취소됐거나, 오류 뒤 ping 에 실패한 연결은 풀에 돌려보내지 않는다
  (풀이 없을 때처럼 실행마다 깨끗한 세션). 행이 남은 커서(결과를 더 가져올 수 있는 상태)는 연결을 쥐고 있다가 닫힐 때 풀에 돌려준다.
  이 연결은 풀 자리(최대 개수)를 차지하지 않아 가져오는 중인 결과가 있어도 다른 실행은 풀을 쓴다. 끝까지 읽지 않고 닫힌 커서의 연결은
  Oracle/SQLite 만 재사용하고, Postgres(커서 트랜잭션이 남음)/MySQL/MSSQL 은 닫는다. 접속 테스트는 풀을 거치지 않는다.
  스키마 캐시 적재(SchemaProvider)는 풀을 쓰지 않는다.
- 실행 시간: `execution_time_ms` 는 전체(연결 확보 + 실행 + 첫 결과), `db_time_ms` 는 순수 쿼리 수행 시간(본 문장 실행 + 결과 가져오기),
  `connect_time_ms` 는 연결 확보 시간. Console Output 은 `db_time_ms` 를 표시한다.
- PL/SQL 실행: `CREATE ... PROCEDURE/FUNCTION/PACKAGE/TRIGGER/TYPE`, `DECLARE`, `BEGIN` 문장은 안의 `;` 로 나누지 않고
  `/` 만 있는 줄에서 끝난다(SQL*Plus 방식). 이런 문장이 있는 스크립트는 SQL 구문 검사를 하지 않는다.
- 동작: 콘솔은 Auto-Commit, Grid Apply 는 트랜잭션(커밋/롤백), 후행 `;` 는 자동 제거(PL/SQL 블록 제외), 커서는 전용 스레드에서 청크 단위로 읽는다.
- 라이브 테스트 (접속 정보는 환경변수로만 전달):

```
ORACLE_TEST_URL='oracle://user:pass@host:1521/SERVICE' \
  cargo test -p db-drivers --features oracle --test oracle_live_test -- --nocapture
```

## PostgreSQL / MySQL / MSSQL

공통: 접속 URL 의 비밀번호는 퍼센트 인코딩, 쿼리는 연결마다 새로 접속, 콘솔은 Auto-Commit, Grid Apply 는 트랜잭션.
커서는 모든 드라이버가 청크 단위로 읽는다(`open_cursor`). 스키마 캐시용 일괄 조회(`get_schema_objects`)는 쿼리 2~3번으로 끝난다.

| DB | 크레이트 | URL | 커서 방식 |
|---|---|---|---|
| PostgreSQL | `tokio-postgres` (+rustls) | `postgres://user:pw@host:5432/db?sslmode=prefer` | 서버 측 `DECLARE CURSOR` / `FETCH` |
| MySQL / MariaDB | `mysql_async` | `mysql://user:pw@host:3306/db` (TLS: `?require_ssl=true&verify_ca=false`) | 전용 태스크가 결과 스트림을 소유 |
| SQL Server | `tiberius` | `mssql://user:pw@host:1433/db?encrypt=true&trustServerCertificate=true` | 전용 태스크가 TDS 스트림을 소유 |

- PostgreSQL 은 텍스트 프로토콜로 실행해 모든 타입(배열, interval, numeric 등)을 안전하게 받고, 타입은 `prepare` 로 알아낸다. `sslmode` 가 disable 이 아니면 TLS 를 협상한다(인증서는 검증하지 않음).
- MySQL 의 스키마는 데이터베이스다. 캐시 대상 스키마에 데이터베이스 이름을 지정한다.
- MSSQL 은 연결된 데이터베이스의 스키마(`dbo` 등)를 대상으로 한다.
- 라이브 테스트: `DB_TEST_KIND=postgres|mysql|mssql DB_TEST_URL=... cargo test -p db-drivers --test live_db_test -- --nocapture`
