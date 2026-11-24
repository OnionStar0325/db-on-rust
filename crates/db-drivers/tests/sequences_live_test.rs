//! 시퀀스 조회(get_sequences) 실서버 통합 테스트. 고유한 이름의 시퀀스를 만들고, 읽고, 지운다.
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mssql, DB_TEST_URL=...   (live_db_test 와 같음. MySQL 은 시퀀스가 없어 건너뜀)
//!   ORACLE_TEST_URL=oracle://...  (--features oracle)
//! 실행: cargo test -p db-drivers --test sequences_live_test -- --nocapture --test-threads=1

use db_core::{DatabaseKind, DbConnection};
use db_drivers::DriverFactory;
use tokio_util::sync::CancellationToken;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

async fn exec(conn: &mut Box<dyn DbConnection>, sql: &str) {
    conn.execute_statement(sql, &[], CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
}

/// (스키마, 만들기 SQL, 바꾸기 SQL, 다음 값 SQL, 지우기 SQL)
fn dialect(kind: DatabaseKind, name: &str, user: &str) -> (String, String, String, String, String) {
    match kind {
        DatabaseKind::Postgres => (
            "public".into(),
            format!("CREATE SEQUENCE {name} START WITH 5 INCREMENT BY 2 MINVALUE 1 MAXVALUE 1000 CACHE 1"),
            format!("ALTER SEQUENCE {name} INCREMENT BY 3 CYCLE"),
            format!("SELECT nextval('{name}')"),
            format!("DROP SEQUENCE {name}"),
        ),
        DatabaseKind::Mssql => (
            "dbo".into(),
            format!("CREATE SEQUENCE dbo.{name} AS BIGINT START WITH 5 INCREMENT BY 2 MINVALUE 1 MAXVALUE 1000 NO CACHE"),
            format!("ALTER SEQUENCE dbo.{name} INCREMENT BY 3 CYCLE"),
            format!("SELECT NEXT VALUE FOR dbo.{name}"),
            format!("DROP SEQUENCE dbo.{name}"),
        ),
        DatabaseKind::Oracle => (
            user.to_uppercase(),
            format!("CREATE SEQUENCE {name} START WITH 5 INCREMENT BY 2 MINVALUE 1 MAXVALUE 1000 NOCACHE"),
            format!("ALTER SEQUENCE {name} INCREMENT BY 3 CYCLE"),
            format!("SELECT {name}.NEXTVAL FROM dual"),
            format!("DROP SEQUENCE {name}"),
        ),
        other => panic!("no sequences on {other:?}"),
    }
}

async fn run(kind: DatabaseKind, url: &str, user: &str) {
    let factory = DriverFactory::new();
    let driver = factory.get_driver(kind).unwrap();
    let name = format!("seq_live_{}", std::process::id());
    let (schema, create, alter, next, drop) = dialect(kind, &name, user);
    let mut conn = driver.connect(url).await.unwrap();
    exec(&mut conn, &create).await;
    conn.execute_query(&next, &[], CancellationToken::new()).await.unwrap();
    exec(&mut conn, &alter).await;

    let mut provider = driver.schema_provider(url).await.unwrap();
    let found = provider.get_sequences(&schema).await;
    exec(&mut conn, &drop).await;
    let list = found.unwrap_or_else(|e| panic!("{kind:?}: get_sequences -> {e}"));
    let s = list.iter().find(|s| s.name.eq_ignore_ascii_case(&name)).unwrap_or_else(|| panic!("{kind:?}: {name} not in {list:?}"));
    println!("{kind:?}: {s:?}");
    assert_eq!(s.schema, schema);
    assert_eq!(s.increment_by, "3", "{kind:?}: ALTER SEQUENCE applied");
    assert!(s.cycle, "{kind:?}: CYCLE");
    assert_eq!(s.min_value.as_deref(), Some("1"));
    assert_eq!(s.max_value.as_deref(), Some("1000"));
    assert!(s.last_value.is_some(), "{kind:?}: last value after NEXTVAL");
    assert_eq!(s.cache_size.as_deref(), Some(if kind == DatabaseKind::Postgres { "1" } else { "0" }));
}

#[tokio::test]
async fn sequences_live() {
    let (Some(kind), Some(url)) = (env("DB_TEST_KIND"), env("DB_TEST_URL")) else {
        eprintln!("DB_TEST_KIND / DB_TEST_URL not set: skipped");
        return;
    };
    let kind = match kind.as_str() {
        "postgres" => DatabaseKind::Postgres,
        "mssql" => DatabaseKind::Mssql,
        other => {
            eprintln!("{other}: no sequences, skipped");
            return;
        }
    };
    run(kind, &url, "").await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
async fn sequences_live_oracle() {
    let Some(url) = env("ORACLE_TEST_URL") else {
        eprintln!("ORACLE_TEST_URL not set: skipped");
        return;
    };
    let user = db_drivers::oracle::parse_oracle_url(&url).unwrap().user;
    run(DatabaseKind::Oracle, &url, &user).await;
}
