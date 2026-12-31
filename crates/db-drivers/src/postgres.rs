//! PostgreSQL 드라이버 (tokio-postgres).
//!
//! - 쿼리는 텍스트 프로토콜(simple query)로 실행해 모든 타입(배열, interval, inet, numeric 등)을 문자열로 안전하게 받고,
//!   컬럼 타입은 `prepare` 로 미리 알아내 값을 변환한다.
//! - 대용량 결과는 서버 측 커서(`DECLARE ... CURSOR` / `FETCH`)로 청크 단위로 읽는다.
//! - TLS: `sslmode` 가 disable 이 아니면 rustls 로 협상한다 (require/prefer 는 libpq 처럼 인증서를 검증하지 않음).
//!
//! 접속 URL: `postgres://사용자:비밀번호@호스트:5432/데이터베이스?sslmode=prefer`

use async_trait::async_trait;
use db_core::{
    BoundValue, CancelHandle, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError, QueryResult,
    RoutineMeta, RoutineParam, RowCursor, RowData, SchemaProvider, SequenceMeta, TableMeta,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, SimpleQueryMessage};
use tokio_util::sync::CancellationToken;

pub struct PostgresDriver;

fn qerr(e: tokio_postgres::Error) -> DbError {
    // 서버 오류는 SQLSTATE 와 메시지를 보여 준다
    match e.as_db_error() {
        Some(db) => DbError::QueryError(format!("{} (SQLSTATE {})", db.message(), db.code().code())),
        None => DbError::QueryError(e.to_string()),
    }
}

/// 텍스트 형식으로 보내는 바인드 값: 어떤 파라미터 타입이든 받아 문자열 그대로 보내고, 서버가 그 타입으로 해석한다
#[derive(Debug)]
struct PgText(Option<String>);

impl tokio_postgres::types::ToSql for PgText {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> Result<tokio_postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match &self.0 {
            None => Ok(tokio_postgres::types::IsNull::Yes),
            Some(s) => {
                out.extend_from_slice(s.as_bytes());
                Ok(tokio_postgres::types::IsNull::No)
            }
        }
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    fn encode_format(&self, _ty: &Type) -> tokio_postgres::types::Format {
        tokio_postgres::types::Format::Text
    }

    tokio_postgres::types::to_sql_checked!();
}

