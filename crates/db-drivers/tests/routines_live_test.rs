//! PostgreSQL / MySQL 실서버: 프로시저/함수 목록, 파라미터, 변경 감지 값, 정의 (MSSQL 은 live_db_test.rs 의 mssql_routines).
//!
//! 접속 정보는 저장소에 두지 않고 환경변수로만 받는다. 없으면 건너뛴다.
//!   DB_TEST_KIND=postgres | mysql
//!   DB_TEST_URL=postgres://user:password@host:5432/db   (비밀번호는 퍼센트 인코딩)
//! 실행: cargo test -p db-drivers --test routines_live_test -- --nocapture

use db_core::{DataValue, DatabaseKind, DbConnection, RoutineMeta};
use db_drivers::DriverFactory;
use tokio_util::sync::CancellationToken;

fn tok() -> CancellationToken {
    CancellationToken::new()
}

fn env() -> Option<(DatabaseKind, String)> {
    let kind = match std::env::var("DB_TEST_KIND").ok()?.as_str() {
        "postgres" => DatabaseKind::Postgres,
        "mysql" => DatabaseKind::Mysql,
        _ => return None,
    };
    Some((kind, std::env::var("DB_TEST_URL").ok().filter(|s| !s.is_empty())?))
}

async fn exec(conn: &mut Box<dyn DbConnection>, sql: &str) {
    conn.execute_statement(sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
}

async fn int(conn: &mut Box<dyn DbConnection>, sql: &str) -> i64 {
    let r = conn.execute_query(sql, &[], tok()).await.unwrap_or_else(|e| panic!("{sql}\n  -> {e}"));
    match &r.rows[0].values[0] {
        DataValue::Int(n) => *n,
        DataValue::Float(f) => *f as i64,
        DataValue::Text(s) => s.parse().unwrap(),
        v => panic!("{v:?}"),
    }
}

fn sig(rs: &[RoutineMeta], name: &str) -> Vec<String> {
    let r = rs.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name} not listed"));
    r.params
        .as_ref()
        .unwrap()
        .iter()
        .map(|p| format!("{}:{}:{}{}", p.mode, p.name, p.data_type, if p.has_default { "=" } else { "" }))
        .collect()
}

fn ddl(rs: &[RoutineMeta], name: &str) -> Option<String> {
    rs.iter().find(|r| r.name == name).and_then(|r| r.last_ddl.clone())
}

/// 스크립트를 클라이언트처럼 나눠 실행한다: `DELIMITER` 줄을 따르고, PostgreSQL 은 `;` 로 끝나는 문장 단위.
/// (프론트엔드 splitStatements 와 같은 규칙을 이 테스트에 필요한 만큼만 흉내 낸다)
async fn run_script(conn: &mut Box<dyn DbConnection>, kind: DatabaseKind, script: &str) {
    if kind == DatabaseKind::Postgres {
        // pg_get_functiondef 의 각 정의는 `$function$` 로 끝나고 바로 뒤에 `;`
        for stmt in script.split("$function$;").map(str::trim).filter(|s| !s.is_empty()) {
            exec(conn, &format!("{stmt}$function$")).await;
        }
        return;
    }
    let mut delim = ";".to_string();
    let mut buf = String::new();
    for line in script.lines() {
        if let Some(d) = line.trim().strip_prefix("DELIMITER ") {
            delim = d.trim().to_string();
            continue;
        }
        buf.push_str(line);
        buf.push('\n');
        let t = buf.trim_end();
        if let Some(stmt) = t.strip_suffix(delim.as_str()) {
            exec(conn, stmt).await;
            buf.clear();
        }
    }
    assert!(buf.trim().is_empty(), "left over: {buf}");
}

