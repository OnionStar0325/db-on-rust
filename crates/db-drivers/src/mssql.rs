use crate::util::percent_decode;
use async_trait::async_trait;
use db_core::{
    BoundValue, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RoutineMeta, RoutineParam, RowCursor, RowData, SchemaProvider, SequenceMeta, TableMeta,
};
use futures::TryStreamExt;
use std::sync::Arc;
use std::time::Instant;
use tiberius::{AuthMethod, Client, ColumnData, Config, QueryItem, Row};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;

pub struct MssqlDriver;

#[async_trait]
impl DbDriver for MssqlDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Mssql
    }

    fn display_name(&self) -> &'static str {
        "Microsoft SQL Server (Native TDS)"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let config = parse_mssql_config(connection_url)?;
        let tcp = TcpStream::connect(config.get_addr())
            .await
            .map_err(|e| DbError::ConnectionError(format!("TCP connection failed: {}", e)))?;
        tcp.set_nodelay(true)
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        let target = parse_mssql_url(connection_url).ok();
        let client = Client::connect(config, tcp.compat_write())
            .await
            .map_err(|e| explain_connect_error(e, target.as_ref()))?;

        Ok(Box::new(MssqlConnection { client: Arc::new(tokio::sync::Mutex::new(client)), open: None }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        let config = parse_mssql_config(connection_url)?;
        let tcp = TcpStream::connect(config.get_addr())
            .await
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;
        tcp.set_nodelay(true)
            .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        let target = parse_mssql_url(connection_url).ok();
        let client = Client::connect(config, tcp.compat_write())
            .await
            .map_err(|e| explain_connect_error(e, target.as_ref()))?;

        Ok(Box::new(MssqlSchemaProvider { client }))
    }
}

/// MSSQL 인증 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MssqlAuth {
    /// SQL Server 로그인 (사용자/비밀번호)
    SqlServer,
    /// Windows 인증 (NTLM): 도메인 계정 사용자/비밀번호. Windows 빌드에서만 지원
    Ntlm,
}

/// 파싱된 접속 정보 (테스트하기 쉽도록 tiberius Config 와 분리)
#[derive(Debug, PartialEq, Eq)]
pub struct MssqlTarget {
    pub user: String,
    pub password: String,
    pub auth: MssqlAuth,
    /// NTLM 도메인 (`domain=` 파라미터, 또는 사용자 이름의 `DOMAIN\user`)
    pub domain: Option<String>,
    pub host: String,
    pub port: u16,
    pub database: Option<String>,
    /// encrypt 파라미터: Some(true)=필수, Some(false)=로그인만 암호화, None=기본(필수)
    pub encrypt: Option<bool>,
    /// encrypt=disable 이면 암호화를 아예 쓰지 않음
    pub no_encryption: bool,
    pub trust_cert: bool,
}

/// `mssql://사용자:비밀번호@호스트:포트/데이터베이스?encrypt=true&trustServerCertificate=true&auth=ntlm&domain=CORP`
/// - `encrypt`: true(기본, 전체 TLS) / false(로그인만 암호화) / disable(TLS 사용 안 함)
/// - `trustServerCertificate`: 서버 인증서를 검증 없이 신뢰 (기본 true: 자체 서명 인증서를 쓰는 서버가 많다)
/// - `auth`: sql(기본) / ntlm(Windows 인증). `domain` 은 NTLM 도메인 (`DOMAIN\user` 로 써도 된다)
pub fn parse_mssql_url(url: &str) -> Result<MssqlTarget, DbError> {
    let clean = url.trim();
    let rest = clean
        .strip_prefix("mssql://")
        .or_else(|| clean.strip_prefix("sqlserver://"))
        .ok_or_else(|| DbError::ConnectionError("MSSQL URL must start with mssql://".to_string()))?;

    let (main, query) = match rest.split_once('?') {
        Some((m, q)) => (m, q),
        None => (rest, ""),
    };
    let (auth, host_part) = match main.rfind('@') {
        Some(i) => (Some(&main[..i]), &main[i + 1..]),
        None => (None, main),
    };
    let (user, password) = match auth {
        Some(a) => match a.find(':') {
            Some(i) => (percent_decode(&a[..i]), percent_decode(&a[i + 1..])),
            None => (percent_decode(a), String::new()),
        },
        None => (String::new(), String::new()),
    };
    if user.is_empty() {
        return Err(DbError::ConnectionError(
            "MSSQL connection requires a user: mssql://user:password@host:1433/database".to_string(),
        ));
    }

    let (hostport, database) = match host_part.split_once('/') {
        Some((h, d)) => (h, Some(percent_decode(d.trim_matches('/'))).filter(|d| !d.is_empty())),
        None => (host_part, None),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(1433)),
        None => (hostport.to_string(), 1433),
    };
    if host.is_empty() {
        return Err(DbError::ConnectionError("MSSQL URL is missing the host".to_string()));
    }

    let mut target = MssqlTarget {
        user,
        password,
        auth: MssqlAuth::SqlServer,
        domain: None,
        host,
        port,
        database,
        encrypt: None,
        no_encryption: false,
        trust_cert: true,
    };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (k.to_ascii_lowercase(), v.to_ascii_lowercase());
        match k.as_str() {
            "encrypt" => match v.as_str() {
                "true" | "yes" | "required" => target.encrypt = Some(true),
                "false" | "no" | "off" => target.encrypt = Some(false),
                "disable" | "disabled" | "notsupported" => target.no_encryption = true,
                _ => {}
            },
            "trustservercertificate" => target.trust_cert = !matches!(v.as_str(), "false" | "no" | "0"),
            "auth" | "authentication" => {
                target.auth = match v.as_str() {
                    "ntlm" | "windows" | "sspi" => MssqlAuth::Ntlm,
                    _ => MssqlAuth::SqlServer,
                }
            }
            "domain" => {
                // 도메인은 대소문자를 그대로 둔다
                let raw = pair.split_once('=').map(|(_, v)| percent_decode(v)).unwrap_or_default();
                target.domain = Some(raw.trim().to_string()).filter(|d| !d.is_empty());
            }
            _ => {}
        }
    }
    Ok(target)
}