/// 바인드 값의 텍스트 표현 (NULL 은 None)
fn pg_text_param(v: &DataValue) -> Option<String> {
    match v {
        DataValue::Null => None,
        DataValue::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        DataValue::Int(n) => Some(n.to_string()),
        DataValue::UInt(n) => Some(n.to_string()),
        DataValue::Float(f) => Some(f.to_string()),
        DataValue::Text(s) | DataValue::DateTime(s) => Some(s.clone()),
        DataValue::Json(j) => Some(j.to_string()),
        DataValue::Bytes(b) => Some(format!("\\x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())),
    }
}

fn serr(e: tokio_postgres::Error) -> DbError {
    DbError::SchemaError(e.as_db_error().map(|d| d.message().to_string()).unwrap_or_else(|| e.to_string()))
}

// ----------------------------------------------------------------------------- TLS

/// libpq 의 `sslmode=require` 처럼 암호화만 하고 인증서는 검증하지 않는 검증기
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_connector() -> Result<tokio_postgres_rustls::MakeRustlsConnect, DbError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| DbError::ConnectionError(format!("TLS setup failed: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
        .with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

/// URL 을 해석해 연결한다. 연결 관리 태스크는 클라이언트가 사라지면 함께 끝난다.
pub async fn connect_client(url: &str) -> Result<Arc<Client>, DbError> {
    let mut config: Config = url
        .trim()
        .parse()
        .map_err(|e: tokio_postgres::Error| DbError::ConnectionError(format!("Invalid PostgreSQL URL: {e}")))?;
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(Duration::from_secs(10));
    }
    if config.get_user().is_none() {
        return Err(DbError::ConnectionError(
            "PostgreSQL connection requires a user: postgres://user:password@host:5432/database".to_string(),
        ));
    }

    let fail = |e: tokio_postgres::Error| {
        // 서버 오류가 아니면 원인(소켓/TLS 오류 등)까지 이어서 보여 준다
        let detail = match e.as_db_error() {
            Some(d) => d.message().to_string(),
            None => {
                let mut msg = e.to_string();
                let mut source = std::error::Error::source(&e);
                while let Some(s) = source {
                    msg.push_str(&format!(": {s}"));
                    source = s.source();
                }
                msg
            }
        };
        DbError::ConnectionError(format!("PostgreSQL connection failed: {detail}"))
    };

    let client = match config.get_ssl_mode() {
        tokio_postgres::config::SslMode::Disable => {
            let (client, connection) = config.connect(tokio_postgres::NoTls).await.map_err(fail)?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            client
        }
        // prefer(기본) / require: TLS 협상 (prefer 는 서버가 지원하지 않으면 평문으로 계속)
        _ => {
            let (client, connection) = config.connect(tls_connector()?).await.map_err(fail)?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            client
        }
    };
    Ok(Arc::new(client))
}

#[async_trait]
impl DbDriver for PostgresDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Postgres
    }

    fn display_name(&self) -> &'static str {
        "PostgreSQL"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let client = connect_client(connection_url).await?;
        // 취소 요청은 연결할 때와 같은 방식(TLS 여부)으로 보낸다
        let tls = connection_url
            .trim()
            .parse::<Config>()
            .map(|c| !matches!(c.get_ssl_mode(), tokio_postgres::config::SslMode::Disable))
            .unwrap_or(true);
        let cancel = Arc::new(PgCancel { token: client.cancel_token(), tls, hold: Default::default(), sent: Default::default(), sending: Default::default() });
        Ok(Box::new(PostgresConnection { client, manual: false, cancel, prepared: HashMap::new(), in_transaction: false }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        Ok(Box::new(PostgresSchemaProvider { client: connect_client(connection_url).await? }))
    }
}

// ----------------------------------------------------------------------------- 타입 변환

fn column_type_of(ty: &Type) -> ColumnType {
    match *ty {
        Type::BOOL => ColumnType::Boolean,
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => ColumnType::Integer,
        Type::FLOAT4 | Type::FLOAT8 | Type::NUMERIC | Type::MONEY => ColumnType::Float,
        Type::DATE => ColumnType::Date,
        Type::TIME | Type::TIMETZ => ColumnType::Time,
        Type::TIMESTAMP | Type::TIMESTAMPTZ => ColumnType::DateTime,
        Type::JSON | Type::JSONB => ColumnType::Json,
        Type::BYTEA => ColumnType::Blob,
        Type::UUID => ColumnType::Uuid,
        _ => ColumnType::Text,
    }
}

fn numeric_value(s: &str) -> DataValue {
    if let Ok(i) = s.parse::<i64>() {
        return DataValue::Int(i);
    }
    // 부동소수점으로 정밀도를 잃지 않는 길이만 숫자로, 나머지는 문자열 유지
    match s.parse::<f64>() {
        Ok(f) if s.len() <= 15 && f.is_finite() => DataValue::Float(f),
        _ => DataValue::Text(s.to_string()),
    }
}

fn decode_bytea(s: &str) -> Option<Vec<u8>> {
    let hex = s.strip_prefix("\\x")?;
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect()
}

/// 텍스트 형식 값 → DataValue (타입을 모르면 문자열)
fn convert_text(value: Option<&str>, ty: Option<&Type>) -> DataValue {
    let Some(s) = value else { return DataValue::Null };
    let Some(ty) = ty else { return DataValue::Text(s.to_string()) };
    match *ty {
        Type::BOOL => DataValue::Bool(s == "t" || s.eq_ignore_ascii_case("true")),
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => {
            s.parse::<i64>().map(DataValue::Int).unwrap_or_else(|_| DataValue::Text(s.to_string()))
        }
        Type::FLOAT4 | Type::FLOAT8 => match s.parse::<f64>() {
            Ok(f) if f.is_finite() => DataValue::Float(f),
            _ => DataValue::Text(s.to_string()), // NaN / Infinity
        },
        Type::NUMERIC => numeric_value(s),
        Type::JSON | Type::JSONB => crate::util::json_value(s.to_string()),
        Type::BYTEA => decode_bytea(s).map(DataValue::Bytes).unwrap_or_else(|| DataValue::Text(s.to_string())),
        Type::DATE | Type::TIME | Type::TIMETZ | Type::TIMESTAMP | Type::TIMESTAMPTZ => DataValue::DateTime(s.to_string()),
        _ => DataValue::Text(s.to_string()),
    }
}

/// `prepare` 로 알아낸 컬럼 정보 (여러 문장이라 prepare 가 안 되면 None)
async fn describe(client: &Client, sql: &str) -> Option<Vec<(String, Type)>> {
    let stmt = client.prepare(sql).await.ok()?;
    Some(stmt.columns().iter().map(|c| (c.name().to_string(), c.type_().clone())).collect())
}

fn meta_of(cols: &[(String, Type)]) -> Vec<ColumnMeta> {
    cols.iter()
        .map(|(name, ty)| ColumnMeta {
            name: name.clone(),
            data_type: column_type_of(ty),
            raw_type_name: ty.name().to_uppercase(),
            is_nullable: true,
            is_primary_key: false,
            comment: None,
        })
        .collect()
}

fn convert_row(row: &tokio_postgres::SimpleQueryRow, cols: &[(String, Type)]) -> RowData {
    RowData { values: (0..row.len()).map(|i| convert_text(row.get(i), cols.get(i).map(|c| &c.1))).collect() }
}

async fn run_query(client: &Client, sql: &str) -> Result<QueryResult, DbError> {
    let described = describe(client, sql).await;
    run_described(client, sql, described).await
}

async fn run_described(client: &Client, sql: &str, described: Option<Vec<(String, Type)>>) -> Result<QueryResult, DbError> {
    let start = Instant::now();
    let messages = client.simple_query(sql).await.map_err(qerr)?;

    let mut columns: Vec<(String, Type)> = described.unwrap_or_default();
    let mut rows = Vec::new();
    let mut affected = 0u64;
    for msg in &messages {
        match msg {
            SimpleQueryMessage::Row(row) => {
                if columns.is_empty() {
                    // prepare 가 안 된 문장: 컬럼 이름만 알 수 있으므로 문자열로 취급
                    columns = row.columns().iter().map(|c| (c.name().to_string(), Type::TEXT)).collect();
                }
                rows.push(convert_row(row, &columns));
            }
            SimpleQueryMessage::CommandComplete(n) => affected = *n,
            _ => {}
        }
    }
    let total_rows = rows.len();
    Ok(QueryResult {
        columns: meta_of(&columns),
        rows,
        total_rows,
        // SELECT 의 CommandComplete 는 행 수이므로 변경 행 수는 결과 집합이 없을 때만 의미가 있다
        affected_rows: if total_rows == 0 && columns.is_empty() { affected } else { 0 },
        execution_time_ms: start.elapsed().as_millis() as u64,
        ..Default::default()
    })
}

// ----------------------------------------------------------------------------- 연결

pub struct PostgresConnection {
    client: Arc<Client>,
    /// 수동 커밋 모드: 문장 실행 전에 BEGIN 한다 (이미 트랜잭션 안이면 서버는 경고만 낸다)
    manual: bool,
    cancel: Arc<PgCancel>,
    /// 바인드 변수 문장의 준비된 문장 (SQL 텍스트 → 서버 쪽 준비 문장). 같은 문장은 다시 준비하지 않고 실행만 한다.
    /// 서버는 파라미터 형식을 준비할 때 정하고 바꾸지 않는다. 그 뒤에 테이블을 다시 만들거나 컬럼 형식을 바꾸면 값이 옛 형식을
    /// 거쳐 저장되거나 행을 찾지 못하므로, 준비하면서 잡은 테이블 잠금이 이어지는 동안(한 트랜잭션)에만 재사용한다
    prepared: HashMap<String, tokio_postgres::Statement>,
    /// begin_transaction 으로 연 트랜잭션 안인지
    in_transaction: bool,
}

/// 연결마다 보관하는 준비된 문장 수. 넘으면 비우고 다시 쌓는다 (서버 쪽 문장은 drop 될 때 닫힌다)
const PG_PREPARED_MAX: usize = 64;

/// PostgreSQL 취소 요청: 서버에 새 연결을 열어 이 세션(백엔드 PID)의 실행 중인 문장을 멈추게 한다. 연결은 그대로 쓸 수 있다.
/// 요청은 그때 실행 중인 문장이 무엇이든 멈추므로, 세이브포인트를 걸고 푸는 동안에는 보내지 않는다
struct PgCancel {
    token: tokio_postgres::CancelToken,
    tls: bool,
    hold: AtomicBool,
    /// 요청을 보낸 적이 있다: 신호가 문장이 끝난 뒤에 늦게 닿을 수 있다
    sent: AtomicBool,
    /// 보내는 중인 요청. 기다리다 그만둬도 요청은 계속 가므로 여기에 남겨 두고 끝까지 확인한다
    sending: tokio::sync::Mutex<Option<tokio::task::JoinHandle<Result<(), DbError>>>>,
}

#[async_trait]
impl CancelHandle for PgCancel {
    async fn cancel(&self) -> Result<(), DbError> {
        let mut sending = self.sending.lock().await;
        if self.hold.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.sent.store(true, Ordering::SeqCst);
        let request = sending.get_or_insert_with(|| {
            let (token, tls) = (self.token.clone(), self.tls);
            tokio::spawn(async move {
                let res = if tls { token.cancel_query(tls_connector()?).await } else { token.cancel_query(tokio_postgres::NoTls).await };
                res.map_err(|e| DbError::QueryError(format!("cancel request failed: {e}")))
            })
        });
        let res = request.await.unwrap_or(Ok(()));
        *sending = None;
        res
    }
}

/// 요청이 서버에 도착한 뒤 신호가 문장에 닿을 때까지 넉넉히 기다리는 문장
const LATE_CANCEL: &str = "SELECT pg_sleep(0.1)";

impl PgCancel {
    /// 이제부터 취소 요청을 보내지 않고, 보내던 요청은 다 갈 때까지 기다린다
    async fn stop(&self) {
        self.hold.store(true, Ordering::SeqCst);
        let mut sending = self.sending.lock().await;
        if let Some(request) = sending.as_mut() {
            if tokio::time::timeout(Duration::from_secs(5), &mut *request).await.is_err() {
                request.abort();
            }
        }
        *sending = None;
    }

    /// 새 작업을 시작한다: 앞 작업의 요청이 이 작업을 멈추지 않게 정리하고 취소를 받는다
    async fn ready(&self) {
        self.stop().await;
        self.sent.store(false, Ordering::SeqCst);
        self.allow();
    }

    fn allow(&self) {
        self.hold.store(false, Ordering::SeqCst);
    }
}

const SAVEPOINT: &str = "SAVEPOINT dbtool_cancel";

/// 수동 커밋의 문장 하나를 감싼 세이브포인트: 취소하면(시간 제한 포함) 그 문장만 되돌리고 앞선 변경은 남긴다.
/// 문장이 스스로 실패했을 때는 건드리지 않는다 (트랜잭션이 중단되는 PostgreSQL 의 동작 그대로)
struct Guard {
    client: Arc<Client>,
    cancel: Arc<PgCancel>,
    token: CancellationToken,
}

impl Guard {
    /// 문장을 되돌리고 세이브포인트는 남겨 둔다
    async fn undo(&self) -> Result<(), DbError> {
        self.client.simple_query("ROLLBACK TO SAVEPOINT dbtool_cancel").await.map(|_| ()).map_err(qerr)
    }

    /// 문장이 끝났다: 세이브포인트를 푼다. 취소됐으면 먼저 되돌린다
    async fn finish<T>(self, result: Result<T, DbError>) -> Result<T, DbError> {
        self.cancel.stop().await;
        let late = result.is_ok() && self.cancel.sent.swap(false, Ordering::SeqCst);
        // 취소가 닿기 전에 끝난 문장: 늦은 신호가 다음 문장(커밋 등)을 멈추지 않게 세이브포인트 안에서 받아 낸다
        let result = match result {
            Ok(v) if late => self.client.simple_query(LATE_CANCEL).await.map(|_| v).map_err(qerr),
            r => r,
        };
        match result {
            Ok(v) => self.client.simple_query("RELEASE SAVEPOINT dbtool_cancel").await.map(|_| v).map_err(qerr),
            Err(_) if self.token.is_cancelled() => {
                match self.client.simple_query("ROLLBACK TO SAVEPOINT dbtool_cancel; RELEASE SAVEPOINT dbtool_cancel").await {
                    Ok(_) => Err(DbError::Cancelled),
                    Err(e) => Err(DbError::CancelledWithNote(format!("The statement could not be undone ({}). Roll back the transaction", qerr(e)))),
                }
            }
            Err(e) => Err(e),
        }
    }
}

/// 트랜잭션이 앞선 오류로 중단된 상태 (서버는 이때 COMMIT 을 받아도 성공처럼 답하고 롤백한다)
fn is_aborted(e: &tokio_postgres::Error) -> bool {
    e.code() == Some(&tokio_postgres::error::SqlState::IN_FAILED_SQL_TRANSACTION)
}

impl PostgresConnection {
    /// 수동 커밋 모드에서 문장을 시작한다: 필요하면 트랜잭션을 열고 (PostgreSQL 에는 세션 단위 autocommit 설정이 없다)
    /// 그 문장만 되돌릴 수 있게 세이브포인트를 건다. 조회 문장은 트랜잭션을 열지 않으며(`begin` 이면 연다), 트랜잭션이 없으면 None 이다
    async fn guard(&self, sql: &str, begin: bool, token: &CancellationToken) -> Result<Option<Guard>, DbError> {
        self.cancel.ready().await;
        self.cancel.stop().await;
        let begin = begin || !db_core::is_read_only_sql(sql);
        let set = if begin { self.client.simple_query(&format!("BEGIN; {SAVEPOINT}")).await } else { self.client.simple_query(SAVEPOINT).await };
        let guard = match set {
            Ok(_) => Some(Guard { client: self.client.clone(), cancel: self.cancel.clone(), token: token.clone() }),
            Err(e) if e.code() == Some(&tokio_postgres::error::SqlState::NO_ACTIVE_SQL_TRANSACTION) => None,
            Err(e) => return Err(qerr(e)),
        };
        self.cancel.allow();
        if !token.is_cancelled() {
            return Ok(guard);
        }
        match guard {
            Some(g) => g.finish(Err(DbError::Cancelled)).await,
            None => Err(DbError::Cancelled),
        }
    }

    /// 트랜잭션을 다루는 문장(세이브포인트로 감쌀 수 없다)을 그대로 실행한다. 직접 쓴 COMMIT 도 롤백됐으면 성공이라고 하지 않는다
    async fn run_control(&self, sql: &str) -> Result<QueryResult, DbError> {
        if !db_core::is_transaction_control(sql) && (!db_core::is_read_only_sql(sql) || is_cursor_query(sql)) {
            self.client.simple_query("BEGIN").await.map_err(qerr)?;
        }
        self.run_commit(sql).await?;
        // 여러 문장은 prepare 할 수 없고, 열린 트랜잭션에서 실패한 prepare 는 그 트랜잭션을 중단시킨다
        run_described(&self.client, sql, None).await
    }

    /// `sql` 이 커밋하는 문장이면 서버가 커밋할 수 있는 상태인지 먼저 확인한다.
    /// 중단된 트랜잭션이면 롤백하고 오류를 돌려준다
    async fn run_commit(&self, sql: &str) -> Result<(), DbError> {
        if db_core::is_postgres_commit(sql) {
            if let Err(e) = self.client.simple_query("SELECT 1").await {
                return Err(self.not_committed(e).await);
            }
        }
        Ok(())
    }

    /// 커밋하다 받은 오류를 사실대로 바꾼다
    async fn not_committed(&self, e: tokio_postgres::Error) -> DbError {
        if is_aborted(&e) {
            return match self.client.simple_query("ROLLBACK").await {
                Ok(_) => DbError::RolledBack("an earlier statement in this transaction failed".into()),
                Err(e) => DbError::TransactionError(e.to_string()),
            };
        }
        match qerr(e) {
            DbError::QueryError(m) if !self.client.is_closed() => DbError::RolledBack(m),
            e => DbError::CommitUnknown(e.to_string()),
        }
    }
}

impl PostgresConnection {
    async fn run_statement(&mut self, sql: &str, params: &[BoundValue]) -> Result<u64, DbError> {
        if params.is_empty() {
            // Apply 마다 거는 세이브포인트, DDL, 커밋 등: 이 뒤에는 준비한 문장의 테이블이 바뀔 수 있다
            self.prepared.clear();
        } else {
            if !self.in_transaction && !self.manual {
                self.prepared.clear();
            }
            // 바인드 변수 ($1, $2 ...): 서버가 문맥에서 정한 파라미터 타입에 값을 텍스트 형식으로 보낸다.
            // 리터럴을 쓸 때처럼 서버가 대상 컬럼 타입으로 해석한다 (정수·숫자·날짜·JSON·bytea 모두 같은 방법)
            // 같은 SQL 은 처음 한 번만 준비하고 그 뒤에는 준비된 문장으로 실행만 한다 (여러 행을 고친 Apply 등)
            let stmt = match self.prepared.get(sql) {
                Some(s) => s.clone(),
                None => {
                    let s = self.client.prepare(sql).await.map_err(qerr)?;
                    if self.prepared.len() >= PG_PREPARED_MAX {
                        self.prepared.clear();
                    }
                    self.prepared.insert(sql.to_string(), s.clone());
                    s
                }
            };
            let values: Vec<PgText> = params.iter().map(|p| PgText(pg_text_param(&p.value))).collect();
            let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = values.iter().map(|v| v as &(dyn tokio_postgres::types::ToSql + Sync)).collect();
            let result = self.client.execute(&stmt, &refs).await.map_err(qerr);
            // 실패하면(테이블이 바뀌어 준비 문장이 무효 등) 다음에 다시 준비하도록 버린다
            if result.is_err() {
                self.prepared.remove(sql);
            }
            return result;
        }
        let msgs = self.client.simple_query(sql).await.map_err(qerr)?;
        Ok(msgs
            .iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::CommandComplete(n) => Some(*n),
                _ => None,
            })
            .sum())
    }
}

