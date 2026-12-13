//! SQL 문장들을 순서대로 실행하는 도구 (테스트 준비용: DB/계정 생성 등).
//! 접속 정보는 환경변수로만 받는다.
//!   ADMIN_KIND=mssql | postgres | mysql | sqlite | oracle (oracle 은 --features oracle)
//!   ADMIN_URL=mssql://sa:password@host:1433/master   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo run -p db-drivers --example sql_admin -- "CREATE DATABASE x" "SELECT 1"
//! 결과 집합이 있는 문장은 행을 출력한다.

use db_core::{DatabaseKind, DbConnection};
use db_drivers::DriverFactory;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let kind = match std::env::var("ADMIN_KIND").expect("ADMIN_KIND is not set").as_str() {
        "mssql" => DatabaseKind::Mssql,
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        "sqlite" => DatabaseKind::Sqlite,
        #[cfg(feature = "oracle")]
        "oracle" => DatabaseKind::Oracle,
        other => panic!("unsupported ADMIN_KIND {other}"),
    };
    let url = std::env::var("ADMIN_URL").expect("ADMIN_URL is not set");
    let mut conn: Box<dyn DbConnection> = DriverFactory::new().get_driver(kind).unwrap().connect(&url).await.expect("connect");
    for sql in std::env::args().skip(1) {
        match conn.execute_query(&sql, &[], CancellationToken::new()).await {
            Ok(r) if !r.columns.is_empty() => {
                println!("> {sql}");
                println!("  {}", r.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" | "));
                for row in &r.rows {
                    println!("  {:?}", row.values);
                }
            }
            Ok(r) => println!("> {sql}\n  ok ({} row(s))", r.affected_rows),
            Err(e) => {
                eprintln!("> {sql}\n  ERROR: {e}");
                std::process::exit(1);
            }
        }
    }
}
