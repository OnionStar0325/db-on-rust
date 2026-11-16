# 새 데이터베이스 드라이버 추가 가이드

새 DBMS 를 지원할 때 구현해야 하는 API, 함께 고쳐야 하는 위치, 통과해야 하는 테스트를 정리한 문서입니다.
지원 중인 드라이버의 접속 URL 과 동작은 [DATABASE_DRIVERS.md](DATABASE_DRIVERS.md) 에 있습니다.

드라이버 파일 하나만 추가하면 끝나지 않습니다. DB 종류에 따라 갈리는 코드가 코어, 서버, 프론트엔드에 흩어져 있고,
그중 일부는 고치지 않아도 컴파일이 됩니다. [3장](#3-변경이-필요한-위치)의 표를 끝까지 확인하세요.

---

## 1. 먼저 정할 것

| 항목 | 규칙 | 근거 |
|---|---|---|
| 종류 이름 | `DatabaseKind` 에 추가하는 이름. JSON 에서는 소문자로 직렬화된다 (`ClickHouse` → `"clickhouse"`). | `crates/db-core/src/model.rs` 의 `#[serde(rename_all = "lowercase")]` |
| URL 스킴 | 접속 URL 은 종류 이름(소문자)으로 시작해야 한다 (`clickhouse://...`). | 프론트엔드와 서버가 URL 의 앞부분으로 종류를 판별한다 (3.3, 3.4) |
| 비밀번호 위치 | `스킴://사용자:비밀번호@호스트...` 형식을 쓴다. | `crates/db-server/src/store.rs` 의 `split_secret` 이 이 형식에서 비밀번호를 떼어 OS 자격 증명 저장소에 넣는다 |

URL 이 `스킴://사용자:비밀번호@호스트` 형식도 ADO 형식(`...;Password=...`)도 아니면 `split_secret` 이 비밀번호를 찾지 못합니다.
그러면 비밀번호가 `connections.json` 에 평문으로 저장됩니다. 다른 형식이 꼭 필요하면 `split_secret` 과 `join_secret` 을 함께 고치고 테스트를 추가하세요.

---

## 2. 필수 API

트레이트는 `crates/db-core/src/traits.rs` 와 `crates/db-core/src/cursor.rs` 에 있습니다.
구현은 `crates/db-drivers/src/<종류>.rs` 파일 하나에 둡니다.

### 2.1 `DbDriver` (모두 필수)

| 메서드 | 해야 하는 일 |
|---|---|
| `kind()` | 이 드라이버의 `DatabaseKind`. `DriverFactory` 가 이 값으로 드라이버를 찾는다. |
| `display_name()` | 사람이 읽는 이름. |
| `connect(url)` | 새 연결을 열어 `Box<dyn DbConnection>` 으로 돌려준다. 실패는 `DbError::ConnectionError`. |
| `schema_provider(url)` | 메타데이터 조회용 연결을 열어 `Box<dyn SchemaProvider>` 로 돌려준다. 스키마 캐시 적재는 커넥션 풀을 쓰지 않고 이 메서드로 연결한다. |

### 2.2 `DbConnection`

| 메서드 | 필수 | 해야 하는 일 |
|---|---|---|
| `execute_query(sql, params, cancel)` | 필수 | 문장 하나를 실행해 `QueryResult` 를 돌려준다. |
| `execute_statement(sql, params, cancel)` | 필수 | DML/DDL 을 실행하고 반영된 행 수를 돌려준다. |
| `begin_transaction()` / `commit()` / `rollback()` | 필수 | 그리드 변경 적용(Grid Apply)이 이 세 개로 트랜잭션을 연다. |
| `set_auto_commit(on)` | 필수 | 수동 커밋 세션이 `false` 로 호출한다. |
| `ping()` | 필수 | 연결이 살아 있는지 확인한다. 커넥션 풀이 30초 넘게 쉰 연결을 빌려주기 전에 호출한다. |
| `open_cursor(sql, params, cancel)` | 선택 | 기본 구현은 결과 전체를 읽은 뒤 잘라서 내보낸다. 큰 결과를 다루려면 재정의한다. |

지켜야 하는 동작입니다. 뒤의 실서버 테스트가 이 항목들을 확인합니다.

- **`execute_query` 의 결과**
  - 조회 결과가 0행이어도 `columns` 는 채운다.
  - 결과 집합이 없는 문장(UPDATE 등)은 `columns` 를 비우고 `affected_rows` 에 반영 행 수를 넣는다.
    서버는 `columns` 가 비었는지로 두 경우를 구분한다.
  - 조회문과 DDL 의 `affected_rows` 는 0 이다. 직전 DML 의 값이 남으면 안 된다.
- **`params` 와 `cancel`**: 서버는 `params` 를 항상 빈 배열로 넘긴다. 바인딩 변수는 `VariableBinder::inline_literals` 가 SQL 에 리터럴로 넣는다.
  지금 있는 드라이버들은 `cancel` 토큰을 쓰지 않는다. 실행 취소는 HTTP 요청을 끊는 방식이고, 취소된 연결은 풀에 돌려보내지 않는다.
- **자동 커밋이 기본**: `connect` 직후의 연결에서 실행한 DML 은 다른 연결에서 바로 보여야 한다.
- **`begin_transaction` 후**: 커밋 전의 변경은 다른 연결에서 보이지 않아야 하고, `rollback` 하면 사라지고, `commit` 하면 보여야 한다.
- **`set_auto_commit(false)` 후**: 이후 문장은 `commit`/`rollback` 전까지 반영되지 않는다. `commit`/`rollback` 뒤에도 수동 모드가 유지된다.
  열린 트랜잭션이 없을 때의 `commit`/`rollback` 은 오류가 아니다.
- **오류**: 연결 실패는 `DbError::ConnectionError`, 실행 실패는 `DbError::QueryError`, 메타데이터 조회 실패는 `DbError::SchemaError` 를 쓴다.
  DB 가 준 오류 메시지를 그대로 담는다 (화면에 그대로 표시된다).

### 2.3 `RowCursor` (`open_cursor` 를 재정의할 때)

| 메서드 | 해야 하는 일 |
|---|---|
| `columns()` | 결과 컬럼 메타데이터. |
| `fetch(n)` | 최대 `n` 행과 "더 없음" 여부를 돌려준다. 남은 행이 정확히 `n` 의 배수일 때도 마지막 호출에서 `true` 를 돌려줘야 한다. |
| `affected_rows()` | 결과 집합이 없는 문장이면 반영 행 수, 조회문이면 `None`. |

`open_cursor` 를 재정의하면 아래 두 판정도 함께 정해야 합니다 (3.2).

- 커서를 끝까지 읽지 않고 닫아도 세션이 깨끗한가 (`factory.rs` 의 `clean_if_partial`).
- 수동 커밋 세션의 연결을 커서가 함께 쓸 수 있는가 (`tx_session.rs` 의 `streams_in_session`).

### 2.4 `SchemaProvider`

| 메서드 | 필수 | 해야 하는 일 |
|---|---|---|
| `get_databases()` | 필수 | 데이터베이스(카탈로그) 목록. 서버는 첫 번째 값을 `get_schemas` 에 넘긴다. |
| `get_schemas(database)` | 필수 | 스키마 목록. 접속에 캐시 대상 스키마를 지정하지 않으면 이 목록 전체를 캐시한다. |
| `get_tables(schema)` | 필수 | 테이블과 뷰. `TableMeta.schema` 에는 `get_columns` 에 다시 넘길 수 있는 실제 스키마 이름을 넣는다. |
| `get_columns(schema, table)` | 필수 | 컬럼 목록. `is_primary_key` 와 `raw_type_name`(길이·정밀도 포함, 예: `DECIMAL(10,2)`)을 채운다. |
| `get_primary_keys(schema, table)` | 필수 | 기본 키 컬럼 이름. 그리드 편집의 WHERE 절에 쓰인다. |
| `get_schema_objects(schema)` | 선택 | 테이블·뷰와 컬럼을 한 번에 조회한다. 기본 구현은 테이블마다 `get_columns` 를 부르므로, 테이블이 많은 DB 는 쿼리 몇 번으로 재정의한다. |
| `get_routines(schema)` | 선택 | 프로시저/함수 목록. 기본 구현은 빈 목록. |
| `get_routine_source(schema, name, is_function)` | 선택 | 실행하면 다시 만들 수 있는 정의문. 기본 구현은 `UnsupportedDriver` 오류. |
| `get_synonyms(schema)` | 선택 | 시노님. 기본 구현은 빈 목록. |

`get_routines` 를 구현하면 `RoutineMeta.last_ddl` 에 정의가 바뀌었는지 판단할 값을 넣습니다.
수정 시각이 없는 DB 는 정의의 해시를 씁니다 (`crates/db-core/src/model.rs` 의 `RoutineMeta` 주석 참고).

### 2.5 값 변환 규칙

행의 값은 `DataValue` 로 바꿉니다 (`crates/db-core/src/model.rs`).

| DB 값 | `DataValue` |
|---|---|
| NULL | `Null` |
| 정수 | `Int(i64)` |
| 실수, 고정 소수 | `Float(f64)`. 정밀도를 잃는 큰 수는 `Text` 로 둔다 (MSSQL, MySQL 드라이버의 `numeric_value` 참고). |
| 불리언 | `Bool` |
| 문자열 | `Text`. `{...}` 나 `[...]` 모양이고 JSON 으로 읽히면 `Json` (`crates/db-drivers/src/util.rs` 의 `text_or_json`). |
| JSON 타입 | `Json` |
| 날짜·시각 | `DateTime(String)`. `YYYY-MM-DD HH:MM:SS` 로 시작하는 문자열. |
| 바이너리 | `Bytes` |

`ColumnMeta.data_type` 에는 `ColumnType` 분류를, `raw_type_name` 에는 DB 의 타입 이름을 넣습니다.
URL 의 퍼센트 인코딩은 `util.rs` 의 `percent_decode` 로 풉니다.

---

## 3. 변경이 필요한 위치

"누락 시" 열이 **컴파일 오류**인 곳은 컴파일러가 알려 줍니다. 나머지는 고치지 않아도 빌드되고, 기본 분기로 조용히 넘어갑니다.

### 3.1 코어 (`crates/db-core`)

| 파일 | 위치 | 할 일 | 누락 시 |
|---|---|---|---|
| `src/model.rs` | `DatabaseKind` | 종류를 추가한다. | - |
| `src/model.rs` | `default_port` | 기본 포트를 추가한다. | 컴파일 오류 |
| `src/binder.rs` | `prepare_for_db` | 플레이스홀더 모양을 추가한다. | 컴파일 오류 |
| `src/diff.rs` | `escape_identifier` | 식별자 따옴표 방식을 추가한다. | 컴파일 오류 |
| `src/diff.rs` | `value_to_sql_literal` | 불리언·문자열·일시·바이너리 리터럴 표기를 확인한다. | 기본 표기(`TRUE`/`FALSE`, `'...'`, `X'..'`)로 생성된다 |
| `src/literal.rs` | `quote_string` | 문자열 리터럴 안에서 `'` 말고도 특별하게 해석되는 문자가 있는 DB 면 처리를 추가한다 (MySQL 의 `\` 참고). | **그 문자가 든 값이 문자열을 빠져나와 SQL 로 실행된다 (SQL 인젝션)** |
| `src/diff.rs` | `generate_sql` 의 빈 INSERT | 값이 없는 행 삽입 문법을 확인한다. | `INSERT INTO t DEFAULT VALUES;` 로 생성된다 |
| `src/binder.rs` | `to_sql_literal` | 변수 값의 문자열 리터럴 표기를 확인한다. | `'...'` 로 생성된다 |

### 3.2 드라이버 (`crates/db-drivers`)

| 파일 | 위치 | 할 일 | 누락 시 |
|---|---|---|---|
| `src/<종류>.rs` | 새 파일 | 2장의 API 를 구현한다. | - |
| `src/lib.rs` | `pub mod`, `pub use` | 모듈과 드라이버 타입을 내보낸다. | 등록할 수 없다 |
| `src/factory.rs` | `DriverFactory::default` | `factory.register(Arc::new(...))` 로 등록한다. | 실행 시 `Driver not supported or not implemented` |
| `src/factory.rs` | `alters_session` | 세션 상태를 바꾸는 문장의 첫 단어가 다른 DB 면 추가한다. `BEGIN` 이 트랜잭션 시작이 아니면 Oracle 처럼 제외한다. | 세션을 바꾼 연결이 풀로 돌아가 다음 실행에 섞인다 |
| `src/factory.rs` | `clean_if_partial` | 커서를 중간에 닫아도 세션이 깨끗하면 추가한다. | 중간에 닫힌 커서의 연결을 재사용하지 않고 닫는다 (안전한 쪽) |
| `src/tx_session.rs` | `streams_in_session` | 수동 커밋 세션에서 커서가 세션 연결을 함께 쓸 수 있으면 추가한다. | 결과를 모두 읽은 뒤 잘라서 돌려준다 (안전한 쪽) |
| `src/tx_session.rs` | `set_savepoint`, `undo_apply`, `apply` | `SAVEPOINT` / `ROLLBACK TO SAVEPOINT` / `RELEASE SAVEPOINT` 문법이 다르면 분기를 추가한다. | 수동 커밋 세션의 Grid Apply 가 세이브포인트 문장에서 실패한다 |
| `Cargo.toml` | `[dependencies]`, `[features]` | 클라이언트 크레이트를 추가한다. 실행 시 네이티브 라이브러리가 필요하면 Oracle 처럼 선택 기능으로 두고, 꺼진 빌드에서는 명확한 오류를 돌려준다. | - |
| `examples/sql_admin.rs` | `ADMIN_KIND` | 테스트 서버 준비에 쓰려면 종류를 추가한다. | `unsupported ADMIN_KIND` |

### 3.3 서버 (`crates/db-server`)

| 파일 | 위치 | 할 일 | 누락 시 |
|---|---|---|---|
| `src/cache.rs` | `kind_of_url` | URL 접두사 → 종류 판별을 추가한다. | **MSSQL 로 판별된다** |
| `src/cache.rs` | `norm` | 스키마 이름의 대소문자를 무시하는 DB 면 정규화를 추가한다. | 입력한 대소문자 그대로 캐시 키가 된다 |
| `src/validate.rs` | `dialect_for` | `sqlparser` 방언을 지정한다. 구문 검사, 포맷, 그리드 편집 가능 여부 판정이 이 방언을 쓴다. | `GenericDialect` 로 파싱한다 |
| `src/validate.rs` | `check_schema` | 큰따옴표가 문자열일 수 있는 DB 면 따옴표 식별자 제외 규칙에 추가한다. | 문자열을 없는 컬럼으로 표시할 수 있다 |
| `src/validate.rs` | `validate` | 파서가 이해하지 못하는 절차 언어가 있으면 Oracle 의 PL/SQL 처럼 검사를 건너뛰게 한다. | 절차 코드에 잘못된 구문 오류가 표시된다 |
| `src/complete.rs` | `ident_for` | 자동 완성이 넣는 식별자의 따옴표 방식을 추가한다. | `"이름"` 으로 넣는다 |
| `src/complete.rs` | 프로시저 `insert_text`, `default_schema` | 프로시저 호출 문법이 `이름(인자)` 가 아니거나, 스키마를 생략했을 때의 기본 스키마가 있으면 추가한다. | `이름(인자)` 로 넣고, 기본 스키마 없이 제안한다 |
| `src/lib.rs` | `grid_context` | 따옴표 없는 식별자를 대문자로 저장하는 DB 면 대문자 변환에 추가한다. 스키마를 생략한 테이블의 기본 스키마도 확인한다. | 스키마를 생략하면 캐시에서 먼저 찾고, 없으면 `main` 스키마로 `get_primary_keys` 를 호출한다 |
| `src/readonly.rs` | `READS`, `WRITES` | 읽기 전용 접속의 판정 단어를 확인한다. 조회 문장이 다른 단어로 시작하거나, 쓰기 문장이 목록에 없는 단어로 시작하는 DB 면 추가한다. | 조회가 읽기 전용 접속에서 막히거나, 조회 뒤에 이어 쓴 쓰기 문장이 통과한다 |
| `src/store.rs` | `split_secret`, `join_secret` | URL 형식이 1장의 규칙과 다르면 고친다. | 비밀번호가 `connections.json` 에 평문으로 남는다 |
| `Cargo.toml` | `db-drivers` 의 `features` | 선택 기능으로 만든 드라이버면 켠다. | 서버 빌드에 드라이버가 빠진다 |

### 3.4 프론트엔드 (`frontend/src`)

| 파일 | 위치 | 할 일 | 누락 시 |
|---|---|---|---|
| `types.ts` | `DatabaseKind` | 종류 문자열을 추가한다. | 아래 코드에서 타입 오류 |
| `utils/dbKind.ts` | `dbKindFromUrl` | URL 접두사 → 종류 판별을 추가한다. | **MSSQL 로 판별된다** |
| `components/DataSourceModal.tsx` | `DbType`, `DB_TYPES` | 접속 관리자의 DB 종류 목록에 이름·기본 포트·색을 추가한다. | 목록에 나오지 않고, 저장된 URL 을 MSSQL 로 읽는다 (`detectType`) |
| `components/DataSourceModal.tsx` | `buildUrl`, `parseUrl` | URL 에 전용 옵션(SSL 등)이 있으면 입력 칸과 변환을 추가한다. | `스킴://사용자:비밀번호@호스트:포트/DB` 와 `?sslmode=require` 만 만든다 |
| `app/helpers.ts` | `explainPlan` | 실행 계획 문법을 추가한다. | Explain 실행 시 "이 DB는 Explain 실행을 지원하지 않습니다." 경고 |
| `app/helpers.ts` | `topRowsQuery` | 상위 N행 문법이 `LIMIT n` 이 아니면 추가한다 (Quick Query). | `SELECT * FROM t LIMIT 100` 을 만든다 |
| `app/helpers.ts` | `currentSchemaQuery` | 현재 스키마를 묻는 쿼리를 추가한다. | 에디터의 스키마 표시가 `-` |
| `app/connectionActions.ts` | `handleTestDataSource` | `SELECT 1` 이 동작하지 않는 DB 면 테스트 쿼리를 추가한다. | 접속 테스트가 실패한다 |
| `utils/sqlStatements.ts` | `SplitOptions`, `splitOptionsFor` | 프로시저 본문처럼 `;` 로 나누면 안 되는 문법이 있으면 규칙을 추가한다. | 스크립트를 `;` 마다 나눈다 |
| `components/SchemaCacheModal.tsx` | `norm` | 서버의 `cache.rs` `norm` 과 같은 규칙으로 맞춘다. | 캐시 관리 창의 스키마 이름이 서버와 어긋난다 |
| `i18n/locales/ko.ts`, `en.ts` | 메시지 | 전용 입력 칸을 추가했으면 문구를 두 언어 모두 추가한다. | `en.ts` 에서 타입 오류 |

`DB_TYPES` 의 색을 정할 때는 [DESIGN.md](../DESIGN.md) 의 색 규칙을 확인합니다.

### 3.5 문서

| 파일 | 할 일 |
|---|---|
| `docs/DATABASE_DRIVERS.md` | 지원 DB 표에 크레이트, URL 형식, 커서 방식, 특이 사항을 추가한다. |
| `README.md` | 지원 DB 목록과 `crates/db-drivers` 파일 목록에 추가한다. |

---

## 4. 필수 테스트

접속 정보는 저장소에 두지 않고 환경변수로만 넘깁니다. 테스트는 고유한 이름의 임시 테이블을 만들고 끝날 때 지웁니다.

### 4.1 단위 테스트 (서버 없이 실행)

드라이버 파일의 `#[cfg(test)] mod tests` 에 둡니다.

- URL 해석: 사용자·비밀번호(퍼센트 인코딩 포함)·호스트·포트·DB·옵션, 기본값, 잘못된 URL 의 오류.
- 타입 변환: DB 타입 이름 → `ColumnType`, 고정 소수 → `DataValue` 처럼 순수 함수로 뺀 부분.

코어와 서버의 기존 테스트에도 새 종류의 경우를 추가합니다.

| 테스트 | 추가할 내용 |
|---|---|
| `db-core/src/diff.rs` 의 `dialect_specific_literals` | 3.1 에서 리터럴 표기를 추가했으면 그 표기. |
| `db-server/src/store.rs` 의 비밀번호 분리 테스트 | 새 URL 이 `split_secret` → `join_secret` 으로 원래대로 돌아오는지, 비밀번호 없는 URL 이 그대로인지. |
| `db-server/src/validate.rs`, `complete.rs` 의 테스트 | 방언이나 식별자 규칙을 추가했으면 그 경우. |

### 4.2 실서버 테스트

`crates/db-drivers/tests/` 의 기존 테스트에 새 종류를 추가합니다. 새 파일을 만들지 않고 같은 검사를 통과시키는 것이 목표입니다.

| 테스트 파일 | 추가할 곳 | 확인하는 내용 |
|---|---|---|
| `live_db_test.rs` | `dialect()`, `driver()` | 아래 8개 항목 |
| `tx_session_live_test.rs` | `env()` | 수동 커밋 세션 |
| `affected_rows_live_test.rs` | `env_db_affected_rows` | 반영 행 수 |
| `routines_live_test.rs` | `env()` | `get_routines` 를 구현했을 때만 |

`live_db_test.rs` 의 `live_database` 가 확인하는 항목입니다.

1. 리터럴 조회의 값과 타입. 0행 결과도 컬럼 정보를 유지하는지.
2. DDL 과 DML 이 자동 커밋되어 다른 연결에서 보이는지. 정수·문자열·소수·일시·JSON·불리언 변환.
3. `execute_query` 로 실행한 UPDATE 가 반영 행 수를 돌려주는지.
4. 커서가 26행을 10, 10, 6 으로 나눠 주고 마지막에 "더 없음"을 알리는지.
5. 트랜잭션: 커밋 전에는 다른 연결에서 보이지 않고, 롤백하면 사라지고, 커밋하면 보이는지.
6. 메타데이터: 임시 테이블이 `get_tables` 에 나오는지, `get_columns` 의 PK 표시와 `(10,2)` 정밀도, `get_primary_keys`, `get_schema_objects` 의 컬럼 수와 PK.
7. Grid Apply 가 만든 UPDATE 와 DELETE 가 그대로 실행되어 1행씩 반영되는지.
   따옴표와 백슬래시가 섞인 문자열과 JSON 이 그대로 저장되고, 그 값을 WHERE 조건으로 써도 같은 행을 찾는지.
8. 없는 테이블 조회가 오류를 돌려주는지.

`tx_session_live_test.rs` 가 확인하는 항목입니다.

- 조회만 하면 대기 변경이 없다. 쓰기 후에는 세션 안에서만 보인다. 커밋·롤백 뒤에도 수동 모드가 유지된다. 세션을 닫으면 커밋하지 않은 변경이 버려진다.
- 세션 안의 Grid Apply 가 실패하면 그 Apply 만 되돌리고 앞선 변경은 남는다. 중복 키는 실패한다.
- 세션의 커서가 청크로 읽히고, 수동 커밋 세션은 커넥션 풀을 쓰지 않는다.

`affected_rows_live_test.rs` 가 확인하는 항목입니다.

- 일반 실행, 청크 실행(풀 사용), 청크 실행(새 연결), 수동 커밋 세션에서 UPDATE/DELETE 의 반영 행 수.
- 조회는 0, DDL 은 0.

실행 명령입니다. 한 서버를 여러 테스트가 함께 쓰므로 `--test-threads=1` 로 실행합니다.

```
DB_TEST_KIND=<종류> DB_TEST_URL='<스킴>://user:password@host:port/db' \
  cargo test -p db-drivers \
    --test live_db_test --test tx_session_live_test --test affected_rows_live_test --test routines_live_test \
    -- --test-threads=1 --nocapture
```

선택 기능으로 만든 드라이버는 `--features <기능>` 을 붙입니다.

### 4.3 전체 검사

```
cargo test --workspace
cargo clippy --workspace --all-targets
cd frontend && npx tsc --noEmit -p . && npm run build
```

경고 0개, 실패 0개가 기준입니다. 기존 DB 의 실서버 테스트도 다시 돌려 결과가 그대로인지 확인합니다.

### 4.4 화면 확인

서버를 띄우고 새 DB 에 접속해 아래를 직접 실행합니다. 3.3 과 3.4 의 "누락 시" 증상은 여기서만 드러납니다.

| 확인할 것 | 관련 위치 |
|---|---|
| 접속 관리자에서 새 종류를 골라 접속 테스트, 저장, 다시 열었을 때 입력 칸이 그대로 채워지는지 | `DataSourceModal.tsx`, `handleTestDataSource` |
| 저장한 접속의 `connections.json` 에 비밀번호가 없는지 (`--persist` 모드) | `store.rs` |
| 사이드바 트리에 스키마·테이블·뷰·컬럼이 나오고, 지원하면 프로시저/함수가 나오는지 | `SchemaProvider`, `cache.rs` |
| 테이블 더블클릭의 Quick Query 가 실행되는지 | `topRowsQuery` |
| 에디터의 현재 스키마 표시 | `currentSchemaQuery` |
| 조회, 오류 쿼리, 스크립트 실행(DDL 포함), Explain | `splitOptionsFor`, `explainPlan`, `alters_session` |
| 구문 오류 표시와 자동 완성이 넣는 식별자 | `dialect_for`, `ident_for` |
| 단일 테이블 조회 후 셀 수정, 행 추가, 행 삭제, Dry-Run 미리보기, 적용 | `grid_context`, `diff.rs` |
| 읽기 전용으로 저장한 접속에서 조회와 Explain 은 실행되고, 쓰기 문장과 그리드 적용은 막히는지 | `readonly.rs` |
| 수동 커밋 모드의 커밋, 롤백, 세션 안에서의 그리드 적용 | `set_auto_commit`, `tx_session.rs` |
| 500행이 넘는 결과에서 스크롤로 더 불러오기와 "전부 가져오기" | `open_cursor` |
| 멀티 DB 탭에서 다른 DB 와 함께 실행 | `factory.rs` |

---

## 5. 완료 체크리스트

- [ ] 1장의 이름·URL·비밀번호 규칙을 지켰다.
- [ ] 2장의 필수 메서드를 모두 구현했고, 선택 메서드는 구현 여부를 정했다.
- [ ] 3장의 표를 모두 확인했다. 고치지 않은 줄은 기본 동작이 이 DB 에 맞는지 확인했다.
- [ ] 4.1 의 단위 테스트를 추가했다.
- [ ] 4.2 의 실서버 테스트가 새 DB 에서 통과한다.
- [ ] 4.3 의 전체 검사가 경고 없이 통과하고, 기존 DB 의 실서버 테스트 결과가 그대로다.
- [ ] 4.4 의 화면 확인을 마쳤다.
- [ ] 3.5 의 문서를 갱신했다.