/// 세이브포인트 안에서 실행한다. 여러 문장이라 prepare 가 실패하면 중단된 트랜잭션을 세이브포인트로 되살린 뒤 실행한다
async fn run_guarded(guard: Guard, sql: &str) -> Result<QueryResult, DbError> {
    let result = async {
        let described = describe(&guard.client, sql).await;
        if described.is_none() {
            // 취소가 prepare(잠금을 기다릴 수 있다)를 멈춘 것이면 실행하지 않는다
            if guard.token.is_cancelled() {
                return Err(DbError::Cancelled);
            }
            guard.undo().await?;
        }
        run_described(&guard.client, sql, described).await
    }
    .await;
    guard.finish(result).await
}

static CURSOR_SEQ: AtomicU64 = AtomicU64::new(1);

/// 서버 측 커서. 연결을 소유(Arc)하므로 커서가 살아 있는 동안 연결과 트랜잭션이 유지된다.
pub struct PgCursor {
    client: Arc<Client>,
    name: String,
    columns: Vec<(String, Type)>,
    meta: Vec<ColumnMeta>,
    /// "더 있는지" 확인하려고 미리 읽어 둔 한 행
    pending: Option<RowData>,
    finished: bool,
    /// 커서가 연 트랜잭션인지 (수동 커밋 모드에서는 사용자 트랜잭션 안에서 열리므로 COMMIT 하지 않는다)
    own_tx: bool,
    /// 수동 커밋 모드: 문장의 세이브포인트. 첫 페이지까지 읽어야 문장을 실행한 것이므로 그때 푼다
    guard: Option<Guard>,
}

