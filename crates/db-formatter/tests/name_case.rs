//! MySQL 과 SQL Server 에서 이름은 쓴 그대로 두고 키워드·자료형·내장 함수만 대문자로 바꾸는지 본다.

use db_core::DatabaseKind::{self, *};
use db_formatter::{FormatMode, FormatterConfig, SqlFormatter};
use sqlparser::dialect::{Dialect, GenericDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};

const MODES: [FormatMode; 2] = [FormatMode::Layout, FormatMode::Ast];

/// db-server 의 `dialect_for` 와 같다
fn dialect(db: DatabaseKind) -> Box<dyn Dialect> {
    match db {
        Mssql => Box::new(MsSqlDialect {}),
        Mysql => Box::new(MySqlDialect {}),
        Postgres => Box::new(PostgreSqlDialect {}),
        Sqlite => Box::new(SQLiteDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

fn format_for(sql: &str, db: DatabaseKind, targets: &[DatabaseKind], mode: FormatMode) -> String {
    SqlFormatter::new(FormatterConfig::default()).format_for(sql, sql, dialect(db).as_ref(), mode, targets)
}

fn format(sql: &str, db: DatabaseKind, mode: FormatMode) -> String {
    format_for(sql, db, &[db], mode)
}

/// 따옴표 밖의 단어. 넣거나 빼도 되는 AS, INNER, OUTER 는 뺀다
fn words(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    map_words(sql, |w| {
        if !["AS", "INNER", "OUTER"].contains(&w.to_uppercase().as_str()) {
            out.push(w.to_string());
        }
        w.to_string()
    });
    out
}

/// 따옴표 밖의 단어를 하나씩 바꾼다
fn map_words(sql: &str, mut f: impl FnMut(&str) -> String) -> String {
    let c: Vec<char> = sql.chars().collect();
    let name = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '#' | '$' | '@');
    let (mut out, mut i) = (String::new(), 0);
    while i < c.len() {
        let start = i;
        if let Some(close) = [('\'', '\''), ('"', '"'), ('`', '`'), ('[', ']')].iter().find(|q| q.0 == c[i]).map(|q| q.1) {
            i += 1;
            while c[i] != close {
                i += 1;
            }
            i += 1;
            out.extend(&c[start..i]);
        } else if name(c[i]) {
            while i < c.len() && name(c[i]) {
                i += 1;
            }
            out += &f(&c[start..i].iter().collect::<String>());
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// `want` 는 나와야 할 모습으로 쓴 문장이다: 모두 대문자인 단어는 키워드, 나머지는 이름.
/// 키워드를 소문자로 바꿔 포맷하면 그 모습이 나오고, 두 번 포맷해도 같아야 한다.
fn problems(db: DatabaseKind, want: &str) -> Vec<String> {
    let input = map_words(want, |w| if w.chars().any(|c| c.is_lowercase()) { w.to_string() } else { w.to_lowercase() });
    let mut bad = Vec::new();
    for mode in MODES {
        for sql in [input.as_str(), want] {
            let out = format(sql, db, mode);
            if words(&out) != words(want) {
                let diff: Vec<_> = words(&out).into_iter().zip(words(want)).filter(|(a, b)| a != b).collect();
                bad.push(format!("{db:?} {mode:?}: (got, want) {diff:?}\n    {sql}"));
            } else if format(&out, db, mode) != out {
                bad.push(format!("{db:?} {mode:?}: not idempotent\n    {out}\n    => {}", format(&out, db, mode)));
            }
        }
    }
    bad
}

fn assert_cases(db: DatabaseKind, cases: &[&str]) {
    let bad: Vec<String> = cases.iter().flat_map(|sql| problems(db, sql)).collect();
    assert!(bad.is_empty(), "{} problems\n{}", bad.len(), bad.join("\n"));
}

/// 두 DB 에서 같은 문장
const COMMON: &[&str] = &[
    "SELECT u.Id, u.userName FROM Shop.Users u LEFT JOIN Orders AS o ON o.userId = u.Id AND o.Kind IN (1, 2) WHERE u.Name LIKE 'a%' ORDER BY u.Id DESC",
    "WITH Recent AS (SELECT Id FROM Orders), other_One (a, b) AS (SELECT 1, 2) SELECT * FROM Recent r CROSS JOIN other_One",
    "SELECT COUNT(*) AS Total, MAX(o.Amount) maxAmount, SUM(CASE WHEN o.Paid = 1 THEN o.Amount ELSE 0 END) Paid FROM Orders o GROUP BY o.userId HAVING COUNT(*) > 1",
    "INSERT INTO Users (Id, userName) VALUES (1, 'x')",
    "UPDATE Users SET userName = UPPER(userName), Age = NULL WHERE Id = 1",
    "DELETE FROM Users WHERE Id IN (SELECT userId FROM Orders)",
    // 내장 함수·자료형·키워드와 같은 이름
    "SELECT count, date, status, type, value, name, year, time, text, rank, first, next, only, rows, row, level, offset FROM event",
    "SELECT t.count, t.date, t.user, t.key, t.select FROM t WHERE t.order = 1",
    "SELECT COUNT(count), MAX(date) date, MIN(t.date) AS min FROM date t WHERE date > 1 AND count = 2 ORDER BY date, count DESC",
    "SELECT a date, b AS count, c text FROM log AS value",
    "INSERT INTO count (date, year) VALUES (1, 2)",
    "INSERT INTO date (count) SELECT count FROM year",
    "WITH rank (a) AS (SELECT 1), count (b) AS (SELECT 2) SELECT * FROM rank, count",
    "SELECT * FROM count JOIN date ON count.a = date.b",
    "UPDATE date SET time = 1 WHERE year = 2",
    "SELECT dbo.count(a), app.date(b), x.myFunc(c) FROM t",
    "SELECT myFunc(a) FROM t",
    "SELECT CAST(a AS DATE), CAST(date AS CHAR(10)), CAST(time AS DECIMAL(10, 2)) FROM t",
    "SELECT ROW_NUMBER() OVER (PARTITION BY dept ORDER BY hired) rn, SUM(x) OVER (ORDER BY y ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) FROM emp",
    "SELECT SUM(rows) OVER (PARTITION BY range1 ORDER BY rows ROWS BETWEEN 1 PRECEDING AND 2 FOLLOWING) FROM t",
    "SELECT a FROM t UNION ALL SELECT b FROM u",
    "SELECT EXISTS (SELECT 1 FROM t WHERE a IS NOT NULL) FROM t",
    "CREATE TABLE Users (Id INT NOT NULL PRIMARY KEY, date DATE, text TEXT, amount DECIMAL(10, 2) DEFAULT 0, CONSTRAINT fk_Dept FOREIGN KEY (deptId) REFERENCES Dept (Id) ON DELETE NO ACTION)",
    "DROP TABLE IF EXISTS Users",
    "CREATE INDEX ix_Date ON Users (date)",
    "ALTER TABLE Users ADD date DATE",
    "GRANT SELECT ON Users TO appUser",
    "SELECT * FROM (SELECT a FROM t) date WHERE date.a = 1",
];

#[test]
fn names_shared_by_mysql_and_mssql() {
    // `EXISTS (…)` 를 값으로 쓰는 것은 MySQL 뿐이지만 단어를 가리는 데는 상관없다
    for db in [Mysql, Mssql] {
        assert_cases(db, COMMON);
    }
}

#[test]
fn mysql_names_and_keywords() {
    assert_cases(Mysql, MYSQL);
}

const MYSQL: &[&str] = &[
    "SELECT user, system, groups, function, language, end, begin, comment, engine, charset FROM session",
    "SELECT skip, locked, modify, mode, share, nowait, path, nested, columns, member, sounds, any, some, escape, over, window, recursive, lateral, value, hash, list, query FROM status",
    "SELECT DATE(created), YEAR(date), IFNULL(a, 0), GROUP_CONCAT(DISTINCT name ORDER BY name SEPARATOR ',') FROM t",
    "SELECT USER(), DATABASE(), NOW(), CURRENT_TIMESTAMP FROM t",
    "SELECT a FROM t LIMIT 10 OFFSET 20",
    "SELECT offset FROM t LIMIT 5, 10",
    "SELECT NOW() - INTERVAL 1 DAY, DATE_ADD(day, INTERVAL day DAY), INTERVAL (a + b) HOUR_MINUTE + c FROM t",
    "SELECT EXTRACT(YEAR FROM year), TIMESTAMPDIFF(MONTH, month, day), CONVERT(date, DATETIME), CONVERT(name USING utf8mb4) FROM t",
    "SELECT DATE '2020-01-01', TIME '10:00:00', date FROM t",
    "SELECT * FROM t FOR UPDATE SKIP LOCKED",
    "SELECT * FROM t LOCK IN SHARE MODE",
    "SELECT MATCH(title) AGAINST ('x' IN BOOLEAN MODE) FROM posts",
    "SELECT a FROM t GROUP BY a WITH ROLLUP",
    "INSERT INTO Users (Id) VALUES (1) ON DUPLICATE KEY UPDATE Id = VALUES(Id), count = count + 1",
    "REPLACE INTO Users (Id) VALUES (1)",
    "WITH RECURSIVE Tree AS (SELECT 1 n UNION ALL SELECT n + 1 FROM Tree WHERE n < 5) SELECT n FROM Tree",
    "SELECT CASE WHEN end > 1 THEN end ELSE start END end FROM Shift",
    "SELECT a COLLATE utf8mb4_bin FROM t",
    "SELECT * FROM a STRAIGHT_JOIN b USING (Id)",
    "SELECT * FROM JSON_TABLE('[]', '$[*]' COLUMNS (id FOR ORDINALITY, date DATE PATH '$.d', NESTED PATH '$.x[*]' COLUMNS (y INT PATH '$'))) jt",
    "SELECT RANK() OVER w FROM t WINDOW w AS (ORDER BY a)",
    "SELECT @Total := @Total + 1, @@session.sql_mode FROM t",
    "CREATE TABLE IF NOT EXISTS Log (id INT UNSIGNED AUTO_INCREMENT, comment TEXT COMMENT 'x', kind ENUM('a', 'b'), json JSON, total INT GENERATED ALWAYS AS (a + b) STORED, KEY ix_text (text(10))) ENGINE = InnoDB DEFAULT CHARSET = utf8mb4 COMMENT = 'x'",
    "CREATE TABLE p (d DATE) PARTITION BY RANGE (YEAR(d)) (PARTITION p0 VALUES LESS THAN (2020))",
    "ALTER TABLE Users ADD COLUMN time TIME AFTER date",
    "ALTER TABLE Users CHANGE date date DATETIME FIRST",
    "ALTER TABLE Users MODIFY COLUMN year YEAR NOT NULL",
    "ALTER TABLE Users RENAME COLUMN a TO first",
    "ALTER TABLE Users DROP COLUMN date",
    "CREATE DEFINER = admin SQL SECURITY INVOKER VIEW vUsers AS SELECT Id FROM Users",
    "CREATE OR REPLACE ALGORITHM = MERGE VIEW view1 AS SELECT 1",
    "START TRANSACTION",
    "BEGIN; UPDATE Users SET a = 1; ROLLBACK TO SAVEPOINT sp1; COMMIT",
    "SET NAMES utf8mb4",
    "SET SESSION sql_mode = ''",
    "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
    "SHOW FULL COLUMNS FROM Users",
    "SHOW CREATE TABLE status",
    "SHOW TABLES LIKE 'x'",
    "TRUNCATE TABLE Users",
    "CALL doWork(1)",
    "LOCK TABLES Users READ, orders WRITE",
    "GRANT ALL PRIVILEGES ON shop.* TO appUser@localhost",
    "CREATE PROCEDURE addUser(IN userName VARCHAR(10), OUT date DATE) BEGIN DECLARE time TIME; DECLARE done INT DEFAULT 0; DECLARE CONTINUE HANDLER FOR NOT FOUND SET done = 1; IF done THEN SELECT time; END IF; WHILE done < 5 DO SET done = done + 1; END WHILE; END",
    "CREATE TRIGGER trg BEFORE INSERT ON Users FOR EACH ROW BEGIN SET new.createdAt = NOW(); END",
    "CREATE FUNCTION addOne(n INT) RETURNS INT DETERMINISTIC RETURN n + 1",
];

#[test]
fn mssql_names_and_keywords() {
    assert_cases(Mssql, MSSQL);
}

const MSSQL: &[&str] = &[
    "SELECT TOP 10 WITH TIES Id FROM dbo.Users WITH (NOLOCK) ORDER BY Id",
    "SELECT dbo.getDate(a), GETDATE(), dbo.Len(b), LEN(b), ISNULL(a, 0) FROM #Temp t",
    "SELECT DATEADD(DAY, 1, day), DATEDIFF(MONTH, month, GETDATE()), DATEPART(YEAR, year) FROM t",
    "SELECT CONVERT(VARCHAR(10), date, 120), CONVERT(DATE, date), TRY_CAST(text AS NVARCHAR(MAX)), TRY_CONVERT(INT, int) FROM t",
    "SELECT Id FROM Users ORDER BY Id OFFSET 10 ROWS FETCH NEXT 5 ROWS ONLY",
    "SELECT Id FROM Users ORDER BY offset OFFSET @skip ROWS",
    "SELECT * FROM Users u CROSS APPLY dbo.fnOrders(u.Id) f OUTER APPLY OPENJSON(u.data) WITH (date DATE '$.d', name NVARCHAR(MAX) '$.n', raw NVARCHAR(MAX) AS JSON) j",
    "SELECT value FROM STRING_SPLIT('a,b', ',')",
    "SELECT * FROM fnUsers(1) count",
    "SELECT Id FROM Users FOR JSON PATH, ROOT('x'), INCLUDE_NULL_VALUES",
    "SELECT x.value('(/a)[1]', 'int'), geometry::Parse('x'), hierarchyid::GetRoot() FROM t CROSS APPLY c.nodes('/a') n(x)",
    "SELECT USER, SYSTEM_USER, CURRENT_TIMESTAMP, @@rowcount, @userId",
    "SELECT a AT TIME ZONE 'UTC', NEXT VALUE FOR dbo.Seq FROM t",
    "SELECT STRING_AGG(name, ',') WITHIN GROUP (ORDER BY name) FROM t",
    "SELECT a FROM t OPTION (RECOMPILE, MAXDOP 1)",
    "INSERT INTO Users (Id) OUTPUT inserted.Id INTO @ids VALUES (1)",
    "UPDATE u SET u.a = 1 FROM Users u INNER JOIN date d ON d.Id = u.Id",
    "MERGE INTO Users AS target USING src AS source ON target.Id = source.Id WHEN MATCHED THEN UPDATE SET a = source.a WHEN NOT MATCHED BY TARGET THEN INSERT (Id) VALUES (source.Id) WHEN NOT MATCHED BY SOURCE THEN DELETE",
    "DECLARE @date DATE = GETDATE(), @t TABLE (Id INT, date DATE), @n AS INT",
    "DECLARE @a INT SELECT @a date, @b time FROM t",
    "DECLARE cur CURSOR LOCAL FAST_FORWARD FOR SELECT Id FROM Users",
    "FETCH NEXT FROM cur INTO @id",
    "SET NOCOUNT ON",
    "SET STATISTICS IO ON",
    "SET TRANSACTION ISOLATION LEVEL READ UNCOMMITTED",
    "SET IDENTITY_INSERT dbo.Users ON",
    "EXEC dbo.usp_DoWork @userId = 1, @result = @r OUTPUT",
    "EXEC sp_help Users",
    "BEGIN TRY EXEC doWork END TRY BEGIN CATCH THROW; END CATCH",
    "CREATE TABLE #Temp (Id INT IDENTITY(1, 1), name NVARCHAR(MAX), kind MyType, total AS (UPPER(name)) PERSISTED)",
    "CREATE PROCEDURE dbo.addUser @name NVARCHAR(50), @date DATE = NULL, @id INT OUTPUT AS BEGIN SET NOCOUNT ON; SELECT @date date; END",
    "CREATE FUNCTION dbo.addOne (@n INT) RETURNS INT WITH SCHEMABINDING AS BEGIN RETURN @n + 1 END",
    "CREATE UNIQUE NONCLUSTERED INDEX ix ON dbo.Users (date DESC) INCLUDE (name) WITH (ONLINE = ON)",
    "CREATE SEQUENCE dbo.Seq START WITH 1 INCREMENT BY 1",
    "CREATE TRIGGER trg ON Users AFTER INSERT AS SELECT Id FROM inserted",
    "ALTER TABLE Users ALTER COLUMN date DATETIME2(3)",
    "ALTER TABLE Users DROP COLUMN date",
    "SELECT using, matched, target, output, nolock, max, path, apply, partition, within, at, zone, try, throw, include FROM source",
    "GRANT SELECT ON SCHEMA::dbo TO public",
    "SELECT LEFT(a, 1), RIGHT(b, 2), IIF(a = 1, 'x', 'y') INTO #Out FROM t",
];

/// 쓰다 만 문장(닫지 않은 괄호 등)도 멈추지 않고, 대소문자만 바꾼다
#[test]
fn unfinished_statements_only_change_case() {
    for (db, cases) in [(Mysql, COMMON), (Mssql, COMMON), (Mysql, MYSQL), (Mssql, MSSQL)] {
        for sql in cases {
            for (end, _) in sql.match_indices(' ') {
                let part = &sql[..end];
                // `WITH` 한 단어만 있으면 레이아웃이 빈 글을 낸다 (대소문자와 상관없음)
                if part.matches('\'').count() % 2 == 0 && !matches!(part, "WITH" | "WITH RECURSIVE") {
                    let out = format(part, db, FormatMode::Layout);
                    assert_eq!(words(&out.to_uppercase()), words(&part.to_uppercase()), "{db:?}: {part}");
                }
            }
        }
    }
}

/// 예: 포맷 전후의 전체 모습
#[test]
fn layout_is_the_same_as_before_except_for_the_case_of_names() {
    let sql = "select u.Id, u.userName name, count(o.Id) as orderCount from orcatest_Case u left join Orders as o on o.userId = u.Id where u.Status = :status and u.Age > 18 group by u.Id, u.userName limit 10";
    for mode in MODES {
        let kept = format(sql, Mysql, mode);
        assert_eq!(
            kept,
            "SELECT u.Id\n     , u.userName AS name\n     , COUNT(o.Id) AS orderCount\n  FROM orcatest_Case u\n  LEFT JOIN Orders o\n    ON o.userId = u.Id\n   AND o.Age > 18"
                .replace("   AND o.Age > 18", " WHERE u.Status = :status\n   AND u.Age > 18\n GROUP BY u.Id\n        , u.userName\n LIMIT 10")
        );
        assert_eq!(kept.to_uppercase(), format_for(sql, Mysql, &[], mode).to_uppercase());
    }
}

#[test]
fn other_databases_still_uppercase_names() {
    for db in [Oracle, Postgres, Sqlite] {
        for mode in MODES {
            let once = format("select u.Id, count(x) Total, u.date from Users u where \"Mixed\" = 'aB'", db, mode);
            assert_eq!(once, "SELECT U.ID\n     , COUNT(X) AS TOTAL\n     , U.DATE\n  FROM USERS U\n WHERE \"Mixed\" = 'aB'", "{db:?} {mode:?}");
            assert_eq!(format(&once, db, mode), once);
        }
    }
    // 접속을 모르면 지금까지처럼 대문자
    assert_eq!(format_for("select Id from Users", Custom, &[], FormatMode::Layout), "SELECT ID\n  FROM USERS");
}

/// 대상 DB 가 섞이면 MySQL 이나 SQL Server 가 하나라도 있을 때 이름을 그대로 둔다
#[test]
fn mixed_targets_keep_names_when_any_target_needs_it() {
    let sql = "select Id, user, limit1 from Users where Kind = 1";
    let kept = |user: &str| format!("SELECT Id\n     , {user}\n     , limit1\n  FROM Users\n WHERE Kind = 1");
    for mode in MODES {
        assert_eq!(format_for(sql, Oracle, &[Oracle, Mysql], mode), kept("user"));
        assert_eq!(format_for(sql, Postgres, &[Postgres, Mssql], mode), kept("USER"));
        // 한 DB 라도 이름으로 보면 이름이다
        assert_eq!(format_for(sql, Mssql, &[Mssql, Mysql], mode), kept("user"));
        assert_eq!(format_for(sql, Oracle, &[Oracle, Postgres, Sqlite], mode), kept("USER").to_uppercase());
    }
}