/// 인증 방식. NTLM 은 `DOMAIN\user` 형식으로 넘긴다 (사용자 이름에 이미 도메인이 있으면 그대로)
fn auth_method(t: &MssqlTarget) -> Result<AuthMethod, DbError> {
    match t.auth {
        MssqlAuth::SqlServer => Ok(AuthMethod::sql_server(&t.user, &t.password)),
        MssqlAuth::Ntlm => ntlm_auth(&ntlm_user(t), &t.password),
    }
}

/// NTLM 사용자: `domain` 이 있고 사용자 이름에 도메인이 없으면 `DOMAIN\user`
fn ntlm_user(t: &MssqlTarget) -> String {
    match &t.domain {
        Some(d) if !t.user.contains('\\') => format!("{d}\\{}", t.user),
        _ => t.user.clone(),
    }
}

#[cfg(windows)]
fn ntlm_auth(user: &str, password: &str) -> Result<AuthMethod, DbError> {
    Ok(AuthMethod::windows(user, password))
}

#[cfg(not(windows))]
fn ntlm_auth(_user: &str, _password: &str) -> Result<AuthMethod, DbError> {
    Err(DbError::ConnectionError("NTLM (Windows) authentication is only available in the Windows build".to_string()))
}

/// 연결 오류에 원인별 안내를 붙인다 (인증서 검증 실패, NTLM 로그인 실패)
fn explain_connect_error(e: tiberius::error::Error, t: Option<&MssqlTarget>) -> DbError {
    let msg = e.to_string();
    let lower = msg.to_ascii_lowercase();
    let hint = if lower.contains("certificate") || lower.contains("unknownissuer") || lower.contains("invalid peer") {
        " (the server certificate is not trusted: install a trusted certificate or enable 'Trust server certificate')"
    } else if t.is_some_and(|t| t.auth == MssqlAuth::Ntlm) && (lower.contains("18452") || lower.contains("untrusted domain") || lower.contains("login failed")) {
        " (NTLM login was rejected: check the domain, user and password, and that the server accepts Windows authentication)"
    } else {
        ""
    };
    DbError::ConnectionError(format!("TDS handshake failed: {msg}{hint}"))
}

/// MSSQL 연결 설정 (URL 또는 ADO.NET 연결 문자열: Server=...;Database=...;User Id=...;Password=...)
fn parse_mssql_config(url: &str) -> Result<Config, DbError> {
    let clean = url.trim();

    if clean.contains(';') && clean.contains('=') {
        return Config::from_ado_string(clean)
            .map_err(|e| DbError::ConnectionError(format!("Invalid ADO connection string: {}", e)));
    }

    let t = parse_mssql_url(clean)?;
    let mut config = Config::new();
    config.host(&t.host);
    config.port(t.port);
    config.authentication(auth_method(&t)?);
    if let Some(db) = &t.database {
        config.database(db);
    }
    if t.no_encryption {
        config.encryption(tiberius::EncryptionLevel::NotSupported);
    } else if t.encrypt == Some(false) {
        config.encryption(tiberius::EncryptionLevel::Off);
    }
    if t.trust_cert {
        config.trust_cert(); // 자체 서명 인증서를 쓰는 개발/사내 서버가 많아 기본값은 신뢰
    }
    Ok(config)
}

/// 커서가 연결을 독점(OwnedMutexGuard)할 수 있도록 Arc<Mutex> 로 보관한다.
pub struct MssqlConnection {
    client: Arc<tokio::sync::Mutex<Client<Compat<TcpStream>>>>,
    /// 열린 트랜잭션이 있는지 마지막으로 확인한 값. 그 뒤의 문장이 바꿨을 수 있으면 None (다음에 서버에 묻는다)
    open: Option<bool>,
}

fn mssql_column_meta(col: &tiberius::Column) -> ColumnMeta {
    let raw = format!("{:?}", col.column_type());
    ColumnMeta {
        name: col.name().to_string(),
        data_type: mssql_type_of(&raw),
        raw_type_name: raw.to_uppercase(),
        is_nullable: true,
        is_primary_key: false,
        comment: None,
    }
}

/// tiberius 의 ColumnType 이름 → 공통 컬럼 타입
fn mssql_type_of(raw: &str) -> ColumnType {
    let t = raw.to_lowercase();
    if t == "bit" || t == "bitn" {
        ColumnType::Boolean
    } else if t.starts_with("int") || t == "bigint" || t == "bigintn" {
        ColumnType::Integer
    } else if t.starts_with("float") || t.starts_with("decimal") || t.starts_with("numeric") || t.starts_with("money") || t.starts_with("smallmoney") {
        ColumnType::Float
    } else if t == "daten" {
        ColumnType::Date
    } else if t == "timen" {
        ColumnType::Time
    } else if t.starts_with("datetime") || t == "smalldatetime" {
        ColumnType::DateTime
    } else if t == "guid" {
        ColumnType::Uuid
    } else if t.contains("binary") || t == "image" || t.contains("varbin") {
        ColumnType::Blob
    } else {
        // xml 을 포함한 나머지는 텍스트
        ColumnType::Text
    }
}

/// 영향 행 수를 알려 줘야 하는 DML (INSERT/UPDATE/DELETE/MERGE, OUTPUT 절 없는 것).
/// 행 수는 RPC(`execute`) 결과로만 얻을 수 있어서 이 문장들만 RPC 로 보낸다. DML 은 sp_executesql 안에서
/// 실행해도 바깥 트랜잭션(수동 커밋 모드 포함)에 그대로 묶인다.
/// 나머지(조회, DDL, SET, USE, BEGIN/COMMIT, #임시 테이블 생성, EXEC 등)는 SQL 배치로 보낸다:
/// RPC 로 보내면 그 효과가 프로시저 범위에 갇힌다 (#임시 테이블 삭제, SET 원복, BEGIN TRAN 은 오류 266).
/// 바인드 값. 문자열 계열은 NVARCHAR 로 보내고 서버가 대상 컬럼 타입으로 암묵 변환한다
fn mssql_param(v: &DataValue) -> Box<dyn tiberius::ToSql> {
    match v {
        DataValue::Null => Box::new(Option::<String>::None),
        DataValue::Bool(b) => Box::new(*b as i64),
        DataValue::Int(n) => Box::new(*n),
        DataValue::UInt(n) => Box::new(n.to_string()),
        DataValue::Float(f) => Box::new(*f),
        DataValue::Text(s) | DataValue::DateTime(s) => Box::new(s.clone()),
        DataValue::Json(j) => Box::new(j.to_string()),
        DataValue::Bytes(b) => Box::new(b.clone()),
    }
}