impl PgCursor {
    async fn fetch_rows(&mut self, count: usize) -> Result<Vec<RowData>, DbError> {
        let msgs = self
            .client
            .simple_query(&format!("FETCH FORWARD {count} FROM {}", self.name))
            .await
            .map_err(qerr)?;
        Ok(msgs
            .iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(r) => Some(convert_row(r, &self.columns)),
                _ => None,
            })
            .collect())
    }
}

#[async_trait]
impl RowCursor for PgCursor {
    fn columns(&self) -> &[ColumnMeta] {
        &self.meta
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let page = self.fetch_page(n).await;
        match self.guard.take() {
            Some(g) => g.finish(page).await,
            None => page,
        }
    }
}

impl PgCursor {
    async fn fetch_page(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let n = n.max(1);
        let mut out: Vec<RowData> = Vec::new();
        if let Some(p) = self.pending.take() {
            out.push(p);
        }
        if !self.finished {
            // 요청한 수보다 한 행 더 읽어 끝 여부를 정확히 안다
            let need = n.saturating_sub(out.len());
            let mut got = self.fetch_rows(need + 1).await?;
            if got.len() > need {
                self.pending = got.pop();
            } else {
                self.finished = true;
            }
            out.extend(got);
        }
        let done = self.finished && self.pending.is_none();
        if done {
            // 트랜잭션 정리 (실패해도 연결이 닫히면 서버가 정리한다)
            let _ = self.client.simple_query(&format!("CLOSE {}", self.name)).await;
            if self.own_tx {
                let _ = self.client.simple_query("COMMIT").await;
            }
        }
        Ok((out, done))
    }
}

