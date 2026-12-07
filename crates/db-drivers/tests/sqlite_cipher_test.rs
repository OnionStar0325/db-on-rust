//! 암호화 SQLite DB (SQLite3 Multiple Ciphers) 접속 테스트.
//! 테스트 DB 는 rusqlite 로 직접 만든다 (vendor/libsqlite3-sys 가 sqlite3mc 를 빌드하므로 PRAGMA key 로 암호화된다).

use db_core::{DataValue, DbDriver};
use db_drivers::sqlite::{parse_sqlite_url, SqliteCipher, SqliteTarget};
use db_drivers::SqliteDriver;
use rusqlite::Connection;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dbtool-cipher-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("test.db")
}

/// pragmas 를 적용한 뒤 키를 걸어 새 DB 를 만들고 행 두 개를 넣는다
fn create_encrypted(path: &PathBuf, pragmas: &[&str], key_pragma: &str) {
    let conn = Connection::open(path).unwrap();
    for p in pragmas {
        conn.query_row(p, [], |_| Ok(())).ok();
    }
    conn.query_row(key_pragma, [], |_| Ok(())).ok();
    conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t (name) VALUES ('가'), ('나');").unwrap();
}

fn url(path: &PathBuf, query: &str) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    if query.is_empty() { format!("sqlite://{p}") } else { format!("sqlite://{p}?{query}") }
}

async fn count_rows(url: &str) -> Result<i64, String> {
    let mut conn = SqliteDriver.connect(url).await.map_err(|e| e.to_string())?;
    let r = conn
        .execute_query("SELECT count(*) FROM t", &[], CancellationToken::new())
        .await
        .map_err(|e| e.to_string())?;
    match &r.rows[0].values[0] {
        DataValue::Int(n) => Ok(*n),
        v => Err(format!("unexpected value {v:?}")),
    }
}

fn header_is_plain(path: &PathBuf) -> bool {
    std::fs::read(path).unwrap().starts_with(b"SQLite format 3\0")
}

#[test]
fn engine_is_sqlite3mc() {
    let conn = Connection::open_in_memory().unwrap();
    let v: String = conn.query_row("SELECT sqlite3mc_version()", [], |r| r.get(0)).unwrap();
    assert!(v.contains("SQLite3 Multiple Ciphers"), "{v}");
}

#[test]
fn parses_cipher_urls() {
    assert_eq!(parse_sqlite_url("sqlite://C:/data/a.db").unwrap(), SqliteTarget { path: "C:/data/a.db".into(), cipher: None });
    // 물음표가 있어도 cipher= 가 없으면 경로 그대로 (예전 동작)
    assert_eq!(parse_sqlite_url("sqlite:///tmp/a?b.db").unwrap().path, "/tmp/a?b.db");
    let t = parse_sqlite_url("sqlite://C:/data/a.db?cipher=SQLCipher&legacy=3&kdf_iter=64000&key=p%40ss%20w%27d").unwrap();
    assert_eq!(t.path, "C:/data/a.db");
    assert_eq!(
        t.cipher,
        Some(SqliteCipher {
            name: "sqlcipher".into(),
            params: vec![("legacy".into(), "3".into()), ("kdf_iter".into(), "64000".into())],
            key: Some("p@ss w'd".into()),
        })
    );
    assert!(parse_sqlite_url("sqlite://a.db?cipher=des").is_err());
    // 매개변수 값으로 SQL 을 끼워 넣을 수 없다
    assert!(parse_sqlite_url("sqlite://a.db?cipher=chacha20&legacy=1;DROP%20TABLE%20t").is_err());
    assert!(parse_sqlite_url("sqlite://a.db?cipher=chacha20&bad%20name=1").is_err());
}

#[tokio::test]
async fn plain_database_is_unchanged() {
    let path = temp_db("plain");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t (name) VALUES ('a');").unwrap();
    drop(conn);
    assert!(header_is_plain(&path), "a database without a key must stay a plain SQLite file");
    assert_eq!(count_rows(&url(&path, "")).await.unwrap(), 1);
}

