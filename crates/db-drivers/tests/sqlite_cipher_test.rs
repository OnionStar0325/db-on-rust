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