fn is_cursor_query(sql: &str) -> bool {
    let t = sql.trim_start().to_ascii_lowercase();
    ["select", "with", "values", "table", "("].iter().any(|k| t.starts_with(k))
}

#[async_trait]
impl DbConnection for PostgresConnection {
    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        Some(self.cancel.clone())
    }

    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        if !db_core::is_read_only_sql(sql) {
            self.prepared.clear();
        }
        self.cancel.ready().await;
        if !self.manual {
            self.run_commit(sql).await?;
            return run_query(&self.client, sql).await;
        }
        if db_core::postgres_controls_transaction(sql) {
            return self.run_control(sql).await;
        }
        match self.guard(sql, false, &token).await? {
            Some(g) => run_guarded(g, sql).await,
            None => run_query(&self.client, sql).await,
        }
    }

    async fn open_cursor(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        let body = sql.trim().trim_end_matches(';').trim().to_string();
        let manual = self.manual;
        // 결과 집합이 있는 단일 조회문만 서버 커서를 쓴다. 나머지(DML, DDL, 다중 문장)는 실행 후 잘라서 돌려준다.
        // 자동 커밋의 잠금 조회(FOR UPDATE 등)도 한 번에 읽는다: 커서를 열어 두면 끝까지 읽을 때까지 트랜잭션과 잠금이 남는다.
        // 한 문장으로 실행하면 서버가 그 문장이 끝날 때(오류, 취소 포함) 트랜잭션을 끝낸다
        let lock_and_release = !manual && db_core::is_postgres_locking_select(&body);
        if !is_cursor_query(&body) || lock_and_release || manual && db_core::postgres_controls_transaction(sql) {
            return Ok(Box::new(db_core::BufferedCursor::from_result(self.execute_query(sql, params, token).await?)));
        }
        self.cancel.ready().await;
        let mut guard = if manual { self.guard(sql, false, &token).await? } else { None };
        let described = describe(&self.client, &body).await;
        if let Some(cols) = described.filter(|c| !c.is_empty()) {
            let name = format!("dbtool_cur_{}", CURSOR_SEQ.fetch_add(1, Ordering::Relaxed));
            // 수동 커밋 모드: 사용자 트랜잭션 안에서 연다 (없으면 연다)
            if !manual {
                self.client.simple_query("BEGIN").await.map_err(qerr)?;
            } else if guard.is_none() {
                guard = self.guard(sql, true, &token).await?;
            }
            match self.client.simple_query(&format!("DECLARE {name} NO SCROLL CURSOR FOR {body}")).await {
                Ok(_) => {
                    return Ok(Box::new(PgCursor {
                        client: Arc::clone(&self.client),
                        meta: meta_of(&cols),
                        columns: cols,
                        name,
                        pending: None,
                        finished: false,
                        own_tx: !manual,
                        guard,
                    }));
                }
                // 데이터를 바꾸는 CTE 등 커서로 못 여는 문장: 되돌리고 일반 실행으로 대체
                Err(e) => {
                    let closed = e.as_db_error().is_none();
                    if closed || token.is_cancelled() {
                        let e = Err(qerr(e));
                        return match guard {
                            Some(g) => g.finish(e).await,
                            None => {
                                let _ = self.client.simple_query("ROLLBACK").await;
                                e
                            }
                        };
                    }
                    match &guard {
                        Some(g) => g.undo().await?,
                        None => drop(self.client.simple_query("ROLLBACK").await),
                    }
                }
            }
        }
        let result = match guard {
            Some(g) => run_guarded(g, sql).await?,
            None => run_query(&self.client, sql).await?,
        };
        Ok(Box::new(db_core::BufferedCursor::from_result(result)))
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        token: CancellationToken,
    ) -> Result<u64, DbError> {
        self.cancel.ready().await;
        self.cancel.stop().await;
        if self.manual && !db_core::is_read_only_sql(sql) && !db_core::is_transaction_control(sql) {
            self.client.simple_query("BEGIN").await.map_err(qerr)?;
        }
        // 금방 끝나는 설정, 세이브포인트 문장은 멈추지 않는다: 멈추면 트랜잭션 전체가 중단된다
        if !(self.manual && db_core::postgres_controls_transaction(sql)) {
            self.cancel.allow();
        }
        let result = self.run_statement(sql, params).await;
        // 부른 쪽이 세이브포인트로 되돌리거나 커밋하기 전에 늦은 취소 신호를 받아 낸다
        if self.manual && token.is_cancelled() && result.is_ok() {
            self.cancel.stop().await;
            if self.cancel.sent.swap(false, Ordering::SeqCst) {
                self.client.simple_query(LATE_CANCEL).await.map_err(qerr)?;
            }
        }
        result
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        self.prepared.clear();
        self.in_transaction = true;
        self.client.simple_query("BEGIN").await.map(|_| ()).map_err(|e| DbError::TransactionError(e.to_string()))
    }

    /// 중단된 트랜잭션의 COMMIT 은 서버가 롤백하고도 성공처럼 답하므로, 같은 요청 안에서 먼저 `SELECT 1` 로 확인한다
    async fn commit(&mut self) -> Result<(), DbError> {
        self.prepared.clear();
        self.in_transaction = false;
        if self.client.is_closed() {
            return Err(DbError::TransactionError("the connection to the server is closed".into()));
        }
        match self.client.simple_query("SELECT 1; COMMIT").await {
            Ok(_) => Ok(()),
            Err(e) => Err(self.not_committed(e).await),
        }
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.prepared.clear();
        self.in_transaction = false;
        self.client.simple_query("ROLLBACK").await.map(|_| ()).map_err(|e| DbError::TransactionError(e.to_string()))
    }

    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
        self.manual = !on;
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.client.simple_query("SELECT 1").await.map(|_| ()).map_err(qerr)
    }
}