#[tokio::test]
async fn opens_default_chacha20_database() {
    let path = temp_db("chacha");
    create_encrypted(&path, &[], "PRAGMA key = 'secret'");
    assert!(!header_is_plain(&path), "the file must be encrypted");
    assert_eq!(count_rows(&url(&path, "cipher=chacha20&key=secret")).await.unwrap(), 2);
    // 키 없이 일반 SQLite 로 열면 읽을 수 없다
    assert!(count_rows(&url(&path, "")).await.is_err());
}

#[tokio::test]
async fn opens_sqlcipher_v3_database_with_legacy_params() {
    let path = temp_db("sqlcipher3");
    create_encrypted(&path, &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 3"], "PRAGMA key = 'p@ss w''d'");
    assert_eq!(count_rows(&url(&path, "cipher=sqlcipher&legacy=3&key=p%40ss%20w%27d")).await.unwrap(), 2);
    // legacy 설정 없이 열면 (SQLCipher 4 기본값) 맞지 않는다
    let err = count_rows(&url(&path, "cipher=sqlcipher&key=p%40ss%20w%27d")).await.unwrap_err();
    assert!(err.contains("wrong key or cipher settings"), "{err}");
}

#[tokio::test]
async fn opens_aes256_database_with_hex_key() {
    let path = temp_db("hexkey");
    let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    create_encrypted(&path, &["PRAGMA cipher = 'aes256cbc'"], &format!("PRAGMA hexkey = '{hex}'"));
    assert_eq!(count_rows(&url(&path, &format!("cipher=aes256cbc&key=x%27{hex}%27"))).await.unwrap(), 2);
}

#[tokio::test]
async fn reports_wrong_or_missing_key_and_missing_file() {
    let path = temp_db("errors");
    create_encrypted(&path, &[], "PRAGMA key = 'secret'");
    let err = count_rows(&url(&path, "cipher=chacha20&key=nope")).await.unwrap_err();
    assert!(err.contains("wrong key or cipher settings"), "{err}");
    let err = count_rows(&url(&path, "cipher=chacha20")).await.unwrap_err();
    assert!(err.contains("key for this SQLite database is missing"), "{err}");
    let missing = path.with_file_name("none.db");
    let err = count_rows(&url(&missing, "cipher=chacha20&key=secret")).await.unwrap_err();
    assert!(err.contains("file not found"), "{err}");
    assert!(!missing.exists(), "an encrypted connection must not create a new file");
}

#[tokio::test]
async fn schema_provider_opens_encrypted_database() {
    let path = temp_db("schema");
    create_encrypted(&path, &[], "PRAGMA key = 'secret'");
    let mut sp = SqliteDriver.schema_provider(&url(&path, "cipher=chacha20&key=secret")).await.unwrap();
    let tables = sp.get_tables("main").await.unwrap();
    assert!(tables.iter().any(|t| t.name == "t"), "{tables:?}");
}

// ---------------------------------------------------------------- 암호 방식별 매트릭스
// 암호 방식·매개변수·키 형식마다 여러 자료형(정수·실수·한글/이모지 문자열·BLOB·NULL·긴 문자열)이 든 DB 를 만들고
// 드라이버로 열어 만든 쪽과 같은 값을 읽는지 비교한다

/// 퍼센트 인코딩 (URL 쿼리 값)
fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// 만든 쪽과 읽는 쪽이 같은 엔진 계산으로 비교할 요약 값 (행 수, 합계, 길이, BLOB, 스키마)
const DIGEST_SQL: &str = "SELECT count(*) || '|' || sum(i) || '|' || printf('%.6f', total(r)) || '|' || sum(length(t)) || '|' || \
     sum(length(b)) || '|' || hex(min(b)) || '|' || hex(max(b)) || '|' || sum(t IS NULL) || '|' || max(length(t)) || '|' || \
     (SELECT count(*) FROM v_data) || '|' || (SELECT group_concat(name, ',') FROM (SELECT name FROM sqlite_master ORDER BY name)) FROM data";

/// 표본 행 (한글·이모지·따옴표가 든 문자열)
const SAMPLE_SQL: &str = "SELECT t FROM data WHERE id = 3";

fn fill_data(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE data (id INTEGER PRIMARY KEY, i INTEGER, r REAL, t TEXT, b BLOB);
         CREATE INDEX data_i ON data (i);
         CREATE VIEW v_data AS SELECT id, t FROM data WHERE i % 2 = 0;
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 400)
         INSERT INTO data (id, i, r, t, b)
         SELECT x,
                x * 2654435761 % 1000003 - 500000,
                x * 3.14159 / 7,
                CASE WHEN x % 7 = 0 THEN NULL
                     WHEN x = 3 THEN '한글 키 🔑 ''따옴표'' \"큰따옴표\" ' || x
                     WHEN x = 10 THEN replace(hex(zeroblob(3000)), '0', '가')
                     ELSE 'row-' || x || '-값' END,
                CASE WHEN x % 5 = 0 THEN NULL ELSE CAST(printf('%08x%08x', x * 40503, x * 2654435761 % 4294967296) AS BLOB) END
         FROM n;
         CREATE TABLE other (k TEXT PRIMARY KEY, v BLOB);
         INSERT INTO other VALUES ('a', zeroblob(20000)), ('b', x'00ff00ff');",
    )
    .unwrap();
}