fn is_counted_dml(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or("");
    let writes = matches!(first, "insert" | "update" | "delete" | "merge");
    writes && !lower.contains(" output ") && !lower.contains("\noutput ")
}

struct MssqlFetchCmd {
    n: usize,
    reply: tokio::sync::oneshot::Sender<Result<(Vec<RowData>, bool), DbError>>,
}

/// MSSQL 네이티브 커서: 전용 태스크가 연결과 TDS 결과 스트림을 소유하고,
/// 요청받은 만큼만 스트림에서 읽는다 (나머지 행은 서버/소켓 버퍼에 남아 있다).
pub struct MssqlCursor {
    columns: Vec<ColumnMeta>,
    tx: tokio::sync::mpsc::UnboundedSender<MssqlFetchCmd>,
}

#[async_trait]
impl RowCursor for MssqlCursor {
    fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(MssqlFetchCmd { n: n.max(1), reply })
            .map_err(|_| DbError::QueryError("cursor is closed".to_string()))?;
        rx.await.map_err(|_| DbError::QueryError("cursor task ended".to_string()))?
    }
}

impl MssqlConnection {
    /// `sql` 을 실행하기 전에: 이 문장이 성공해도 트랜잭션 상태가 그대로라고 확신할 수 없으면 확인한 값을 버린다.
    /// 조회와 DML 하나는 열린 트랜잭션을 끝내지 않으므로, 이어서 실행할 때 서버에 다시 묻지 않는다
    fn forget_state(&mut self, sql: &str) {
        let keeps = db_core::is_read_only_sql(sql) || self.open == Some(true) && is_counted_dml(sql);
        if !keeps || db_core::mentions_transaction_end(sql) {
            self.open = None;
        }
    }