// ----------------------------------------------------------------------------- 스키마

/// 스키마($1)의 프로시저/함수 (확장이 만든 것, 집계/윈도 함수 제외)
const PG_ROUTINE_FILTER: &str = "n.nspname = $1 AND p.prokind IN ('f', 'p') \
    AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e')";

pub struct PostgresSchemaProvider {
    client: Arc<Client>,
}

fn pg_column_type(formatted: &str) -> ColumnType {
    let t = formatted.to_lowercase();
    if t.starts_with("timestamp") {
        ColumnType::DateTime
    } else if t.starts_with("time") {
        ColumnType::Time
    } else if t == "date" {
        ColumnType::Date
    } else if t == "boolean" {
        ColumnType::Boolean
    } else if t.contains("int") && !t.contains("interval") || t == "oid" {
        ColumnType::Integer
    } else if t.starts_with("numeric") || t.starts_with("decimal") || t.contains("double") || t == "real" || t == "money" {
        ColumnType::Float
    } else if t.starts_with("json") {
        ColumnType::Json
    } else if t == "bytea" {
        ColumnType::Blob
    } else if t == "uuid" {
        ColumnType::Uuid
    } else {
        ColumnType::Text
    }
}

const COLUMNS_SQL: &str = "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), \
        NOT a.attnotnull, COALESCE(a.attnum = ANY(i.indkey), false), col_description(a.attrelid, a.attnum) \
    FROM pg_attribute a \
    JOIN pg_class c ON c.oid = a.attrelid \
    JOIN pg_namespace n ON n.oid = c.relnamespace \
    LEFT JOIN pg_index i ON i.indrelid = c.oid AND i.indisprimary \
    WHERE n.nspname = $1 AND c.relkind IN ('r','p','v','m','f') AND a.attnum > 0 AND NOT a.attisdropped";

fn column_from_row(row: &tokio_postgres::Row) -> (String, ColumnMeta) {
    let table: String = row.get(0);
    let formatted: String = row.get(2);
    (
        table,
        ColumnMeta {
            name: row.get(1),
            data_type: pg_column_type(&formatted),
            raw_type_name: formatted,
            is_nullable: row.get(3),
            is_primary_key: row.get(4),
            comment: row.get(5),
        },
    )
}

