//! 개발용 진단: 환경변수로 받은 접속 정보로 서비스명을 순서대로 시도한다.
//! ORA_HOST(host:port), ORA_USER, ORA_PASS, ORA_SERVICES(쉼표 구분)
fn main() {
    let host = std::env::var("ORA_HOST").expect("ORA_HOST");
    let user = std::env::var("ORA_USER").expect("ORA_USER");
    let pass = std::env::var("ORA_PASS").expect("ORA_PASS");
    let services = std::env::var("ORA_SERVICES").unwrap_or_else(|_| "FREEPDB1,XEPDB1,XE,ORCLPDB1,ORCL,FREE".into());

    for svc in services.split(',') {
        let cs = format!("//{host}/{svc}");
        match oracle::Connection::connect(&user, &pass, &cs) {
            Ok(conn) => {
                println!("OK   {cs}");
                if let Ok((v,)) = conn.query_row_as::<(String,)>("SELECT banner FROM v$version WHERE ROWNUM = 1", &[]) {
                    println!("     {v}");
                }
                if let Ok((u, c)) = conn.query_row_as::<(String, String)>("SELECT USER, SYS_CONTEXT('USERENV','CON_NAME') FROM dual", &[]) {
                    println!("     user={u} container={c}");
                }
                return;
            }
            Err(e) => println!("FAIL {cs}: {e}"),
        }
    }
}