#[tokio::test]
async fn routines() {
    let Some((kind, url)) = env() else {
        eprintln!("DB_TEST_KIND/DB_TEST_URL not set; skipping");
        return;
    };
    let drv = DriverFactory::new().get_driver(kind).unwrap();
    let mut conn = drv.connect(&url).await.unwrap();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let pg = kind == DatabaseKind::Postgres;
    // PostgreSQL 은 새 스키마, MySQL 은 접속한 데이터베이스 안에 만든다 (CREATE DATABASE 권한이 없어도 되게)
    let s = if pg {
        format!("rt_{}", nanos % 1_000_000_000)
    } else {
        let r = conn.execute_query("SELECT DATABASE()", &[], tok()).await.unwrap();
        match &r.rows[0].values[0] {
            DataValue::Text(db) => db.clone(),
            v => panic!("no current database: {v:?}"),
        }
    };

    if pg {
        exec(&mut conn, &format!("CREATE SCHEMA {s}")).await;
        exec(&mut conn, &format!("CREATE FUNCTION {s}.f_add(a integer, b numeric DEFAULT 1, OUT total numeric, INOUT note text DEFAULT 'x') LANGUAGE plpgsql AS $$ BEGIN total := a + b; END $$")).await;
        exec(&mut conn, &format!("CREATE FUNCTION {s}.f_twice(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT x * 2; $$")).await;
        exec(&mut conn, &format!("CREATE FUNCTION {s}.f_twice(x text) RETURNS text LANGUAGE sql AS $$ SELECT x || x; $$")).await;
        exec(&mut conn, &format!("CREATE FUNCTION {s}.f_rows(n integer) RETURNS TABLE(id integer, label text) LANGUAGE sql AS $$ SELECT g, 'r' || g FROM generate_series(1, n) g; $$")).await;
        exec(&mut conn, &format!("CREATE PROCEDURE {s}.p_log(msg text, VARIADIC tags text[]) LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE '%', msg; END $$")).await;
    } else {
        exec(&mut conn, &format!("DROP PROCEDURE IF EXISTS {s}.p_sum")).await;
        exec(&mut conn, &format!("DROP FUNCTION IF EXISTS {s}.f_twice")).await;
        exec(&mut conn, &format!("CREATE PROCEDURE {s}.p_sum(IN a INT, IN b DECIMAL(10,2), OUT total DECIMAL(12,2), INOUT note VARCHAR(20))\nBEGIN\n  SET total = a + b;\n  SET note = CONCAT(note, '!');\nEND")).await;
        exec(&mut conn, &format!("CREATE FUNCTION {s}.f_twice(x INT) RETURNS INT DETERMINISTIC\nBEGIN\n  DECLARE y INT;\n  SET y = x * 2;\n  RETURN y;\nEND")).await;
    }

    let mut sp = drv.schema_provider(&url).await.unwrap();
    let mut rs = sp.get_routines(&s).await.unwrap();
    if !pg {
        rs.retain(|r| r.name == "f_twice" || r.name == "p_sum"); // 같은 데이터베이스의 다른 루틴은 보지 않는다
    }
    let names: Vec<(&str, bool)> = rs.iter().map(|r| (r.name.as_str(), r.is_function)).collect();
    println!("routines: {:?}", rs.iter().map(|r| (&r.name, sig(&rs, &r.name), &r.last_ddl)).collect::<Vec<_>>());

    if pg {
        assert_eq!(names, vec![("f_add", true), ("f_rows", true), ("f_twice", true), ("p_log", false)]);
        assert_eq!(sig(&rs, "f_add"), vec!["RETURN::record", "IN:a:integer", "IN:b:numeric=", "OUT:total:numeric", "IN/OUT:note:text="]);
        assert_eq!(sig(&rs, "f_rows"), vec!["RETURN::TABLE(id integer, label text)", "IN:n:integer"]);
        assert_eq!(sig(&rs, "f_twice"), vec!["RETURN::integer", "IN:x:integer"], "first overload");
        assert_eq!(sig(&rs, "p_log"), vec!["IN:msg:text", "VARIADIC:tags:text[]"]);
        assert!(ddl(&rs, "f_twice").is_some_and(|d| d.starts_with("md5:")));

        let src = sp.get_routine_source(&s, "f_twice", true).await.unwrap();
        assert_eq!(src.matches("CREATE OR REPLACE FUNCTION").count(), 2, "both overloads: {src}");
        assert!(src.trim_end().ends_with("$function$;"), "{src}");
        // 정의를 고쳐 다시 실행하면 변경 감지 값이 바뀐다
        let before = ddl(&rs, "f_twice");
        run_script(&mut conn, kind, &src.replace("x * 2", "x * 3")).await;
        assert_eq!(int(&mut conn, &format!("SELECT {s}.f_twice(5)")).await, 15);
        let after = sp.get_routines(&s).await.unwrap();
        assert_ne!(ddl(&after, "f_twice"), before, "definition change is detected");
        assert_eq!(ddl(&after, "f_add"), ddl(&rs, "f_add"), "unchanged routine keeps its value");
        assert!(sp.get_routine_source(&s, "p_log", false).await.unwrap().contains("CREATE OR REPLACE PROCEDURE"));
        assert!(sp.get_routine_source(&s, "p_log", true).await.is_err(), "a procedure is not a function");
        exec(&mut conn, &format!("DROP SCHEMA {s} CASCADE")).await;
    } else {
        assert_eq!(names, vec![("f_twice", true), ("p_sum", false)]);
        assert_eq!(sig(&rs, "p_sum"), vec!["IN:a:int", "IN:b:decimal(10,2)", "OUT:total:decimal(12,2)", "IN/OUT:note:varchar(20)"]);
        assert_eq!(sig(&rs, "f_twice"), vec!["RETURN::int", "IN:x:int"]);

        let src = sp.get_routine_source(&s, "f_twice", true).await.unwrap();
        assert!(src.starts_with(&format!("DROP FUNCTION IF EXISTS `{s}`.`f_twice`;\nDELIMITER $$\n")), "{src}");
        assert!(src.contains(&format!("FUNCTION `{s}`.`f_twice`(")), "qualified: {src}");
        assert!(src.ends_with("END$$\nDELIMITER ;\n"), "{src}");
        let before = ddl(&rs, "f_twice");
        run_script(&mut conn, kind, &src.replace("x * 2", "x * 3")).await;
        assert_eq!(int(&mut conn, &format!("SELECT {s}.f_twice(5)")).await, 15);
        let after = sp.get_routines(&s).await.unwrap();
        assert_ne!(ddl(&after, "f_twice"), before, "DROP + CREATE within the same second is still detected");
        let p = sp.get_routine_source(&s, "p_sum", false).await.unwrap();
        assert!(p.contains(&format!("PROCEDURE `{s}`.`p_sum`(")), "{p}");
        assert!(sp.get_routine_source(&s, "nope", false).await.is_err());
        exec(&mut conn, &format!("DROP PROCEDURE {s}.p_sum")).await;
        exec(&mut conn, &format!("DROP FUNCTION {s}.f_twice")).await;
    }
}