    /// SQL 배치로 실행한다 (결과는 버림). `execute`/`query` 는 sp_executesql(RPC) 로 실행되어
    /// 그 안에서 연 트랜잭션이나 SET 옵션이 프로시저 범위에 갇히므로(오류 266, 설정 원복),
    /// 트랜잭션 제어와 세션 설정은 배치로 보낸다.
    async fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.open = None;
        let mut client = self.client.lock().await;
        let stream = client.simple_query(sql).await.map_err(|e| DbError::TransactionError(e.to_string()))?;
        stream.into_results().await.map_err(|e| DbError::TransactionError(e.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl DbConnection for MssqlConnection {
    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        self.forget_state(sql);
        let start = Instant::now();
        let mut client = self.client.lock().await;

        // 결과 집합이 없는 DML 은 execute 로 실행해야 영향 행 수를 알 수 있다
        if is_counted_dml(sql) {
            let res = client
                .execute(sql, &[])
                .await
                .map_err(|e| DbError::QueryError(format!("MSSQL execute error: {}", e)))?;
            return Ok(QueryResult {
                columns: vec![],
                rows: vec![],
                total_rows: 0,
                affected_rows: res.rows_affected().iter().sum(),
                execution_time_ms: start.elapsed().as_millis() as u64,
                ..Default::default()
            });
        }

        // 나머지는 SQL 배치로 (세션 효과가 유지되도록)
        let mut stream = client
            .simple_query(sql)
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL query error: {}", e)))?;

        // 첫 결과 집합만 사용하고, 나머지는 연결이 깨끗하도록 끝까지 읽어서 버린다. 빈 결과도 컬럼 정보를 유지한다.
        let mut columns: Vec<ColumnMeta> = Vec::new();
        let mut rows: Vec<RowData> = Vec::new();
        let mut result_sets = 0;
        while let Some(item) = stream
            .try_next()
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL result fetch error: {}", e)))?
        {
            match item {
                QueryItem::Metadata(meta) => {
                    result_sets += 1;
                    if result_sets == 1 {
                        columns = meta.columns().iter().map(mssql_column_meta).collect();
                    }
                }
                QueryItem::Row(row) => {
                    if result_sets <= 1 {
                        rows.push(convert_mssql_row(row));
                    }
                }
            }
        }

        let total_rows = rows.len();
        Ok(QueryResult {
            columns,
            rows,
            total_rows,
            affected_rows: 0,
            execution_time_ms: start.elapsed().as_millis() as u64,
            ..Default::default()
        })
    }

    async fn open_cursor(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        cancel_token: CancellationToken,
    ) -> Result<Box<dyn RowCursor>, DbError> {
        // 결과 집합이 없는 DML 은 execute 로 실행해야 영향 행 수를 알 수 있다 (execute_query 와 같은 경로)
        if is_counted_dml(sql) {
            let result = self.execute_query(sql, &[], cancel_token).await?;
            return Ok(Box::new(db_core::BufferedCursor::from_result(result)));
        }
        self.open = None;
        let client = Arc::clone(&self.client);
        let sql = sql.to_string();
        let (init_tx, init_rx) = tokio::sync::oneshot::channel::<Result<Vec<ColumnMeta>, DbError>>();
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<MssqlFetchCmd>();

        tokio::spawn(async move {
            let mut guard = client.lock_owned().await;
            // SQL 배치로 (세션 효과가 유지되도록, is_counted_dml 참고)
            let mut stream = match guard.simple_query(sql.as_str()).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(format!("MSSQL query error: {}", e))));
                    return;
                }
            };

            // 첫 번째 결과 집합의 메타데이터를 읽는다
            let mut columns: Vec<ColumnMeta> = Vec::new();
            let mut pending: Option<Row> = None;
            let mut finished = false;
            match stream.try_next().await {
                Ok(Some(QueryItem::Metadata(meta))) => {
                    columns = meta.columns().iter().map(mssql_column_meta).collect();
                }
                Ok(Some(QueryItem::Row(row))) => {
                    columns = row.columns().iter().map(mssql_column_meta).collect();
                    pending = Some(row);
                }
                Ok(None) => finished = true,
                Err(e) => {
                    let _ = init_tx.send(Err(DbError::QueryError(format!("MSSQL result fetch error: {}", e))));
                    return;
                }
            }
            let _ = init_tx.send(Ok(columns));

            while let Some(cmd) = cmd_rx.recv().await {
                let mut out: Vec<RowData> = Vec::new();
                let mut error: Option<DbError> = None;
                if let Some(row) = pending.take() {
                    out.push(convert_mssql_row(row));
                }

                // 다음 행(또는 종료)을 읽는 도우미: 두 번째 결과 집합이 시작되면 종료로 본다
                while error.is_none() && !finished && out.len() < cmd.n {
                    match stream.try_next().await {
                        Ok(Some(QueryItem::Row(row))) => out.push(convert_mssql_row(row)),
                        Ok(Some(QueryItem::Metadata(_))) | Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(format!("MSSQL result fetch error: {}", e))),
                    }
                }

                // 한 행 미리 읽어 "더 있는지"를 정확히 알려 준다
                if error.is_none() && !finished && out.len() >= cmd.n {
                    match stream.try_next().await {
                        Ok(Some(QueryItem::Row(row))) => pending = Some(row),
                        Ok(Some(QueryItem::Metadata(_))) | Ok(None) => finished = true,
                        Err(e) => error = Some(DbError::QueryError(format!("MSSQL result fetch error: {}", e))),
                    }
                }

                let done = finished && pending.is_none();
                let _ = cmd.reply.send(match error {
                    Some(e) => Err(e),
                    None => Ok((out, done)),
                });
            }
        });

        let columns = init_rx
            .await
            .map_err(|_| DbError::QueryError("cursor task ended".to_string()))??;
        Ok(Box::new(MssqlCursor { columns, tx: cmd_tx }))
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        self.forget_state(sql);
        let mut client = self.client.lock().await;
        if !params.is_empty() {
            // 바인드 변수 (@P1, @P2 ...): sp_executesql 로 실행되어 같은 문장은 실행 계획을 재사용한다
            let values: Vec<Box<dyn tiberius::ToSql>> = params.iter().map(|p| mssql_param(&p.value)).collect();
            let refs: Vec<&dyn tiberius::ToSql> = values.iter().map(|b| b.as_ref()).collect();
            let res = client
                .execute(sql, &refs)
                .await
                .map_err(|e| DbError::QueryError(format!("MSSQL execute statement error: {}", e)))?;
            return Ok(res.rows_affected().iter().sum());
        }
        if !is_counted_dml(sql) {
            // 행 수가 필요 없는 문장은 SQL 배치로 (세션 효과가 유지되도록)
            let stream = client
                .simple_query(sql)
                .await
                .map_err(|e| DbError::QueryError(format!("MSSQL execute statement error: {}", e)))?;
            stream
                .into_results()
                .await
                .map_err(|e| DbError::QueryError(format!("MSSQL execute statement error: {}", e)))?;
            return Ok(0);
        }
        let res = client
            .execute(sql, &[])
            .await
            .map_err(|e| DbError::QueryError(format!("MSSQL execute statement error: {}", e)))?;

        let affected = res.rows_affected().iter().sum();
        Ok(affected)
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        self.batch("BEGIN TRANSACTION;").await
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        // 수동 커밋 모드에서는 열린 트랜잭션이 없을 수 있다.
        // 직접 쓴 BEGIN TRAN 은 트랜잭션을 겹치게 하고 COMMIT 은 한 겹만 끝내므로, 실제로 커밋되게 겹친 수만큼 보낸다
        self.batch("DECLARE @n INT = @@TRANCOUNT; WHILE @n > 0 BEGIN COMMIT TRANSACTION; SET @n = @n - 1; END").await
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        self.batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;").await
    }

    async fn transaction_open(&mut self, ask: bool) -> Option<bool> {
        if ask || self.open.is_none() {
            self.open = None;
            // 커밋할 수 없는 트랜잭션(XACT_STATE -1)은 롤백밖에 할 수 없으므로 여기서 끝낸다
            let sql = "IF XACT_STATE() = -1 ROLLBACK TRANSACTION; SELECT @@TRANCOUNT";
            let mut client = self.client.lock().await;
            let row = client.simple_query(sql).await.ok()?.into_row().await.ok()??;
            self.open = row.try_get::<i32, _>(0).ok()?.map(|n| n > 0);
        }
        self.open
    }

    async fn set_auto_commit(&mut self, on: bool) -> Result<(), DbError> {
        // IMPLICIT_TRANSACTIONS ON: 첫 문장에서 트랜잭션이 자동으로 열리고 COMMIT/ROLLBACK 전까지 유지된다
        self.batch(if on { "SET IMPLICIT_TRANSACTIONS OFF;" } else { "SET IMPLICIT_TRANSACTIONS ON;" }).await
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        self.execute_statement("SELECT 1;", &[], CancellationToken::new())
            .await?;
        Ok(())
    }
}

/// DECIMAL/NUMERIC → 정밀도를 잃지 않는 값 (i64 범위 정수 → Int, 짧은 소수 → Float, 그 외 문자열)
fn numeric_value(value: i128, scale: u8) -> DataValue {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let text = if scale == 0 {
        digits
    } else {
        let scale = scale as usize;
        let padded = format!("{:0>width$}", digits, width = scale + 1);
        let (int_part, frac) = padded.split_at(padded.len() - scale);
        format!("{int_part}.{frac}")
    };
    let text = if negative { format!("-{text}") } else { text };
    if let Ok(i) = text.parse::<i64>() {
        return DataValue::Int(i);
    }
    match text.parse::<f64>() {
        Ok(f) if text.len() <= 15 => DataValue::Float(f),
        _ => DataValue::Text(text),
    }
}