#[async_trait]
impl SchemaProvider for PostgresSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        let row = self.client.query_one("SELECT current_database()::text", &[]).await.map_err(serr)?;
        Ok(vec![row.get(0)])
    }

    async fn get_view_source(&mut self, schema: &str, name: &str) -> Result<String, DbError> {
        let row = self
            .client
            .query_opt(
                "SELECT c.relkind::text, pg_get_viewdef(c.oid, true) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace                   WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('v', 'm')",
                &[&schema, &name],
            )
            .await
            .map_err(serr)?
            .ok_or_else(|| DbError::SchemaError(format!("view {schema}.{name} not found")))?;
        let kind: String = row.get(0);
        let def: String = row.get(1);
        let what = if kind == "m" { "MATERIALIZED VIEW" } else { "OR REPLACE VIEW" };
        Ok(format!("CREATE {what} {schema}.{name} AS\n{}", def.trim_end()))
    }

    async fn current_schema(&mut self) -> Result<Option<String>, DbError> {
        let row = self.client.query_one("SELECT current_schema()::text", &[]).await.map_err(serr)?;
        Ok(row.get(0))
    }

    /// 시스템 스키마를 뺀, 접근 가능한 스키마 (현재 search_path 스키마 우선)
    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT nspname::text FROM pg_namespace \
                  WHERE nspname NOT IN ('information_schema', 'pg_catalog', 'pg_toast') \
                    AND nspname NOT LIKE 'pg_temp_%' AND nspname NOT LIKE 'pg_toast_temp_%' \
                    AND has_schema_privilege(oid, 'USAGE') \
                  ORDER BY (nspname = current_schema()) DESC, nspname",
                &[],
            )
            .await
            .map_err(serr)?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT c.relname::text, c.relkind::text, obj_description(c.oid, 'pg_class') \
                   FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE n.nspname = $1 AND c.relkind IN ('r','p','v','m','f') AND NOT c.relispartition \
                  ORDER BY c.relname",
                &[&schema],
            )
            .await
            .map_err(serr)?;
        Ok(rows
            .iter()
            .map(|r| {
                let kind: String = r.get(1);
                TableMeta {
                    schema: schema.to_string(),
                    name: r.get(0),
                    is_view: kind == "v" || kind == "m",
                    comment: r.get(2),
                    columns: Vec::new(),
                }
            })
            .collect())
    }

    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let sql = format!("{COLUMNS_SQL} AND c.relname = $2 ORDER BY a.attnum");
        let rows = self.client.query(&sql, &[&schema, &table]).await.map_err(serr)?;
        Ok(rows.iter().map(|r| column_from_row(r).1).collect())
    }

    /// 테이블/뷰 + 컬럼 + 키를 쿼리 2번으로 가져온다 (테이블마다 왕복하지 않음)
    async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let mut tables = self.get_tables(schema).await?;
        let sql = format!("{COLUMNS_SQL} ORDER BY c.relname, a.attnum");
        let rows = self.client.query(&sql, &[&schema]).await.map_err(serr)?;
        let mut by_table: HashMap<String, Vec<ColumnMeta>> = HashMap::new();
        for r in &rows {
            let (t, c) = column_from_row(r);
            by_table.entry(t).or_default().push(c);
        }
        for t in &mut tables {
            t.columns = by_table.remove(&t.name).unwrap_or_default();
        }
        Ok(tables)
    }

    /// pg_sequences (PostgreSQL 10+). last_value 는 아직 쓰지 않았거나 권한이 없으면 NULL
    async fn get_sequences(&mut self, schema: &str) -> Result<Vec<SequenceMeta>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT sequencename::text, increment_by::text, min_value::text, max_value::text, last_value::text, cycle, cache_size::text                    FROM pg_sequences WHERE schemaname = $1 ORDER BY sequencename",
                &[&schema],
            )
            .await
            .map_err(serr)?;
        Ok(rows
            .iter()
            .map(|r| SequenceMeta {
                schema: schema.to_string(),
                name: r.get(0),
                increment_by: r.get(1),
                min_value: r.get(2),
                max_value: r.get(3),
                last_value: r.get(4),
                cycle: r.get(5),
                cache_size: r.get(6),
            })
            .collect())
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        Ok(self
            .get_columns(schema, table)
            .await?
            .into_iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name)
            .collect())
    }

    /// 프로시저/함수 (확장이 만든 것, 집계/윈도 함수 제외). 같은 이름의 오버로드는 하나로 묶고
    /// 파라미터는 첫 번째(가장 먼저 만든) 것을 보여 준다. 정의는 오버로드를 모두 담는다.
    async fn get_routines(&mut self, schema: &str) -> Result<Vec<RoutineMeta>, DbError> {
        let rows = self
            .client
            .query(
                &format!(
                    "SELECT p.proname::text, bool_or(p.prokind = 'f'), \
                            'md5:' || md5(string_agg(pg_get_functiondef(p.oid), '' ORDER BY p.oid)) \
                       FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                      WHERE {PG_ROUTINE_FILTER} \
                      GROUP BY p.proname ORDER BY p.proname"
                ),
                &[&schema],
            )
            .await
            .map_err(serr)?;
        let mut routines: Vec<RoutineMeta> = rows
            .iter()
            .map(|r| RoutineMeta {
                schema: schema.to_string(),
                name: r.get(0),
                is_function: r.get(1),
                valid: true,
                params: Some(Vec::new()),
                last_ddl: r.get(2),
            })
            .collect();

        // 오버로드마다 첫 번째 것의 인자: 이름/모드/타입 (proallargtypes 가 없으면 입력 인자만 있다)
        let rows = self
            .client
            .query(
                &format!(
                    "WITH f AS ( \
                       SELECT DISTINCT ON (p.proname) p.oid, p.proname, p.prokind, p.pronargdefaults, p.proargnames, p.proargmodes, \
                              COALESCE(p.proallargtypes, p.proargtypes::oid[]) AS types \
                         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                        WHERE {PG_ROUTINE_FILTER} \
                        ORDER BY p.proname, p.oid) \
                     SELECT f.proname::text, a.ord::int, COALESCE(f.proargnames[a.ord], '')::text, \
                            COALESCE(f.proargmodes[a.ord]::text, 'i'), format_type(a.t, NULL)::text, \
                            f.pronargdefaults::int, CASE WHEN f.prokind = 'f' THEN pg_get_function_result(f.oid)::text END \
                       FROM f LEFT JOIN LATERAL unnest(f.types) WITH ORDINALITY AS a(t, ord) ON true \
                      ORDER BY f.proname, a.ord"
                ),
                &[&schema],
            )
            .await
            .map_err(serr)?;
        let mut defaults: HashMap<String, i32> = HashMap::new();
        for r in &rows {
            let name: String = r.get(0);
            let Some(meta) = routines.iter_mut().find(|m| m.name == name) else { continue };
            let params = meta.params.get_or_insert_with(Vec::new);
            if let Some(result) = r.get::<_, Option<String>>(6).filter(|t| t != "void") {
                if !params.iter().any(|p| p.mode == "RETURN") {
                    params.insert(0, RoutineParam { name: String::new(), data_type: result, mode: "RETURN".into(), has_default: false });
                }
            }
            defaults.insert(name.clone(), r.get(5));
            let Some(_) = r.get::<_, Option<i32>>(1) else { continue }; // 인자 없음
            let mode = match r.get::<_, String>(3).as_str() {
                "o" => "OUT",
                "b" => "IN/OUT",
                "v" => "VARIADIC",
                "t" => continue, // RETURNS TABLE 의 컬럼 (반환 타입에 들어 있다)
                _ => "IN",
            };
            params.push(RoutineParam { name: r.get(2), data_type: r.get(4), mode: mode.into(), has_default: false });
        }
        // 기본값은 입력 인자의 마지막 pronargdefaults 개에 있다
        for meta in &mut routines {
            let n = defaults.get(&meta.name).copied().unwrap_or(0).max(0) as usize;
            if let Some(params) = meta.params.as_mut() {
                let inputs: Vec<usize> =
                    params.iter().enumerate().filter(|(_, p)| matches!(p.mode.as_str(), "IN" | "IN/OUT" | "VARIADIC")).map(|(i, _)| i).collect();
                for &i in inputs.iter().rev().take(n) {
                    params[i].has_default = true;
                }
            }
        }
        Ok(routines)
    }

    /// `pg_get_functiondef` 의 `CREATE OR REPLACE ...` (오버로드는 모두, 각 문장 끝에 `;`)
    async fn get_routine_source(&mut self, schema: &str, name: &str, is_function: bool) -> Result<String, DbError> {
        let kind = if is_function { "f" } else { "p" };
        let rows = self
            .client
            .query(
                &format!(
                    "SELECT pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                      WHERE {PG_ROUTINE_FILTER} AND p.proname = $2 AND p.prokind::text = $3 ORDER BY p.oid"
                ),
                &[&schema, &name, &kind],
            )
            .await
            .map_err(serr)?;
        if rows.is_empty() {
            return Err(DbError::SchemaError(format!(
                "object not found: {} {schema}.{name}",
                if is_function { "FUNCTION" } else { "PROCEDURE" }
            )));
        }
        let defs: Vec<String> = rows.iter().map(|r| format!("{};", r.get::<_, String>(0).trim_end())).collect();
        Ok(format!("{}\n", defs.join("\n\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_text_values_by_type() {
        assert!(matches!(convert_text(Some("t"), Some(&Type::BOOL)), DataValue::Bool(true)));
        assert!(matches!(convert_text(Some("42"), Some(&Type::INT4)), DataValue::Int(42)));
        assert!(matches!(convert_text(Some("1.5"), Some(&Type::FLOAT8)), DataValue::Float(f) if (f - 1.5).abs() < 1e-9));
        assert!(matches!(convert_text(Some("NaN"), Some(&Type::FLOAT8)), DataValue::Text(_)));
        assert!(matches!(convert_text(Some("12.50"), Some(&Type::NUMERIC)), DataValue::Float(_)));
        assert!(matches!(convert_text(Some("123456789012345678901234567890"), Some(&Type::NUMERIC)), DataValue::Text(_)));
        assert!(matches!(convert_text(Some(r#"{"a":1}"#), Some(&Type::JSONB)), DataValue::Json(_)));
        assert!(matches!(convert_text(Some("\\xdeadbeef"), Some(&Type::BYTEA)), DataValue::Bytes(b) if b == vec![0xde, 0xad, 0xbe, 0xef]));
        assert!(matches!(convert_text(Some("2024-05-06 07:08:09"), Some(&Type::TIMESTAMP)), DataValue::DateTime(_)));
        assert!(matches!(convert_text(None, Some(&Type::INT4)), DataValue::Null));
        assert!(matches!(convert_text(Some("{1,2}"), Some(&Type::INT4_ARRAY)), DataValue::Text(_)));
    }

    #[test]
    fn cursor_query_detection() {
        assert!(is_cursor_query("  SELECT 1"));
        assert!(is_cursor_query("with x as (select 1) select * from x"));
        assert!(!is_cursor_query("UPDATE t SET a = 1"));
        assert!(!is_cursor_query("CREATE TABLE t (a int)"));
    }
}