struct Case {
    name: &'static str,
    /// 만들 때 키보다 먼저 실행할 PRAGMA (cipher, 매개변수)
    create: &'static [&'static str],
    /// 만들 때 키 PRAGMA
    key_pragma: String,
    /// 열 때 URL 쿼리 (key 제외)
    query: &'static str,
    /// URL 의 key 값 (디코딩한 값)
    key: String,
    /// 파일 앞부분이 평문 SQLite 헤더로 남는지 (plaintext_header_size)
    plain_header: bool,
}

fn case(name: &'static str, create: &'static [&'static str], query: &'static str, passphrase: &str) -> Case {
    Case { name, create, key_pragma: format!("PRAGMA key = '{}'", passphrase.replace('\'', "''")), query, key: passphrase.to_string(), plain_header: false }
}

fn hex_case(name: &'static str, create: &'static [&'static str], query: &'static str, hex: &str) -> Case {
    Case { name, create, key_pragma: format!("PRAGMA hexkey = '{hex}'"), query, key: format!("x'{hex}'"), plain_header: false }
}

fn cipher_cases() -> Vec<Case> {
    let hex32 = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    let long_pass: String = "긴암호Long-passphrase!".repeat(12);
    let mut v = vec![
        case("chacha20-default", &["PRAGMA cipher = 'chacha20'"], "cipher=chacha20", "secret"),
        case("chacha20-sqleet-legacy", &["PRAGMA cipher = 'chacha20'", "PRAGMA legacy = 1"], "cipher=chacha20&legacy=1", "secret"),
        case("chacha20-kdf-iter", &["PRAGMA cipher = 'chacha20'", "PRAGMA kdf_iter = 1000"], "cipher=chacha20&kdf_iter=1000", "secret"),
        hex_case("chacha20-hexkey", &["PRAGMA cipher = 'chacha20'"], "cipher=chacha20", hex32),
        case("chacha20-unicode-key", &["PRAGMA cipher = 'chacha20'"], "cipher=chacha20", "한글 키 🔑 'q' \"d\" &=?%+"),
        case("chacha20-long-key", &["PRAGMA cipher = 'chacha20'"], "cipher=chacha20", &long_pass),
        case("sqlcipher-v4-default", &["PRAGMA cipher = 'sqlcipher'"], "cipher=sqlcipher", "secret"),
        case("sqlcipher-legacy-4", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 4"], "cipher=sqlcipher&legacy=4", "secret"),
        case("sqlcipher-legacy-3", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 3"], "cipher=sqlcipher&legacy=3", "secret"),
        case("sqlcipher-legacy-2", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 2"], "cipher=sqlcipher&legacy=2", "secret"),
        case("sqlcipher-legacy-1", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 1"], "cipher=sqlcipher&legacy=1", "secret"),
        case(
            "sqlcipher-legacy-4-page-8192",
            &["PRAGMA cipher = 'sqlcipher'", "PRAGMA legacy = 4", "PRAGMA legacy_page_size = 8192"],
            "cipher=sqlcipher&legacy=4&legacy_page_size=8192",
            "secret",
        ),
        case("sqlcipher-kdf-iter", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA kdf_iter = 10000"], "cipher=sqlcipher&kdf_iter=10000", "secret"),
        hex_case("sqlcipher-hexkey", &["PRAGMA cipher = 'sqlcipher'"], "cipher=sqlcipher", hex32),
        case("aes128cbc-default", &["PRAGMA cipher = 'aes128cbc'"], "cipher=aes128cbc", "secret"),
        case("aes128cbc-legacy", &["PRAGMA cipher = 'aes128cbc'", "PRAGMA legacy = 1"], "cipher=aes128cbc&legacy=1", "secret"),
        case("aes256cbc-default", &["PRAGMA cipher = 'aes256cbc'"], "cipher=aes256cbc", "secret"),
        case("aes256cbc-kdf-iter", &["PRAGMA cipher = 'aes256cbc'", "PRAGMA kdf_iter = 1000"], "cipher=aes256cbc&kdf_iter=1000", "secret"),
        case("aes256cbc-legacy", &["PRAGMA cipher = 'aes256cbc'", "PRAGMA legacy = 1"], "cipher=aes256cbc&legacy=1", "secret"),
        case("rc4", &["PRAGMA cipher = 'rc4'"], "cipher=rc4", "secret"),
        case("ascon128-default", &["PRAGMA cipher = 'ascon128'"], "cipher=ascon128", "secret"),
        case("ascon128-kdf-iter", &["PRAGMA cipher = 'ascon128'", "PRAGMA kdf_iter = 2000"], "cipher=ascon128&kdf_iter=2000", "secret"),
        case("aegis-default", &["PRAGMA cipher = 'aegis'"], "cipher=aegis", "secret"),
        case("aegis-128l", &["PRAGMA cipher = 'aegis'", "PRAGMA algorithm = 'aegis-128l'"], "cipher=aegis&algorithm=aegis-128l", "secret"),
        case("aegis-128x2", &["PRAGMA cipher = 'aegis'", "PRAGMA algorithm = 'aegis-128x2'"], "cipher=aegis&algorithm=aegis-128x2", "secret"),
        case("aegis-128x4", &["PRAGMA cipher = 'aegis'", "PRAGMA algorithm = 'aegis-128x4'"], "cipher=aegis&algorithm=aegis-128x4", "secret"),
        case("aegis-256x2", &["PRAGMA cipher = 'aegis'", "PRAGMA algorithm = 'aegis-256x2'"], "cipher=aegis&algorithm=aegis-256x2", "secret"),
        case("aegis-256x4", &["PRAGMA cipher = 'aegis'", "PRAGMA algorithm = 'aegis-256x4'"], "cipher=aegis&algorithm=aegis-256x4", "secret"),
    ];
    for (name, create, query) in [
        ("chacha20-plaintext-header", &["PRAGMA cipher = 'chacha20'", "PRAGMA plaintext_header_size = 32"][..], "cipher=chacha20&plaintext_header_size=32"),
        ("sqlcipher-plaintext-header", &["PRAGMA cipher = 'sqlcipher'", "PRAGMA plaintext_header_size = 32"][..], "cipher=sqlcipher&plaintext_header_size=32"),
    ] {
        let mut c = case(name, create, query, "secret");
        c.plain_header = true;
        v.push(c);
    }
    v
}

#[tokio::test]
async fn cipher_matrix_reads_back_all_values() {
    let mut failures = Vec::new();
    for c in cipher_cases() {
        let path = temp_db(c.name);
        // 만들기: 암호 설정 → 키 → 데이터, 그리고 기대값 계산
        // 평문 헤더(plaintext_header_size)를 쓰면 솔트가 파일에 없으므로 cipher_salt 로 따로 넘겨야 한다
        let (digest, sample, salt) = {
            let conn = Connection::open(&path).unwrap();
            for p in c.create {
                conn.query_row(p, [], |_| Ok(())).ok();
            }
            conn.query_row(&c.key_pragma, [], |_| Ok(())).ok();
            fill_data(&conn);
            let d: String = conn.query_row(DIGEST_SQL, [], |r| r.get(0)).unwrap();
            let s: String = conn.query_row(SAMPLE_SQL, [], |r| r.get(0)).unwrap();
            let salt: String = if c.plain_header { conn.query_row("PRAGMA cipher_salt", [], |r| r.get(0)).unwrap() } else { String::new() };
            (d, s, salt)
        };
        let query = if salt.is_empty() { c.query.to_string() } else { format!("{}&cipher_salt={salt}", c.query) };
        let header_plain = header_is_plain(&path);
        if header_plain != c.plain_header {
            failures.push(format!("{}: plaintext header {header_plain}, expected {}", c.name, c.plain_header));
            continue;
        }
        // 읽기: 앱과 같은 드라이버 경로
        let u = url(&path, &format!("{query}&key={}", pct(&c.key)));
        let read = async {
            let mut conn = SqliteDriver.connect(&u).await.map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for sql in [DIGEST_SQL, SAMPLE_SQL] {
                let r = conn.execute_query(sql, &[], CancellationToken::new()).await.map_err(|e| e.to_string())?;
                match &r.rows[0].values[0] {
                    DataValue::Text(s) => out.push(s.clone()),
                    v => return Err(format!("unexpected {v:?}")),
                }
            }
            Ok::<(String, String), String>((out[0].clone(), out[1].clone()))
        };
        match read.await {
            Ok((d, s)) if d == digest && s == sample => {}
            Ok((d, s)) => failures.push(format!("{}: values differ\n  want {digest} / {sample}\n  got  {d} / {s}", c.name)),
            Err(e) => failures.push(format!("{}: {e}", c.name)),
        }
        // 틀린 키로는 열리지 않아야 한다
        let wrong = url(&path, &format!("{query}&key=wrong-key"));
        if count_rows_any(&wrong).await.is_ok() {
            failures.push(format!("{}: opened with a wrong key", c.name));
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
    assert!(failures.is_empty(), "{} case(s) failed:\n{}", failures.len(), failures.join("\n"));
}

async fn count_rows_any(url: &str) -> Result<(), String> {
    let mut conn = SqliteDriver.connect(url).await.map_err(|e| e.to_string())?;
    conn.execute_query("SELECT count(*) FROM data", &[], CancellationToken::new()).await.map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------- 실제 SQLCipher 로 만든 파일 (호환성)
// tests/fixtures/sqlcipher: SQLCipher 4.12 가 만든 파일 (기본, 원시 키, 한글 키, 3/2/1 호환, kdf_iter, 8192 페이지, 평문 헤더)

#[tokio::test]
async fn reads_files_created_by_sqlcipher() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sqlcipher");
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
    let digest_sql = std::fs::read_to_string(dir.join("digest.sql")).unwrap();
    assert_eq!(digest_sql.trim(), DIGEST_SQL.split_whitespace().collect::<Vec<_>>().join(" "), "digest.sql must match DIGEST_SQL");
    let mut failures = Vec::new();
    let cases = manifest.as_array().unwrap();
    assert!(cases.len() >= 9);
    for c in cases {
        let file = c["file"].as_str().unwrap();
        // 원본 고정 파일은 건드리지 않게 임시 폴더에 복사해서 연다
        let path = temp_db(file.trim_end_matches(".db"));
        std::fs::copy(dir.join(file), &path).unwrap();
        let u = url(&path, &format!("{}&key={}", c["query"].as_str().unwrap(), pct(c["key"].as_str().unwrap())));
        let read = async {
            let mut conn = SqliteDriver.connect(&u).await.map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for sql in [DIGEST_SQL, SAMPLE_SQL] {
                let r = conn.execute_query(sql, &[], CancellationToken::new()).await.map_err(|e| e.to_string())?;
                match &r.rows[0].values[0] {
                    DataValue::Text(s) => out.push(s.clone()),
                    v => return Err(format!("unexpected {v:?}")),
                }
            }
            Ok::<Vec<String>, String>(out)
        };
        match read.await {
            Ok(v) if v[0] == c["digest"].as_str().unwrap() && v[1] == c["sample"].as_str().unwrap() => {}
            Ok(v) => failures.push(format!("{file}: values differ\n  want {} / {}\n  got  {} / {}", c["digest"], c["sample"], v[0], v[1])),
            Err(e) => failures.push(format!("{file}: {e}")),
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
    assert!(failures.is_empty(), "{} file(s) failed:\n{}", failures.len(), failures.join("\n"));
}