fn naive_datetime(data: &ColumnData<'static>) -> DataValue {
    use tiberius::FromSql;
    match chrono::NaiveDateTime::from_sql(data) {
        Ok(Some(dt)) => DataValue::DateTime(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
        _ => DataValue::Null,
    }
}

fn convert_cell(data: &ColumnData<'_>) -> DataValue {
    use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
    use tiberius::FromSql;

    match data {
        ColumnData::U8(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I16(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I32(Some(v)) => DataValue::Int(*v as i64),
        ColumnData::I64(Some(v)) => DataValue::Int(*v),
        ColumnData::F32(Some(v)) => crate::util::single_value(*v),
        ColumnData::F64(Some(v)) => DataValue::Float(*v),
        ColumnData::Bit(Some(v)) => DataValue::Bool(*v),
        // 문자열은 JSON 모양이어도 원문 그대로 (줄바꿈·키 순서 유지. JSON View 는 문자열을 직접 푼다)
        ColumnData::String(Some(v)) => DataValue::Text(v.as_ref().to_string()),
        ColumnData::Binary(Some(v)) => DataValue::Bytes(v.as_ref().to_vec()),
        ColumnData::Guid(Some(v)) => DataValue::Text(v.to_string().to_uppercase()),
        ColumnData::Numeric(Some(n)) => numeric_value(n.value(), n.scale()),
        ColumnData::Xml(Some(x)) => DataValue::Text(x.as_ref().to_string()),
        // tiberius 의 FromSql 은 'static 데이터를 요구하므로 (Copy 인) 값을 새 ColumnData 로 다시 감싸서 넘긴다
        ColumnData::DateTime(Some(v)) => naive_datetime(&ColumnData::DateTime(Some(*v))),
        ColumnData::SmallDateTime(Some(v)) => naive_datetime(&ColumnData::SmallDateTime(Some(*v))),
        ColumnData::DateTime2(Some(v)) => naive_datetime(&ColumnData::DateTime2(Some(*v))),
        ColumnData::Date(Some(d)) => match NaiveDate::from_sql(&ColumnData::Date(Some(*d))) {
            Ok(Some(d)) => DataValue::DateTime(d.format("%Y-%m-%d").to_string()),
            _ => DataValue::Null,
        },
        ColumnData::Time(Some(t)) => match NaiveTime::from_sql(&ColumnData::Time(Some(*t))) {
            Ok(Some(t)) => DataValue::DateTime(t.format("%H:%M:%S%.f").to_string()),
            _ => DataValue::Null,
        },
        // datetimeoffset 은 UTC 시각 + 오프셋(분)으로 전달되므로 현지 시각으로 바꿔서 보여 준다
        ColumnData::DateTimeOffset(Some(dto)) => {
            let (offset, dt2) = (dto.offset(), dto.datetime2());
            match NaiveDateTime::from_sql(&ColumnData::DateTime2(Some(dt2))) {
                Ok(Some(utc)) => {
                    let local = utc + chrono::Duration::minutes(offset as i64);
                    let sign = if offset < 0 { '-' } else { '+' };
                    let abs = offset.unsigned_abs();
                    DataValue::DateTime(format!(
                        "{} {}{:02}:{:02}",
                        local.format("%Y-%m-%d %H:%M:%S%.f"),
                        sign,
                        abs / 60,
                        abs % 60
                    ))
                }
                _ => DataValue::Null,
            }
        }
        // 나머지(NULL 값 포함)
        _ => DataValue::Null,
    }
}

fn convert_mssql_row(row: Row) -> RowData {
    RowData { values: row.into_iter().map(|c| convert_cell(&c)).collect() }
}

pub struct MssqlSchemaProvider {
    client: Client<Compat<TcpStream>>,
}

fn serr<E: std::fmt::Display>(e: E) -> DbError {
    DbError::SchemaError(e.to_string())
}

/// sys.types 이름 + 길이/정밀도 → 표시용 타입명
fn describe_mssql_type(name: &str, max_length: i32, precision: i32, scale: i32) -> String {
    match name {
        "varchar" | "char" | "varbinary" | "binary" => {
            if max_length < 0 { format!("{name}(max)") } else { format!("{name}({max_length})") }
        }
        // 유니코드 타입은 max_length 가 바이트 수
        "nvarchar" | "nchar" => {
            if max_length < 0 { format!("{name}(max)") } else { format!("{name}({})", max_length / 2) }
        }
        "decimal" | "numeric" => format!("{name}({precision},{scale})"),
        "datetime2" | "datetimeoffset" | "time" if scale != 7 => format!("{name}({scale})"),
        other => other.to_string(),
    }
}

fn column_type_from_sys(name: &str) -> ColumnType {
    match name {
        "bit" => ColumnType::Boolean,
        "tinyint" | "smallint" | "int" | "bigint" => ColumnType::Integer,
        "decimal" | "numeric" | "float" | "real" | "money" | "smallmoney" => ColumnType::Float,
        "date" => ColumnType::Date,
        "time" => ColumnType::Time,
        "datetime" | "datetime2" | "smalldatetime" | "datetimeoffset" => ColumnType::DateTime,
        "uniqueidentifier" => ColumnType::Uuid,
        "binary" | "varbinary" | "image" | "timestamp" | "rowversion" => ColumnType::Blob,
        _ => ColumnType::Text,
    }
}

const COLUMNS_SQL: &str = "SELECT o.name, c.name, ty.name, CAST(c.max_length AS INT), CAST(c.precision AS INT), CAST(c.scale AS INT), \
        CAST(c.is_nullable AS INT), CAST(CASE WHEN pk.column_id IS NULL THEN 0 ELSE 1 END AS INT), CAST(ep.value AS NVARCHAR(4000)) \
    FROM sys.columns c \
    JOIN sys.objects o ON o.object_id = c.object_id \
    JOIN sys.schemas s ON s.schema_id = o.schema_id \
    JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
    LEFT JOIN (SELECT ic.object_id, ic.column_id FROM sys.index_columns ic \
               JOIN sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
               WHERE i.is_primary_key = 1) pk ON pk.object_id = c.object_id AND pk.column_id = c.column_id \
    LEFT JOIN sys.extended_properties ep ON ep.class = 1 AND ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = 'MS_Description' \
    WHERE s.name = @P1 AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0";

fn column_from(row: &Row) -> Option<(String, ColumnMeta)> {
    let table = row.get::<&str, _>(0)?.to_string();
    let name = row.get::<&str, _>(1)?.to_string();
    let ty = row.get::<&str, _>(2)?;
    let (len, prec, scale) = (row.get::<i32, _>(3)?, row.get::<i32, _>(4)?, row.get::<i32, _>(5)?);
    Some((
        table,
        ColumnMeta {
            name,
            data_type: column_type_from_sys(ty),
            raw_type_name: describe_mssql_type(ty, len, prec, scale),
            is_nullable: row.get::<i32, _>(6)? != 0,
            is_primary_key: row.get::<i32, _>(7)? != 0,
            comment: row.get::<&str, _>(8).map(|s| s.to_string()),
        },
    ))
}

/// 프로시저/함수 오브젝트 유형: P/PC = 프로시저(T-SQL/CLR), FN/FS = 스칼라 함수, IF/TF/FT = 테이블 함수
const ROUTINE_TYPES: &str = "'P', 'PC', 'FN', 'FS', 'IF', 'TF', 'FT'";

fn is_function_type(t: &str) -> bool {
    matches!(t.trim(), "FN" | "FS" | "IF" | "TF" | "FT")
}

/// 저장된 정의(`CREATE PROCEDURE ...`)를 다시 실행할 수 있는 `CREATE OR ALTER ...` 로 바꾼다.
/// 앞쪽 주석/공백은 그대로 두고 첫 `CREATE` 만 바꾼다. 끝에는 배치 구분자 `GO` 줄을 붙인다 (스크립트 실행 시 문장 경계).
fn to_create_or_alter(definition: &str) -> String {
    let def = definition.trim_end();
    // 앞쪽 공백/주석 건너뛰기
    let mut i = 0;
    let b = def.as_bytes();
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if def[i..].starts_with("--") {
            i = def[i..].find('\n').map_or(def.len(), |k| i + k + 1);
        } else if def[i..].starts_with("/*") {
            i = def[i + 2..].find("*/").map_or(def.len(), |k| i + 2 + k + 2);
        } else {
            break;
        }
    }
    let rest = &def[i..];
    let head: String = rest.chars().take(32).collect::<String>().to_ascii_lowercase();
    let words: Vec<&str> = head.split_whitespace().collect();
    let body = if words.first() == Some(&"create") && words.get(1) != Some(&"or") {
        format!("{}CREATE OR ALTER{}", &def[..i], &rest["create".len()..])
    } else {
        def.to_string()
    };
    format!("{body}\nGO\n")
}

#[async_trait]
impl SchemaProvider for MssqlSchemaProvider {
    /// 연결된 데이터베이스 (MSSQL 은 연결 단위로 하나의 데이터베이스를 쓴다)
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        let rows = self
            .client
            .query("SELECT DB_NAME()", &[])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(|r| r.get::<&str, _>(0).map(|s| s.to_string())).collect())
    }

    async fn get_view_source(&mut self, schema: &str, name: &str) -> Result<String, DbError> {
        let rows = self
            .client
            .query("SELECT OBJECT_DEFINITION(OBJECT_ID(QUOTENAME(@P1) + '.' + QUOTENAME(@P2)))", &[&schema, &name])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        rows.first()
            .and_then(|r| r.get::<&str, _>(0))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DbError::SchemaError(format!("view {schema}.{name} not found or no privilege")))
    }

    async fn current_schema(&mut self) -> Result<Option<String>, DbError> {
        let rows = self
            .client
            .query("SELECT SCHEMA_NAME()", &[])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.first().and_then(|r| r.get::<&str, _>(0)).map(|s| s.to_string()))
    }

    /// 사용자 스키마 (시스템 스키마/내장 역할 스키마 제외, 테이블/뷰/루틴이 있는 것만, 기본 스키마 우선)
    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        let rows = self
            .client
            .query(
                format!("SELECT s.name FROM sys.schemas s \
                  WHERE s.schema_id < 16384 AND s.name NOT IN ('sys', 'INFORMATION_SCHEMA', 'guest') \
                    AND EXISTS (SELECT 1 FROM sys.objects o WHERE o.schema_id = s.schema_id AND o.type IN ('U', 'V', {ROUTINE_TYPES}) AND o.is_ms_shipped = 0) \
                  ORDER BY CASE WHEN s.name = SCHEMA_NAME() THEN 0 ELSE 1 END, s.name"),
                &[],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(|r| r.get::<&str, _>(0).map(|s| s.to_string())).collect())
    }

    async fn get_tables(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT o.name, o.type, CAST(ep.value AS NVARCHAR(4000)) FROM sys.objects o \
                   JOIN sys.schemas s ON s.schema_id = o.schema_id \
                   LEFT JOIN sys.extended_properties ep ON ep.class = 1 AND ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.name = 'MS_Description' \
                  WHERE s.name = @P1 AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0 ORDER BY o.name",
                &[&schema],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(TableMeta {
                    schema: schema.to_string(),
                    name: r.get::<&str, _>(0)?.to_string(),
                    is_view: r.get::<&str, _>(1)?.trim() == "V",
                    comment: r.get::<&str, _>(2).map(|s| s.to_string()),
                    columns: Vec::new(),
                })
            })
            .collect())
    }

    async fn get_columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let sql = format!("{COLUMNS_SQL} AND o.name = @P2 ORDER BY c.column_id");
        let rows = self
            .client
            .query(sql, &[&schema, &table])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        Ok(rows.iter().filter_map(column_from).map(|(_, c)| c).collect())
    }

    /// 테이블/뷰 + 컬럼 + 키를 쿼리 2번으로 가져온다
    async fn get_schema_objects(&mut self, schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let mut tables = self.get_tables(schema).await?;
        let sql = format!("{COLUMNS_SQL} ORDER BY o.name, c.column_id");
        let rows = self
            .client
            .query(sql, &[&schema])
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        let mut by_table: std::collections::HashMap<String, Vec<ColumnMeta>> = std::collections::HashMap::new();
        for r in &rows {
            if let Some((t, c)) = column_from(r) {
                by_table.entry(t).or_default().push(c);
            }
        }
        for t in &mut tables {
            t.columns = by_table.remove(&t.name).unwrap_or_default();
        }
        Ok(tables)
    }

    /// sys.sequences (SQL Server 2012+). 값 컬럼은 sql_variant 라 문자열로 바꿔 읽는다
    async fn get_sequences(&mut self, schema: &str) -> Result<Vec<SequenceMeta>, DbError> {
        let rows = self
            .client
            .query(
                "SELECT q.name, CAST(q.increment AS NVARCHAR(40)), CAST(q.minimum_value AS NVARCHAR(40)),                         CAST(q.maximum_value AS NVARCHAR(40)), CAST(q.current_value AS NVARCHAR(40)), CAST(q.is_cycling AS INT),                         CASE WHEN q.is_cached = 0 THEN N'0' ELSE CAST(q.cache_size AS NVARCHAR(20)) END                    FROM sys.sequences q JOIN sys.schemas s ON s.schema_id = q.schema_id                   WHERE s.name = @P1 ORDER BY q.name",
                &[&schema],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        let text = |r: &Row, i: usize| r.get::<&str, _>(i).map(|s| s.to_string());
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(SequenceMeta {
                    schema: schema.to_string(),
                    name: text(r, 0)?,
                    increment_by: text(r, 1).unwrap_or_default(),
                    min_value: text(r, 2),
                    max_value: text(r, 3),
                    last_value: text(r, 4),
                    cycle: r.get::<i32, _>(5).unwrap_or(0) != 0,
                    cache_size: text(r, 6),
                })
            })
            .collect())
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        Ok(self.get_columns(schema, table).await?.into_iter().filter(|c| c.is_primary_key).map(|c| c.name).collect())
    }

    /// 프로시저/함수와 파라미터. 마지막 DDL 시각은 sys.objects.modify_date.
    /// T-SQL 파라미터의 기본값은 카탈로그에 남지 않아(has_default_value 는 CLR 만) 기본값 여부는 알 수 없다.
    async fn get_routines(&mut self, schema: &str) -> Result<Vec<RoutineMeta>, DbError> {
        let rows = self
            .client
            .query(
                format!(
                    "SELECT o.name, o.type, CONVERT(VARCHAR(19), o.modify_date, 126) FROM sys.objects o \
                       JOIN sys.schemas s ON s.schema_id = o.schema_id \
                      WHERE s.name = @P1 AND o.type IN ({ROUTINE_TYPES}) AND o.is_ms_shipped = 0 ORDER BY o.name"
                ),
                &[&schema],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        let mut routines: Vec<(RoutineMeta, String)> = rows
            .iter()
            .filter_map(|r| {
                let ty = r.get::<&str, _>(1)?.trim().to_string();
                Some((
                    RoutineMeta {
                        schema: schema.to_string(),
                        name: r.get::<&str, _>(0)?.to_string(),
                        is_function: is_function_type(&ty),
                        valid: true,
                        params: Some(Vec::new()),
                        last_ddl: r.get::<&str, _>(2).map(|s| s.to_string()),
                    },
                    ty,
                ))
            })
            .collect();

        // 파라미터는 한 번에 읽는다. parameter_id 0 은 스칼라 함수의 반환값
        let params = self
            .client
            .query(
                format!(
                    "SELECT o.name, p.name, CAST(p.parameter_id AS INT), ty.name, CAST(p.max_length AS INT), CAST(p.precision AS INT), \
                            CAST(p.scale AS INT), CAST(p.is_output AS INT), CAST(p.has_default_value AS INT) \
                       FROM sys.parameters p \
                       JOIN sys.objects o ON o.object_id = p.object_id \
                       JOIN sys.schemas s ON s.schema_id = o.schema_id \
                       JOIN sys.types ty ON ty.user_type_id = p.user_type_id \
                      WHERE s.name = @P1 AND o.type IN ({ROUTINE_TYPES}) AND o.is_ms_shipped = 0 \
                      ORDER BY o.name, p.parameter_id"
                ),
                &[&schema],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        for r in &params {
            let (Some(object), Some(id), Some(ty)) = (r.get::<&str, _>(0), r.get::<i32, _>(2), r.get::<&str, _>(3)) else { continue };
            let data_type = describe_mssql_type(ty, r.get::<i32, _>(4).unwrap_or(0), r.get::<i32, _>(5).unwrap_or(0), r.get::<i32, _>(6).unwrap_or(0));
            let Some((meta, _)) = routines.iter_mut().find(|(m, _)| m.name == object) else { continue };
            meta.params.get_or_insert_with(Vec::new).push(RoutineParam {
                name: if id == 0 { String::new() } else { r.get::<&str, _>(1).unwrap_or_default().to_string() },
                data_type,
                mode: if id == 0 {
                    "RETURN".to_string()
                } else if r.get::<i32, _>(7).unwrap_or(0) != 0 {
                    // OUTPUT 파라미터는 값을 넘겨받기도 한다
                    "IN/OUT".to_string()
                } else {
                    "IN".to_string()
                },
                has_default: r.get::<i32, _>(8).unwrap_or(0) != 0,
            });
        }
        // 테이블 함수의 반환값
        for (meta, ty) in &mut routines {
            if matches!(ty.as_str(), "IF" | "TF" | "FT") {
                meta.params.get_or_insert_with(Vec::new).insert(
                    0,
                    RoutineParam { name: String::new(), data_type: "TABLE".into(), mode: "RETURN".into(), has_default: false },
                );
            }
        }
        Ok(routines.into_iter().map(|(m, _)| m).collect())
    }

    /// 저장된 정의(OBJECT_DEFINITION)를 `CREATE OR ALTER ...` 로 돌려준다. 암호화되었거나 권한이 없으면 오류.
    async fn get_routine_source(&mut self, schema: &str, name: &str, is_function: bool) -> Result<String, DbError> {
        let rows = self
            .client
            .query(
                "SELECT OBJECT_DEFINITION(o.object_id), o.type FROM sys.objects o \
                   JOIN sys.schemas s ON s.schema_id = o.schema_id \
                  WHERE s.name = @P1 AND o.name = @P2",
                &[&schema, &name],
            )
            .await
            .map_err(serr)?
            .into_first_result()
            .await
            .map_err(serr)?;
        let kind = if is_function { "FUNCTION" } else { "PROCEDURE" };
        let row = rows
            .iter()
            .find(|r| r.get::<&str, _>(1).is_some_and(|t| is_function_type(t) == is_function))
            .ok_or_else(|| DbError::SchemaError(format!("object not found: {kind} {schema}.{name}")))?;
        match row.get::<&str, _>(0).filter(|d| !d.trim().is_empty()) {
            Some(def) => Ok(to_create_or_alter(def)),
            None => Err(DbError::SchemaError(format!(
                "source of {kind} {schema}.{name} is not available (encrypted or no VIEW DEFINITION permission)"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_definition_becomes_create_or_alter() {
        assert_eq!(to_create_or_alter("CREATE PROCEDURE app.p AS SELECT 1;"), "CREATE OR ALTER PROCEDURE app.p AS SELECT 1;\nGO\n");
        // 앞쪽 주석/공백과 소문자 유지
        assert_eq!(
            to_create_or_alter("-- note\n/* c */\n  create   function f() returns int as begin return 1 end\n"),
            "-- note\n/* c */\n  CREATE OR ALTER   function f() returns int as begin return 1 end\nGO\n"
        );
        // 이미 CREATE OR ALTER
        assert_eq!(to_create_or_alter("CREATE OR ALTER PROC p AS SELECT 1"), "CREATE OR ALTER PROC p AS SELECT 1\nGO\n");
    }

    #[test]
    fn parses_url_with_options() {
        let t = parse_mssql_url("mssql://sa:P%40ss%21@db.example.com:14330/app?encrypt=false&trustServerCertificate=false").unwrap();
        assert_eq!((t.user.as_str(), t.password.as_str()), ("sa", "P@ss!"));
        assert_eq!((t.host.as_str(), t.port), ("db.example.com", 14330));
        assert_eq!(t.database.as_deref(), Some("app"));
        assert_eq!((t.encrypt, t.trust_cert, t.no_encryption), (Some(false), false, false));
    }

    #[test]
    fn parses_ssl_and_ntlm_options() {
        let t = parse_mssql_url("mssql://kim:pw@db:1433/app?encrypt=true&trustServerCertificate=false&auth=ntlm&domain=Corp%2ELocal").unwrap();
        assert_eq!((t.encrypt, t.trust_cert, t.auth), (Some(true), false, MssqlAuth::Ntlm));
        assert_eq!(t.domain.as_deref(), Some("Corp.Local"), "domain keeps its case");
        assert_eq!(ntlm_user(&t), "Corp.Local\\kim");
        // 사용자 이름에 도메인을 쓴 경우는 그대로
        let t = parse_mssql_url("mssql://CORP%5Ckim:pw@db?auth=ntlm&domain=OTHER").unwrap();
        assert_eq!(ntlm_user(&t), "CORP\\kim");
        // 기본: SQL Server 인증, 인증서 신뢰
        let t = parse_mssql_url("mssql://sa:pw@db").unwrap();
        assert_eq!((t.auth, t.domain.clone(), t.trust_cert, t.encrypt), (MssqlAuth::SqlServer, None, true, None));
        assert!(parse_mssql_config("mssql://kim:pw@db?auth=ntlm&domain=CORP").is_ok());
    }

    #[test]
    fn defaults_and_errors() {
        let t = parse_mssql_url("mssql://sa:pw@localhost").unwrap();
        assert_eq!((t.port, t.database.clone(), t.trust_cert), (1433, None, true));
        assert!(parse_mssql_url("mssql://localhost:1433/db").is_err()); // 사용자 없음
        assert!(parse_mssql_url("postgres://x").is_err());
        assert!(parse_mssql_url("mssql://sa:pw@localhost/db?encrypt=disable").unwrap().no_encryption);
    }

    #[test]
    fn numeric_conversion_keeps_precision() {
        assert!(matches!(numeric_value(12345, 0), DataValue::Int(12345)));
        assert!(matches!(numeric_value(-5, 2), DataValue::Float(f) if (f + 0.05).abs() < 1e-12));
        assert!(matches!(numeric_value(1250, 2), DataValue::Float(f) if (f - 12.5).abs() < 1e-12));
        assert!(matches!(numeric_value(1200, 2), DataValue::Float(f) if (f - 12.0).abs() < 1e-12));
        assert!(matches!(numeric_value(123456789012345678901234567890i128, 3), DataValue::Text(_)));
    }

    #[test]
    fn detects_statements_without_result_set() {
        assert!(is_counted_dml("UPDATE t SET a = 1"));
        assert!(is_counted_dml("  delete from t where id = 1"));
        assert!(!is_counted_dml("CREATE TABLE t (a int)"), "DDL goes as a batch");
        assert!(!is_counted_dml("SELECT 1"));
        assert!(!is_counted_dml("INSERT INTO t OUTPUT inserted.id VALUES (1)"));
        assert!(!is_counted_dml("EXEC sp_who"));
        assert!(!is_counted_dml("BEGIN TRAN"));
    }

    #[test]
    fn describes_types() {
        assert_eq!(describe_mssql_type("nvarchar", 100, 0, 0), "nvarchar(50)");
        assert_eq!(describe_mssql_type("nvarchar", -1, 0, 0), "nvarchar(max)");
        assert_eq!(describe_mssql_type("varchar", 20, 0, 0), "varchar(20)");
        assert_eq!(describe_mssql_type("decimal", 9, 10, 2), "decimal(10,2)");
        assert_eq!(describe_mssql_type("datetime2", 8, 27, 7), "datetime2");
        assert_eq!(describe_mssql_type("datetime2", 8, 23, 3), "datetime2(3)");
        assert_eq!(describe_mssql_type("int", 4, 10, 0), "int");
    }
}
