//! 개발용 진단: PG_URLS(공백 구분 URL 목록)를 순서대로 시도한다.
#[tokio::main]
async fn main() {
    let urls = std::env::var("PG_URLS").expect("PG_URLS");
    for url in urls.split_whitespace() {
        match db_drivers::postgres::connect_client(url).await {
            Ok(client) => {
                let row = client.query_one("SELECT version()::text, current_database()::text, current_user::text", &[]).await.unwrap();
                println!("OK   connected");
                println!("     {} | db={} | user={}", row.get::<_, String>(0), row.get::<_, String>(1), row.get::<_, String>(2));
                return;
            }
            Err(e) => println!("FAIL {e}"),
        }
    }
}
