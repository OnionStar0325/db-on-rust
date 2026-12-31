//! Oracle 문법 검사 테스트. 쿼리는 문법을 하나씩 쓴 것으로, 이 모듈이 없을 때는 모두 잘못된 표시가 나왔다.
//! 목록은 한 줄에 쿼리 하나이고 `\n` 은 줄바꿈이다. 결과는 `줄:시작-끝 메시지` 로 적는다

use crate::validate::{validate_full, Names, Schema};
use db_core::{DatabaseKind, VariableBinder};
use std::sync::LazyLock;

fn schema() -> Schema {
    [
        ("emp", "empno ename job mgr hiredate sal comm deptno ts tstz doc x"),
        ("dept", "deptno dname loc"),
        ("kw", "id type position timestamp interval end if limit offset top format replace trim struct sequence"),
    ]
    .into_iter()
    .map(|(t, columns)| (t.to_string(), columns.split(' ').map(String::from).collect()))
    .collect()
}

static BINDER: LazyLock<VariableBinder> = LazyLock::new(|| {
    let mut binder = VariableBinder::new();
    binder.add_mybatis_pattern().unwrap();
    binder.add_template_pattern().unwrap();
    binder
});

/// 편집기와 같이 바인드 변수를 가리고 검사한 결과
fn check(sql: &str, kind: DatabaseKind) -> Vec<String> {
    let mut names = Names::default();
    names.schemas.insert("scott".into());
    validate_full(&BINDER.mask_variables(sql, kind), kind, Some(&schema()), Some(&names), Default::default())
        .into_iter()
        .map(|m| format!("{}:{}-{} {}", m.line, m.start_col, m.end_col, m.message))
        .collect()
}

fn oracle(sql: &str) -> Vec<String> {
    check(sql, DatabaseKind::Oracle)
}

fn lines(list: &str) -> impl Iterator<Item = String> + '_ {
    list.lines().filter(|l| !l.trim().is_empty()).map(|l| l.replace("\\n", "\n"))
}

#[test]
fn default_outside_set_is_still_reported() {
    for sql in [
        "UPDATE emp SET sal = 1 WHERE sal = DEFAULT",
        "UPDATE emp SET sal = (DEFAULT)",
        "UPDATE emp SET sal = DEFAULT + 1",
        "UPDATE emp SET sal = (SELECT 1 FROM dept WHERE deptno = DEFAULT)",
        "MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET sal = 1 WHERE e.sal = DEFAULT",
        "SELECT empno FROM emp WHERE sal = DEFAULT",
        "DELETE FROM emp WHERE sal = DEFAULT",
    ] {
        let found = oracle(sql);
        assert!(found.len() == 1 && found[0].ends_with("Unknown column 'DEFAULT'"), "{sql}: {found:?}");
    }
}

/// 앞뒤에 없는 컬럼이 든 문장을 붙여도 그 두 곳만, 원래 자리에 표시되는지
fn assert_neighbours(sql: &str) {
    let doc = format!("SELECT nope FROM emp;\n  /* a; b */ {sql} ;\nSELECT 'a;b' s,\n  nope2 FROM emp");
    let last = doc.lines().count();
    assert_eq!(oracle(&doc), ["1:8-12 Unknown column 'nope'".to_string(), format!("{last}:3-8 Unknown column 'nope2'")], "{doc}");
}

#[test]
fn supported_syntax_passes() {
    for sql in lines(SUPPORTED) {
        assert_eq!(oracle(&sql), [""; 0], "{sql}");
        assert_neighbours(&sql);
    }
}

#[test]
fn rare_statements_are_skipped_alone() {
    for sql in lines(SKIPPED) {
        assert!(super::prepare(&sql).is_some_and(|t| t.trim().is_empty()), "{sql}");
        assert_eq!(oracle(&sql), [""; 0], "{sql}");
        assert_neighbours(&sql);
    }
}

#[test]
fn supported_statements_are_not_skipped() {
    for sql in lines(SUPPORTED) {
        assert!(!super::prepare(&sql).is_some_and(|t| t.trim().is_empty()), "{sql}");
    }
}

#[test]
fn errors_inside_and_near_the_syntax_are_reported() {
    let mut list = ERRORS.lines().filter(|l| !l.is_empty());
    while let (Some(sql), Some(expected)) = (list.next(), list.next()) {
        assert_eq!(oracle(sql).join(" || "), expected.trim(), "{sql}");
    }
}

#[test]
fn a_syntax_error_next_to_a_rare_statement_is_reported_in_place() {
    let doc = "ALTER SESSION SET x = 1;\nSELECT empno FORM emp;\nSELECT * FROM emp MODEL DIMENSION BY (empno) MEASURES (sal) RULES ();";
    assert_eq!(oracle(doc), ["2:14-18 Unknown keyword 'FORM'. Did you mean FROM?"]);
}

#[test]
fn statement_ends_are_the_ones_used_to_run() {
    // 문자열, q 따옴표, 주석, 따옴표 이름 안의 `;` 와 `/` 는 문장 끝이 아니다
    for sql in [
        "SELECT 'a;\n/\nJSON_TRANSFORM(' s, nope FROM emp",
        "SELECT q'[a;\n/\nJSON_TRANSFORM(]' s, nope FROM emp",
        "SELECT /* ;\n/\nJSON_TRANSFORM( */ 1 s, nope FROM emp",
        "SELECT 1 \";\n/\nJSON_TRANSFORM(\", nope FROM emp",
    ] {
        let found = oracle(sql);
        assert!(found.len() == 1 && found[0].starts_with("3:") && found[0].ends_with("Unknown column 'nope'"), "{sql}: {found:?}");
    }
    // `/` 만 있는 줄은 문장 끝이고, 줄 가운데의 나누기와 들여 쓴 `/` 는 아니다
    assert_eq!(oracle("SELECT 1 FROM dual\n/\r\nSELECT nope FROM emp\n/ \n"), ["3:8-12 Unknown column 'nope'"]);
    assert_eq!(oracle("SELECT sal\n / \n 2, nope FROM emp"), ["3:5-9 Unknown column 'nope'"]);
    assert_eq!(oracle("ALTER SESSION SET a = 1\n/\nSELECT nope FROM emp"), ["3:8-12 Unknown column 'nope'"]);
}

#[test]
fn q_quotes_keep_positions_and_need_their_end() {
    assert_eq!(oracle("SELECT q'[한글 It's\n둘째 '줄']' s, nope FROM emp"), ["2:13-17 Unknown column 'nope'"]);
    assert_eq!(oracle("SELECT q'!a!' || nq'{b}' || Q'xcx' || 'q' || nope FROM emp"), ["1:46-50 Unknown column 'nope'"]);
    assert!(!oracle("SELECT q'[abc)' FROM emp WHERE ename = 'a").is_empty());
}

#[test]
fn postgres_json_keys_are_checked_as_columns() {
    let pg = |sql: &str| check(sql, DatabaseKind::Postgres);
    for sql in ["SELECT JSON_OBJECT('id':empno) FROM emp", "SELECT JSON_OBJECT('id' : :v, 't'::text:ename) FROM emp", "SELECT JSON_OBJECTAGG(ename:sal) FROM emp"] {
        assert_eq!(pg(sql), [""; 0], "{sql}");
    }
    assert_eq!(pg("SELECT JSON_OBJECT('id':nope) FROM emp"), ["1:25-29 Unknown column 'nope'"]);
}

#[test]
fn a_document_with_plsql_is_still_skipped_whole() {
    assert_eq!(oracle("SELECT nope FROM emp;\nBEGIN\n  NULL;\nEND;\n/\nALTER SESSION SET a = 1;"), [""; 0]);
}

#[test]
fn other_databases_are_unchanged() {
    let mut sql = String::new();
    let mut checked = 0;
    for line in OTHER_DATABASES.lines().filter(|l| !l.is_empty()) {
        if let Some(q) = line.strip_prefix("# ") {
            sql = q.replace("\\n", "\n");
            continue;
        }
        let (kind, expected) = line.split_once(": ").unwrap();
        let kind = match kind {
            "Mssql" => DatabaseKind::Mssql,
            "Mysql" => DatabaseKind::Mysql,
            "Postgres" => DatabaseKind::Postgres,
            _ => DatabaseKind::Sqlite,
        };
        let found = check(&sql, kind);
        assert_eq!(if found.is_empty() { "-".into() } else { found.join(" || ") }, expected, "{kind:?}: {sql}");
        checked += 1;
    }
    assert_eq!(checked, 60);
}

/// 파서가 읽을 수 있게 바꿔 끝까지 검사하는 문법
const SUPPORTED: &str = r##"
SELECT extract(day from (sysdate - hiredate) day to second) FROM emp
SELECT (SYSTIMESTAMP - tstz) DAY TO SECOND FROM emp
SELECT (SYSDATE - hiredate) DAY TO SECOND FROM emp
SELECT (SYSTIMESTAMP - tstz) DAY(9) TO SECOND(6) FROM emp
SELECT (SYSDATE - hiredate) DAY(9) TO SECOND FROM emp
SELECT (SYSDATE - hiredate) YEAR TO MONTH FROM emp
SELECT (SYSDATE - hiredate) YEAR(4) TO MONTH FROM emp
SELECT tstz AT TIME ZONE DBTIMEZONE FROM emp
SELECT tstz AT TIME ZONE SESSIONTIMEZONE FROM emp
SELECT tstz AT LOCAL FROM emp
SELECT SYSTIMESTAMP AT LOCAL FROM emp
SELECT SYSTIMESTAMP AT TIME ZONE 'Asia/Seoul' FROM emp
SELECT FROM_TZ(CAST(hiredate AS TIMESTAMP), 'UTC') AT LOCAL FROM emp
SELECT SYSTIMESTAMP FROM emp
SELECT SESSIONTIMEZONE FROM emp
SELECT DBTIMEZONE FROM emp
SELECT empno FROM emp WHERE ts < SYSTIMESTAMP
SELECT e.empno, systimestamp FROM emp e JOIN dept d ON d.deptno = e.deptno AND e.ts < systimestamp
SELECT empno FROM (SELECT empno FROM emp WHERE ts < SYSTIMESTAMP)
WITH c AS (SELECT empno, SYSTIMESTAMP AS t FROM emp) SELECT * FROM c
SELECT CAST(ts AS TIMESTAMP WITH LOCAL TIME ZONE) FROM emp
SELECT CAST('1 2:3:4' AS INTERVAL DAY TO SECOND) FROM emp
SELECT CAST('1 2:3:4' AS INTERVAL DAY(3) TO SECOND(0)) FROM emp
SELECT CAST('1-2' AS INTERVAL YEAR TO MONTH) FROM emp
SELECT TRIM(LEADING FROM ename) FROM emp
SELECT TRIM(BOTH FROM ename) FROM emp
SELECT empno FROM emp WHERE ename LIKEC 'A%'
SELECT TRANSLATE(ename USING NCHAR_CS) FROM emp
SELECT CHR(65 USING NCHAR_CS) FROM emp
SELECT q'[It's]' FROM emp
SELECT q'{It's}' FROM emp
SELECT q'!It's!' FROM emp
SELECT Q'<It's>' FROM emp
SELECT q'(It's)' FROM emp
SELECT nq'[It's]' FROM emp
SELECT q'[abc]' AS s FROM emp
SELECT CAST(ename AS NUMBER DEFAULT 0 ON CONVERSION ERROR) FROM emp
SELECT CAST(ename AS NUMBER DEFAULT NULL ON CONVERSION ERROR) FROM emp
SELECT CAST('20240101' AS DATE DEFAULT NULL ON CONVERSION ERROR, 'YYYYMMDD') FROM emp
SELECT CAST('20240101' AS DATE, 'YYYYMMDD') FROM emp
SELECT TO_NUMBER(ename DEFAULT 0 ON CONVERSION ERROR) FROM emp
SELECT TO_NUMBER(ename DEFAULT -1 ON CONVERSION ERROR, '999') FROM emp
SELECT TO_DATE(ename DEFAULT NULL ON CONVERSION ERROR, 'YYYY-MM-DD') FROM emp
SELECT TO_TIMESTAMP(ename DEFAULT NULL ON CONVERSION ERROR, 'YYYY-MM-DD') FROM emp
SELECT TO_BINARY_DOUBLE(ename DEFAULT 0 ON CONVERSION ERROR) FROM emp
SELECT VALIDATE_CONVERSION(ename AS NUMBER) FROM emp
SELECT VALIDATE_CONVERSION(ename AS DATE, 'YYYY-MM-DD') FROM emp
SELECT empno FROM emp WHERE VALIDATE_CONVERSION(ename AS NUMBER) = 1
SELECT CAST(sal AS NUMBER(*,2)) FROM emp
SELECT CAST(sal AS NUMBER(10,-2)) FROM emp
SELECT CAST(sal AS CHAR(10 CHAR)) FROM emp
SELECT empno FROM emp WHERE sal IS NOT NAN
SELECT empno FROM emp WHERE sal IS NOT INFINITE
SELECT USER, UID FROM emp
SELECT empno FROM emp WHERE sal > ANY (1, 2, 3)
SELECT empno FROM emp WHERE sal = SOME (1, 2)
SELECT empno FROM emp WHERE sal > ALL (1, 2)
SELECT empno FROM emp WHERE sal ^= 1 AND sal <> 2 AND sal != 3
SELECT UNIQUE job FROM emp
SELECT CURSOR(SELECT dname FROM dept) FROM emp
SELECT ORA_INVOKING_USER FROM emp
SELECT LISTAGG(ename, ',' ON OVERFLOW TRUNCATE) WITHIN GROUP (ORDER BY ename) FROM emp
SELECT MAX(sal) KEEP (DENSE_RANK FIRST ORDER BY hiredate) FROM emp
SELECT MIN(sal) KEEP (DENSE_RANK LAST ORDER BY hiredate DESC NULLS LAST) FROM emp
SELECT deptno, MAX(ename) KEEP (DENSE_RANK LAST ORDER BY sal) AS top FROM emp GROUP BY deptno
SELECT MAX(sal) KEEP (DENSE_RANK FIRST ORDER BY hiredate) OVER (PARTITION BY deptno) FROM emp
SELECT COUNT(DISTINCT job), COUNT(*), COUNT(UNIQUE job), COUNT(ALL job) FROM emp
SELECT job, COUNT(*) FROM emp HAVING COUNT(*) > 0 GROUP BY job
SELECT LAG(sal IGNORE NULLS, 1, 0) OVER (ORDER BY hiredate) FROM emp
SELECT NTH_VALUE(sal, 2) FROM FIRST IGNORE NULLS OVER (ORDER BY hiredate) FROM emp
SELECT NTH_VALUE(sal, 2) FROM LAST OVER (ORDER BY hiredate) FROM emp
SELECT JSON_VALUE(doc, '$.a' RETURNING NUMBER) FROM emp
SELECT JSON_VALUE(doc, '$.a' RETURNING VARCHAR2(100)) FROM emp
SELECT JSON_VALUE(doc, '$.a' NULL ON ERROR) FROM emp
SELECT JSON_VALUE(doc, '$.a' RETURNING NUMBER DEFAULT 0 ON ERROR) FROM emp
SELECT JSON_VALUE(doc, '$.a' ERROR ON ERROR NULL ON EMPTY) FROM emp
SELECT JSON_VALUE(doc FORMAT JSON, '$.a') FROM emp
SELECT JSON_QUERY(doc, '$.b' WITH WRAPPER) FROM emp
SELECT JSON_QUERY(doc, '$.b' WITH CONDITIONAL WRAPPER) FROM emp
SELECT JSON_QUERY(doc, '$.b' RETURNING VARCHAR2(4000) PRETTY WITHOUT WRAPPER EMPTY ON ERROR) FROM emp
SELECT empno FROM emp WHERE JSON_EXISTS(doc, '$?(@.a > $v)' PASSING 1 AS "v")
SELECT empno FROM emp WHERE JSON_EXISTS(doc, '$.a' FALSE ON ERROR)
SELECT empno FROM emp WHERE doc IS JSON
SELECT empno FROM emp WHERE doc IS NOT JSON
SELECT empno FROM emp WHERE doc IS JSON STRICT
SELECT empno FROM emp WHERE doc IS JSON WITH UNIQUE KEYS
SELECT JSON_OBJECT(KEY 'id' VALUE empno) FROM emp
SELECT JSON_OBJECT('id':empno) FROM emp
SELECT JSON_OBJECT('id':empno, 'd':JSON_OBJECT('n':ename), 'v' : :v, 'w'::w) FROM emp WHERE empno = :empno
SELECT JSON_OBJECT('id' : empno, 'name' : ename) FROM emp
SELECT JSON_OBJECT('id' IS empno) FROM emp
SELECT JSON_OBJECT('id' VALUE empno NULL ON NULL RETURNING CLOB) FROM emp
SELECT JSON_OBJECT('d' VALUE doc FORMAT JSON) FROM emp
SELECT JSON_OBJECT('id' VALUE empno RETURNING VARCHAR2(100)) FROM emp
SELECT JSON_ARRAY(empno, ename RETURNING CLOB) FROM emp
SELECT JSON_ARRAYAGG(ename ORDER BY ename RETURNING CLOB) FROM emp
SELECT JSON_ARRAYAGG(JSON_OBJECT('id' VALUE empno) RETURNING CLOB) FROM emp
SELECT JSON_OBJECTAGG(KEY ename VALUE sal) FROM emp
SELECT JSON_SERIALIZE(doc PRETTY) FROM emp
SELECT JSON_SERIALIZE(doc RETURNING CLOB) FROM emp
SELECT XMLELEMENT("emp", ename) FROM emp
SELECT XMLELEMENT(emp, ename) FROM emp
SELECT XMLELEMENT(NAME "emp", ename) FROM emp
SELECT XMLELEMENT("emp", XMLATTRIBUTES(empno AS "id"), ename) FROM emp
SELECT XMLELEMENT("emp", XMLATTRIBUTES(empno), ename) FROM emp
SELECT XMLFOREST(ename AS "n", sal AS "s") FROM emp
SELECT XMLAGG(XMLELEMENT("e", ename) ORDER BY ename) FROM emp
SELECT XMLAGG(XMLELEMENT("e", ename)) FROM emp
SELECT RTRIM(XMLAGG(XMLELEMENT(e, ename, ',') ORDER BY ename).EXTRACT('//text()'), ',') FROM emp
SELECT XMLAGG(XMLELEMENT(e, ename, ',')).EXTRACT('//text()').GETCLOBVAL() FROM emp
SELECT e.x.extract('/a/b/text()').getStringVal() FROM emp e
SELECT ORA_ROWSCN FROM emp
SELECT e.ORA_ROWSCN FROM emp e
SELECT SCN_TO_TIMESTAMP(ORA_ROWSCN) FROM emp
SELECT OBJECT_VALUE FROM emp
SELECT empno FROM emp ORDER BY sal FETCH FIRST (1 + 1) ROWS ONLY
SELECT empno FROM emp ORDER BY sal FETCH FIRST 1 + 1 ROWS ONLY
SELECT empno FROM emp ORDER BY sal FETCH FIRST TO_NUMBER('3') ROWS ONLY
WITH r (id, m, lv) AS (SELECT empno, mgr, 1 FROM emp WHERE mgr IS NULL UNION ALL SELECT e.empno, e.mgr, r.lv + 1 FROM emp e JOIN r ON e.mgr = r.id) SEARCH DEPTH FIRST BY id SET ord SELECT * FROM r ORDER BY ord
WITH r (id, m) AS (SELECT empno, mgr FROM emp WHERE mgr IS NULL UNION ALL SELECT e.empno, e.mgr FROM emp e JOIN r ON e.mgr = r.id) CYCLE id SET cyc TO 'Y' DEFAULT 'N' SELECT * FROM r
SELECT * FROM emp AS OF TIMESTAMP SYSTIMESTAMP - INTERVAL '10' MINUTE
SELECT * FROM emp AS OF TIMESTAMP (SYSTIMESTAMP - INTERVAL '10' MINUTE)
SELECT * FROM emp AS OF TIMESTAMP SYSDATE - 1/24
SELECT * FROM emp AS OF TIMESTAMP TO_TIMESTAMP('2024-01-01', 'YYYY-MM-DD') e
SELECT * FROM emp AS OF SCN 12345
SELECT * FROM emp SAMPLE (10) e WHERE e.sal > 1
SELECT * FROM emp PARTITION FOR (DATE '2024-01-01')
SELECT * FROM emp@remote_db
SELECT * FROM emp WHERE empno = 1 FOR UPDATE WAIT 5
SELECT e.empno FROM emp e JOIN dept d ON d.deptno = e.deptno FOR UPDATE OF e.sal, d.loc
SELECT * FROM (SELECT * FROM emp WITH READ ONLY)
INSERT INTO dept d (d.deptno, d.dname) VALUES (1, 'A')
INSERT INTO dept (deptno) VALUES (1) RETURNING deptno INTO :id
INSERT INTO dept (deptno) VALUES (1) RETURN deptno INTO :id
INSERT INTO dept (deptno) VALUES (1) LOG ERRORS INTO err_dept ('x') REJECT LIMIT UNLIMITED
INSERT INTO dept PARTITION (p1) (deptno) VALUES (1)
INSERT ALL INTO dept (deptno) VALUES (1) INTO dept (deptno) VALUES (2) SELECT 1 FROM dual
INSERT ALL WHEN sal > 100 THEN INTO dept (deptno) VALUES (empno) ELSE INTO dept (deptno) VALUES (deptno) SELECT empno, deptno, sal FROM emp
INSERT FIRST WHEN sal > 100 THEN INTO dept (deptno) VALUES (empno) SELECT empno, sal FROM emp
UPDATE emp SET sal = DEFAULT WHERE empno = 1
UPDATE emp SET sal = 1 WHERE empno = 1 RETURNING sal INTO :s
UPDATE emp SET sal = 1, hiredate = SYSDATE, ts = SYSTIMESTAMP WHERE empno = 1
UPDATE emp SET sal = 1 LOG ERRORS REJECT LIMIT 10
DELETE FROM emp WHERE empno = 1 RETURNING sal INTO :s
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.loc = 'A'
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 DELETE WHERE e.sal < 0
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN NOT MATCHED THEN INSERT (e.empno, e.deptno) VALUES (1, d.deptno)
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN NOT MATCHED THEN INSERT (empno) VALUES (1) WHERE d.loc = 'A'
MERGE /*+ PARALLEL */ INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 LOG ERRORS REJECT LIMIT 5
EXPLAIN PLAN FOR SELECT * FROM emp
EXPLAIN PLAN SET STATEMENT_ID = 'a' FOR SELECT * FROM emp
SELECT q'[abc]' FROM emp
SELECT empno FROM emp WHERE ename = q'[abc]'
SELECT empno FROM emp WHERE ename = q'[a 'b' c]' AND sal > 0
SELECT TO_CHAR(SYSTIMESTAMP, 'YYYY') FROM emp
SELECT to_char(systimestamp at time zone 'UTC', 'YYYY') FROM emp
SELECT empno FROM emp WHERE tstz > SYSTIMESTAMP - INTERVAL '1' DAY
SELECT empno,\n       -- 현재\n       SYSTIMESTAMP\n  FROM emp
SELECT empno FROM emp ORDER BY SYSTIMESTAMP - ts
SELECT MAX(SYSTIMESTAMP - tstz) FROM emp
SELECT ((SYSTIMESTAMP - tstz) DAY(9) TO SECOND) FROM emp
SELECT e.empno FROM emp e JOIN dept d ON e.deptno = d.deptno WHERE e.ename = 'A' AND EXTRACT(DAY FROM (SYSTIMESTAMP - e.tstz) DAY(5) TO SECOND) > 1
SELECT\n  max(sal)\n  keep (dense_rank first\n  order by hiredate) x\nFROM emp
WITH c AS (SELECT MAX(sal) KEEP (DENSE_RANK LAST ORDER BY sal) m FROM emp) SELECT m FROM c
SELECT APPROX_MEDIAN(sal DETERMINISTIC) FROM emp
SELECT APPROX_PERCENTILE(0.5 DETERMINISTIC) WITHIN GROUP (ORDER BY sal) FROM emp
SELECT VECTOR_DISTANCE(TO_VECTOR('[1,2]'), TO_VECTOR('[1,3]'), COSINE) FROM emp
SELECT TO_VECTOR('[1,2]', 2, FLOAT32) FROM emp
SELECT empno FROM emp ORDER BY VECTOR_DISTANCE(TO_VECTOR('[1,2]'), TO_VECTOR('[1,3]')) FETCH APPROX FIRST 5 ROWS ONLY
SELECT TIME_BUCKET(ts, INTERVAL '5' MINUTE, TIMESTAMP '2024-01-01 00:00:00', START) FROM emp
SELECT TIME_BUCKET(ts, INTERVAL '5' MINUTE, TIMESTAMP '2024-01-01 00:00:00', END) FROM emp
SELECT FUZZY_MATCH(LEVENSHTEIN, ename, 'A') FROM emp
SELECT FUZZY_MATCH(JARO_WINKLER, ename, 'A', UNSCALED) FROM emp
SELECT PHONIC_ENCODE(DOUBLE_METAPHONE, ename) FROM emp
SELECT JSON_MERGEPATCH(doc, '{"a":2}' RETURNING CLOB) FROM emp
SELECT CAST(MULTISET(SELECT empno FROM emp) AS SYS.ODCINUMBERLIST) FROM emp
SELECT CARDINALITY(CAST(MULTISET(SELECT empno FROM emp) AS SYS.ODCINUMBERLIST)) FROM dual
SELECT TREAT(x AS XMLTYPE) FROM emp
SELECT CAST(ename AS CHARACTER VARYING(10)), CAST(ename AS NATIONAL CHARACTER VARYING(10)) FROM emp
SELECT empno FROM emp WHERE ename LIKE2 'A%' OR ename LIKE4 'A%'
SELECT empno FROM emp WHERE sal IS NAN
SELECT top FROM kw
SELECT format, replace, trim, sequence FROM kw
SELECT struct FROM kw
SELECT id FROM kw WHERE position = 1 AND timestamp IS NOT NULL AND interval > 0
SELECT k.type, k.position, k.timestamp, k.interval, k.end, k.if FROM kw k
SELECT empno limit, sal offset, sal window FROM emp
SELECT empno top, sal format, sal final, sal sort FROM emp
SELECT limit.empno FROM emp limit
SELECT top.empno FROM emp top
SELECT format.empno FROM emp format
SELECT window.empno FROM emp window
SELECT semi.empno FROM emp semi
SELECT settings.empno FROM emp settings
SELECT global.empno FROM emp global
SELECT sort.empno FROM emp sort
SELECT VALUE(e) FROM emp e
SELECT REF(e) FROM emp e
SELECT empno FROM emp WHERE x IS OF TYPE (XMLTYPE)
INSERT INTO emp (empno, ts) SELECT empno, SYSTIMESTAMP FROM emp
INSERT INTO dept (deptno, dname) VALUES (1, q'[It's]')
UPDATE emp SET ename = q'[It's]' WHERE empno = 1
DELETE FROM emp WHERE ts < SYSTIMESTAMP - INTERVAL '30' DAY
SELECT MAX(sal) KEEP (DENSE_RANK LAST ORDER BY sal) FROM emp
SELECT (ts + INTERVAL '1' DAY - ts) DAY TO SECOND FROM emp
SELECT (DATE '2024-01-02' - DATE '2024-01-01') DAY TO SECOND FROM dual
SELECT sal AS indent, MAX(sal) KEEP (DENSE_RANK LAST ORDER BY sal) FROM emp GROUP BY sal
SELECT empno FROM emp WHERE ename = Q'[abc]' OR ename = nq'[abc]'
SELECT COUNT(UNIQUE job) FROM emp
SELECT XMLAGG(XMLELEMENT(E, ename || ',')).EXTRACT('//text()') FROM emp
SELECT e.x.extract('/a').getStringVal() FROM emp e
SELECT CAST(sal AS CHAR(10 BYTE)) FROM emp
SELECT CAST(sal AS VARCHAR(10 CHAR)) FROM emp
SELECT e.empno FROM emp@remote_db e
SELECT e.empno FROM scott.emp@remote_db e
SELECT emp.sal FROM emp@r
SELECT emp.sal FROM scott.emp@r.example.com WHERE emp.empno = 1
SELECT JSON_VALUE(doc, '$.a' RETURNING VARCHAR2(10) NULL ON EMPTY DEFAULT 'x' ON ERROR) FROM emp
SELECT JSON_QUERY(doc, '$' RETURNING CLOB WITHOUT ARRAY WRAPPER NULL ON ERROR) FROM emp
SELECT JSON_EXISTS(doc, '$?(@.a == $x && @.b == $y)' PASSING sal AS "x", comm AS "y" TRUE ON ERROR) FROM emp
SELECT CAST(TO_CHAR(sal) AS VARCHAR2(10 CHAR)) || q'{a}' FROM emp
SELECT CASE WHEN sal IS NAN THEN 1 ELSE 0 END FROM emp
SELECT MAX(sal) KEEP (DENSE_RANK LAST ORDER BY hiredate NULLS FIRST, empno) - MIN(sal) KEEP (DENSE_RANK FIRST ORDER BY hiredate) FROM emp GROUP BY deptno HAVING MAX(sal) KEEP (DENSE_RANK LAST ORDER BY empno) > 1
UPDATE emp SET (sal, comm) = (DEFAULT, 1) WHERE empno = 1
UPDATE emp SET comm = DEFAULT, sal = 1 WHERE empno = 1 RETURNING sal, comm INTO :a, :b
UPDATE emp SET (sal, comm) = (SELECT MAX(sal) KEEP (DENSE_RANK LAST ORDER BY empno), 1 FROM emp) WHERE ts > SYSTIMESTAMP
MERGE INTO emp e USING (SELECT * FROM dept WHERE loc = 'A') d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = DEFAULT, e.comm = 1 WHERE d.loc = 'A' OR d.loc = 'B' DELETE WHERE e.sal < 0 OR e.sal IS NULL WHEN NOT MATCHED THEN INSERT (e.empno, e.sal) VALUES (1, DEFAULT) WHERE d.loc = 'A'
INSERT INTO dept d (deptno) VALUES (1) RETURNING d.deptno INTO :x
INSERT INTO dept (deptno, dname) SELECT deptno, ename FROM emp LOG ERRORS REJECT LIMIT UNLIMITED
INSERT ALL INTO dept (deptno, dname) VALUES (deptno, ename) INTO dept SELECT deptno, ename FROM emp WHERE sal > 1
INSERT ALL INTO dept INTO dept SELECT * FROM dept
WITH c AS (SELECT * FROM emp) SELECT * FROM c FOR UPDATE WAIT 3
SELECT e.*, (SELECT COUNT(*) FROM dept AS OF SCN 123 d WHERE d.deptno = e.deptno) FROM emp AS OF TIMESTAMP TIMESTAMP '2024-01-01 00:00:00' e JOIN dept d ON d.deptno = e.deptno
SELECT EXTRACT(DAY FROM (SYSTIMESTAMP - ts) DAY TO SECOND) * 24 + EXTRACT(HOUR FROM (SYSTIMESTAMP - ts) DAY(3) TO SECOND(0)) FROM emp
EXPLAIN PLAN FOR UPDATE emp SET sal = DEFAULT WHERE empno = 1
SELECT empno FROM emp WHERE ename = ANY ('a', 'b') OR (sal, comm) IN ((1, 2)) OR sal <= ALL (SELECT sal FROM emp)
CREATE OR REPLACE VIEW v AS SELECT deptno, MAX(sal) KEEP (DENSE_RANK LAST ORDER BY empno) m FROM emp GROUP BY deptno
CREATE TABLE t (a INTERVAL DAY(3) TO SECOND(6), b TIMESTAMP(6) WITH LOCAL TIME ZONE, c CHAR(1 BYTE), d NUMBER(*,0), e INTERVAL YEAR TO MONTH)
SELECT NVL(DBTIMEZONE, SESSIONTIMEZONE) || UID FROM emp
SELECT * FROM (SELECT empno FROM emp ORDER BY sal) limit WHERE limit.empno > 1
INSERT INTO dept (deptno) VALUES (0.1f)
INSERT INTO dept (deptno) VALUES (0.1F, 0.1d, 0.1D, 1f, 1d, .5f, 5.f, 1e3f, 1E-3D, 1.5e+3d)
SELECT 0.1f FROM dual
SELECT 1f + 2d FROM dual
SELECT 1f f FROM dual
SELECT -1f x, sal * 2d FROM emp
SELECT empno FROM emp WHERE sal > 1f AND sal < 1e3d
SELECT empno FROM emp WHERE sal BETWEEN 1f AND 2f
SELECT DECODE(sal, 1f, 2d) FROM emp
SELECT BINARY_FLOAT_NAN, BINARY_DOUBLE_INFINITY FROM emp
SELECT * FROM emp PIVOT (SUM(sal) FOR deptno IN (10f, 20d))
SELECT empno FROM emp CONNECT BY PRIOR empno = mgr AND LEVEL < 3f
UPDATE emp SET sal = sal * 1.1f WHERE empno = 1d
SELECT 1 f FROM dual
SELECT 1.5f\n  , .5d\n  FROM emp
"##;

/// 그 문장만 검사하지 않는 드문 문법
const SKIPPED: &str = r##"
SELECT SUM(sal) FILTER (WHERE sal > 1) FROM emp
SELECT SUM(sal) OVER (ORDER BY hiredate ROWS BETWEEN 1 PRECEDING AND CURRENT ROW EXCLUDE CURRENT ROW) FROM emp
SELECT JSON_TRANSFORM(doc, SET '$.a' = 2) FROM emp
SELECT JSON_TRANSFORM(doc, REMOVE '$.a') FROM emp
SELECT j.* FROM emp e, JSON_TABLE(e.doc, '$' COLUMNS a NUMBER PATH '$.a', c VARCHAR2(10) PATH '$.c') j
SELECT j.* FROM emp e, JSON_TABLE(e.doc, '$' COLUMNS (a)) j
SELECT j.* FROM emp e, JSON_TABLE(e.doc, '$' COLUMNS (b VARCHAR2(100) FORMAT JSON PATH '$.b')) j
SELECT j.* FROM emp e, JSON_TABLE(e.doc, '$' ERROR ON ERROR COLUMNS (a NUMBER PATH '$.a')) j
SELECT j.a FROM emp NESTED doc COLUMNS (a NUMBER) j
SELECT XMLSERIALIZE(CONTENT x AS CLOB) FROM emp
SELECT XMLSERIALIZE(DOCUMENT x AS CLOB INDENT SIZE = 2) FROM emp
SELECT XMLPARSE(CONTENT '<a/>') FROM emp
SELECT XMLPARSE(DOCUMENT '<a/>' WELLFORMED) FROM emp
SELECT XMLROOT(x, VERSION '1.0', STANDALONE YES) FROM emp
SELECT XMLPI(NAME "a", 'b') FROM emp
SELECT XMLQUERY('/a/b' PASSING x RETURNING CONTENT) FROM emp
SELECT XMLCAST(XMLQUERY('/a/b' PASSING x RETURNING CONTENT) AS VARCHAR2(10)) FROM emp
SELECT empno FROM emp WHERE XMLEXISTS('/a/b' PASSING x)
SELECT t.* FROM emp e, XMLTABLE('/a/b' PASSING e.x COLUMNS v VARCHAR2(10) PATH '.') t
SELECT t.* FROM emp e, XMLTABLE('/a/b' PASSING e.x COLUMNS n FOR ORDINALITY, v VARCHAR2(10) PATH '.' DEFAULT 'z') t
SELECT * FROM emp e PARTITION BY (e.job) RIGHT OUTER JOIN dept d ON e.deptno = d.deptno
SELECT * FROM emp e LEFT OUTER JOIN dept d PARTITION BY (d.loc) ON e.deptno = d.deptno
SELECT * FROM (SELECT job, deptno, sal FROM emp) PIVOT (SUM(sal) FOR deptno IN (10 d10, 20 d20))
SELECT * FROM (SELECT job, deptno, sal FROM emp) PIVOT (SUM(sal) FOR (deptno, job) IN ((10, 'A') AS a, (20, 'B') AS b))
SELECT * FROM (SELECT job, deptno, sal FROM emp) PIVOT XML (SUM(sal) FOR deptno IN (ANY))
SELECT * FROM (SELECT empno, sal, comm FROM emp) UNPIVOT INCLUDE NULLS (v FOR k IN (sal AS 'S', comm AS 'C'))
SELECT empno, k, v FROM (SELECT empno, sal, comm FROM emp) UNPIVOT (v FOR k IN (sal AS 'S', comm AS 'C'))
SELECT * FROM (SELECT empno, sal, comm, deptno, mgr FROM emp) UNPIVOT ((a, b) FOR k IN ((sal, comm) AS 'X', (deptno, mgr) AS 'Y'))
SELECT * FROM (SELECT deptno, empno, sal FROM emp) MODEL PARTITION BY (deptno) DIMENSION BY (empno) MEASURES (sal s) RULES (s[999] = 1)
SELECT deptno, n, s FROM emp MODEL PARTITION BY (deptno) DIMENSION BY (ROW_NUMBER() OVER (PARTITION BY deptno ORDER BY empno) n) MEASURES (sal s) RULES UPSERT (s[ANY] = s[CV()] * 2)
WITH FUNCTION f(p NUMBER) RETURN NUMBER IS BEGIN RETURN p; END; SELECT f(1) FROM dual
WITH FUNCTION f RETURN NUMBER IS v NUMBER; BEGIN IF 1 = 1 THEN NULL; END IF; SELECT 1 INTO v FROM dual; RETURN v; END f; SELECT f FROM dual
SELECT VERSIONS_STARTTIME, VERSIONS_ENDTIME, VERSIONS_XID, VERSIONS_OPERATION, empno FROM emp VERSIONS BETWEEN TIMESTAMP MINVALUE AND MAXVALUE
SELECT versions_startscn, versions_endscn, sal FROM emp VERSIONS BETWEEN SCN MINVALUE AND MAXVALUE WHERE empno = 1
SELECT * FROM emp VERSIONS BETWEEN TIMESTAMP SYSTIMESTAMP - INTERVAL '1' HOUR AND SYSTIMESTAMP
SELECT * FROM emp VERSIONS PERIOD FOR valid_time BETWEEN DATE '2024-01-01' AND DATE '2024-02-01'
INSERT INTO (SELECT deptno, dname FROM dept) VALUES (1, 'A')
ALTER SESSION SET NLS_DATE_FORMAT = 'YYYY-MM-DD'
ALTER SESSION SET CURRENT_SCHEMA = scott
LOCK TABLE emp IN EXCLUSIVE MODE
CREATE TABLE t (id NUMBER) TABLESPACE users
CREATE TABLE t (id NUMBER, d DATE) PARTITION BY RANGE (d) (PARTITION p1 VALUES LESS THAN (MAXVALUE))
ALTER TABLE emp ADD (c1 NUMBER, c2 VARCHAR2(10))
ALTER TABLE emp MODIFY (ename VARCHAR2(20))
ALTER INDEX ix REBUILD
CREATE UNIQUE INDEX ix ON emp (UPPER(ename)) TABLESPACE users ONLINE
CREATE OR REPLACE FORCE VIEW v AS SELECT * FROM emp WITH READ ONLY
CREATE SYNONYM s FOR scott.emp
CREATE OR REPLACE PUBLIC SYNONYM s FOR scott.emp
DROP TABLE emp CASCADE CONSTRAINTS
PURGE RECYCLEBIN
FLASHBACK TABLE emp TO BEFORE DROP
CREATE MATERIALIZED VIEW mv REFRESH FAST ON DEMAND AS SELECT * FROM emp
SELECT CLUSTER_ID(km USING *) FROM emp
ALTER SYSTEM FLUSH SHARED_POOL
ALTER TABLE emp TRUNCATE PARTITION p1
ALTER USER scott IDENTIFIED BY abc
CREATE USER scott2 IDENTIFIED BY abc
RENAME emp TO emp2
GRANT CONNECT, RESOURCE TO scott
GRANT CREATE SESSION, CREATE TABLE TO scott
REVOKE resource FROM scott
DROP USER scott
DROP USER scott CASCADE
DROP USER IF EXISTS scott CASCADE
CREATE USER scott IDENTIFIED BY "x" DEFAULT TABLESPACE users QUOTA UNLIMITED ON users
ALTER USER scott ACCOUNT UNLOCK
CREATE ROLE r NOT IDENTIFIED
CREATE ROLE r IDENTIFIED BY x
ALTER ROLE r IDENTIFIED BY x
SET CONSTRAINTS ALL DEFERRED
SET CONSTRAINT emp_fk IMMEDIATE
CREATE PROFILE p LIMIT SESSIONS_PER_USER 1
ALTER PROFILE p LIMIT SESSIONS_PER_USER 1
DROP PROFILE p
DROP PROFILE p CASCADE
CREATE TABLESPACE ts DATAFILE 'a.dbf' SIZE 10M
CREATE TEMPORARY TABLESPACE ts TEMPFILE 'a.dbf' SIZE 10M
CREATE BIGFILE TABLESPACE ts DATAFILE 'a.dbf' SIZE 10M
ALTER TABLESPACE ts ADD DATAFILE 'a.dbf' SIZE 10M
DROP TABLESPACE ts
DROP TABLESPACE ts INCLUDING CONTENTS AND DATAFILES
DROP SYNONYM s
DROP SYNONYM scott.s FORCE
DROP PUBLIC SYNONYM s
CREATE DIRECTORY d AS '/tmp'
CREATE OR REPLACE DIRECTORY d AS '/tmp'
DROP DIRECTORY d
CREATE DATABASE LINK l CONNECT TO a IDENTIFIED BY b USING 'x'
CREATE PUBLIC DATABASE LINK l USING 'x'
ALTER DATABASE LINK l CONNECT TO a IDENTIFIED BY b
DROP DATABASE LINK l.example.com
DROP PUBLIC DATABASE LINK l
CREATE OR REPLACE CONTEXT c USING p
DROP CONTEXT c
DROP LIBRARY l
DROP PACKAGE p
DROP PACKAGE BODY p
DROP TYPE t FORCE
DROP TYPE BODY t
DROP MATERIALIZED VIEW v
DROP MATERIALIZED VIEW LOG ON emp
DROP VIEW v CASCADE CONSTRAINTS
DROP INDEX i ONLINE
ALTER VIEW v COMPILE
ALTER PROCEDURE p COMPILE
ALTER FUNCTION f COMPILE
ALTER PACKAGE p COMPILE BODY
ALTER TRIGGER t ENABLE
ALTER TRIGGER t DISABLE
ALTER MATERIALIZED VIEW v REFRESH COMPLETE
ALTER DATABASE OPEN
TRUNCATE TABLE emp REUSE STORAGE
TRUNCATE TABLE emp DROP STORAGE CASCADE
GRANT READ, WRITE ON DIRECTORY d TO scott
REVOKE READ ON DIRECTORY d FROM scott
REVOKE ALL ON emp FROM scott CASCADE CONSTRAINTS
"##;

/// 지원하는 문법 안의 없는 이름, 비슷하게 생긴 잘못된 문법, 문법 단어를 이름으로 쓴 것: 쿼리와 결과가 번갈아 나온다
const ERRORS: &str = r##"
SELECT JSON_OBJECT('id':nope, 'v'::v, 'e':ename) FROM emp
    1:25-29 Unknown column 'nope'
SELECT MAX(sal) KEEP (DENSE_RANK FIRST ORDER BY nope) FROM emp
    1:49-53 Unknown column 'nope'
SELECT MAX(nope) KEEP (DENSE_RANK FIRST ORDER BY sal) OVER (PARTITION BY nope2) FROM emp
    1:12-16 Unknown column 'nope' || 1:74-79 Unknown column 'nope2'
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.nope = 1
    1:103-107 Unknown column 'nope' in table 'dept'
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.loc = 'A' DELETE WHERE e.nope < 0
    1:128-132 Unknown column 'nope' in table 'emp'
MERGE INTO emp e USING dept d ON (e.nope = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = d.nope WHEN NOT MATCHED THEN INSERT (e.empno) VALUES (d.nope3) WHERE d.nope4 = 1
    1:37-41 Unknown column 'nope' in table 'emp' || 1:93-97 Unknown column 'nope' in table 'dept' || 1:162-167 Unknown column 'nope4' in table 'dept' || 1:147-152 Unknown column 'nope3' in table 'dept'
MERGE INTO emp e USING (SELECT nope FROM dept) d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1
    1:32-36 Unknown column 'nope'
INSERT INTO dept (deptno) VALUES (1) RETURNING nope INTO :id
    1:48-52 Unknown column 'nope'
INSERT INTO dept (deptno) VALUES (1) RETURN deptno, nope INTO :id, :b
    1:53-57 Unknown column 'nope'
UPDATE emp SET sal = 1 WHERE empno = 1 RETURNING nope INTO :s
    1:50-54 Unknown column 'nope'
DELETE FROM emp WHERE empno = 1 RETURNING nope INTO :s
    1:43-47 Unknown column 'nope'
INSERT ALL INTO nosuch (deptno) VALUES (1) SELECT nope FROM emp
    1:51-55 Unknown column 'nope' || 1:17-23 Unknown table 'nosuch'
INSERT ALL WHEN sal > 100 THEN INTO dept (deptno) VALUES (empno) ELSE INTO nosuch VALUES (deptno) SELECT empno, nope, sal FROM emp
    1:113-117 Unknown column 'nope' || 1:76-82 Unknown table 'nosuch'
SELECT * FROM emp e FOR UPDATE OF e.nope WAIT 5
    1:37-41 Unknown column 'nope' in table 'emp'
SELECT e.empno FROM emp e, dept d ORDER BY e.empno FOR UPDATE OF e.sal, d.nope NOWAIT
    1:75-79 Unknown column 'nope' in table 'dept'
SELECT nope FROM emp AS OF TIMESTAMP SYSTIMESTAMP - INTERVAL '10' MINUTE e WHERE e.nope2 = 1
    1:8-12 Unknown column 'nope' || 1:84-89 Unknown column 'nope2' in table 'emp'
SELECT (SYSTIMESTAMP - nope) DAY(9) TO SECOND FROM emp
    1:24-28 Unknown column 'nope'
SELECT nope AT LOCAL FROM emp
    1:8-12 Unknown column 'nope'
SELECT CAST(nope AS INTERVAL YEAR TO MONTH), CAST(nope2 AS TIMESTAMP WITH LOCAL TIME ZONE) FROM emp
    1:13-17 Unknown column 'nope' || 1:51-56 Unknown column 'nope2'
SELECT TO_NUMBER(nope DEFAULT nope2 ON CONVERSION ERROR, nope3) FROM emp
    1:18-22 Unknown column 'nope' || 1:31-36 Unknown column 'nope2' || 1:58-63 Unknown column 'nope3'
SELECT CAST(nope AS NUMBER DEFAULT nope2 ON CONVERSION ERROR, nope3) FROM emp
    1:13-17 Unknown column 'nope' || 1:36-41 Unknown column 'nope2' || 1:63-68 Unknown column 'nope3'
SELECT VALIDATE_CONVERSION(nope AS NUMBER) FROM emp
    1:28-32 Unknown column 'nope'
SELECT JSON_VALUE(nope, '$.a' RETURNING NUMBER DEFAULT nope2 ON ERROR) FROM emp
    1:19-23 Unknown column 'nope' || 1:56-61 Unknown column 'nope2'
SELECT JSON_QUERY(nope, '$.b' WITH WRAPPER) FROM emp
    1:19-23 Unknown column 'nope'
SELECT empno FROM emp WHERE JSON_EXISTS(doc, '$?(@.a > $v)' PASSING nope AS "v")
    1:69-73 Unknown column 'nope'
SELECT JSON_OBJECT(KEY nope VALUE nope2 NULL ON NULL RETURNING CLOB) FROM emp
    1:35-40 Unknown column 'nope2'
SELECT empno FROM emp WHERE nope IS JSON
    1:29-33 Unknown column 'nope'
SELECT empno FROM emp WHERE sal > ANY (1, nope)
    1:43-47 Unknown column 'nope'
SELECT empno FROM emp WHERE nope ^= 1
    1:29-33 Unknown column 'nope'
SELECT XMLELEMENT(e, nope), XMLFOREST(nope2 AS "x"), XMLAGG(XMLELEMENT("a", ename) ORDER BY nope3) FROM emp
    1:22-26 Unknown column 'nope' || 1:39-44 Unknown column 'nope2' || 1:93-98 Unknown column 'nope3'
SELECT UNIQUE nope FROM emp
    1:15-19 Unknown column 'nope'
UPDATE emp SET sal = nope, comm = DEFAULT
    1:22-26 Unknown column 'nope'
SELECT q'[It's]', nope FROM emp
    1:19-23 Unknown column 'nope'
SELECT e.nope FROM emp e WHERE e.nope2.extract('/a').getStringVal() = 'x'
    1:10-14 Unknown column 'nope' in table 'emp' || 1:34-39 Unknown column 'nope2' in table 'emp'
EXPLAIN PLAN FOR SELECT nope FROM emp
    1:25-29 Unknown column 'nope'
EXPLAIN PLAN SET STATEMENT_ID = 'a' INTO plan_table FOR SELECT nope FROM emp
    1:64-68 Unknown column 'nope'
SELECT LAG(nope IGNORE NULLS, 1, 0) OVER (ORDER BY hiredate) FROM emp
    1:12-16 Unknown column 'nope'
SELECT nope FROM emp HAVING COUNT(nope2) > 0 GROUP BY nope
    1:8-12 Unknown column 'nope' || 1:55-59 Unknown column 'nope' || 1:35-40 Unknown column 'nope2'
SELECT VECTOR_DISTANCE(nope, sal, COSINE), VECTOR_DISTANCE(sal, sal, nope2) FROM emp
    1:24-28 Unknown column 'nope' || 1:70-75 Unknown column 'nope2'
SELECT VALUE(nope), REF(nope) FROM emp e
    1:14-18 Unknown column 'nope' || 1:25-29 Unknown column 'nope'
SELECT CURSOR(SELECT nope FROM dept) FROM emp
    1:22-26 Unknown column 'nope'
SELECT nope FROM emp@r, emp e WHERE e.nope2 = 1
    1:39-44 Unknown column 'nope2' in table 'emp'
SELECT MAX(sal) KEEP (DENSE_RANK MIDDLE ORDER BY sal) FROM emp
    1:22-23 Expected: end of statement, found: (
SELECT MAX(sal) KEEP DENSE_RANK FIRST ORDER BY sal FROM emp
    1:22-32 Expected: end of statement, found: DENSE_RANK
SELECT MAX(sal) KEEP (DENSE_RANK FIRST sal) FROM emp
    1:22-23 Expected: end of statement, found: (
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE
    1:95-100 Expected: WHEN, found: WHERE
MERGE INTO emp e USING dept d (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.loc = 'A'
    1:33-34 Expected: ), found: .
MERGE INTO emp e USING dept d ON (e.deptno = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.loc = = 'A'
    1:109-110 Expected: an expression, found: =
INSERT INTO dept (deptno) VALUES (1) RETURNING INTO :id
    1:53-54 Expected: end of statement, found: 1
INSERT INTO dept (deptno) VALUES (1) RETURNING deptno INTO
    1:55-59 Expected: end of statement, found: INTO
INSERT ALL INTO dept (deptno) VALUES (1)
    1:12-16 Expected: SELECT, VALUES, or a subquery in the query body, found: INTO
INSERT ALL INTO dept (deptno) VALUES () SELECT 1 FROM dual
    1:12-16 Expected: SELECT, VALUES, or a subquery in the query body, found: INTO
INSERT ALL INTO dept (deptno) VALUES (1) SELECT 1 FORM dual
    1:51-55 Unknown keyword 'FORM'. Did you mean FROM?
INSERT INTO dept valeus (1)
    1:18-24 Unknown keyword 'valeus'. Did you mean VALUES?
INSERT INTO dept (deptno) valeus (1)
    1:27-33 Unknown keyword 'valeus'. Did you mean VALUES?
SELECT * FROM emp FOR UPDATE WAIT
    1:30-34 Expected: end of statement, found: WAIT
SELECT * FROM emp FOR UPDATE WAIT x
    1:30-34 Expected: end of statement, found: WAIT
SELECT * FROM emp FOR UPDATE OF
    1:30-32 Expected: identifier, found: EOF
SELECT * FROM emp AS OF TIMESTAMP
    1:25-34 Expected: end of statement, found: TIMESTAMP
SELECT * FROM emp AS OF SYSTIMESTAMP
    1:25-37 Expected: end of statement, found: SYSTIMESTAMP
SELECT (a - b) DAY TO HOUR FROM emp
    1:20-22 Expected: end of statement, found: TO
SELECT q'[It's' FROM emp
    1:15-16 Unterminated string literal
SELECT q'[abc] FROM emp
    1:9-10 Unterminated string literal
SELECT CAST(sal AS NUMBER DEFAULT 0 ON CONVERSION) FROM emp
    1:27-34 Expected: ), found: DEFAULT
SELECT CAST(sal NUMBER) FROM emp
    1:17-23 Expected: AS, found: NUMBER
SELECT CAST(sal AS) FROM emp
    1:19-20 Expected: a data type name, found: )
SELECT TO_NUMBER(ename DEFAULT ON CONVERSION ERROR) FROM emp
    1:24-31 Expected: ), found: DEFAULT
SELECT JSON_VALUE(doc, '$.a' RETURNING) FROM emp
    1:30-39 Expected: ), found: RETURNING
SELECT JSON_VALUE(doc, '$.a' NULL ERROR) FROM emp
    1:30-34 Expected: ), found: NULL
SELECT JSON_VALUE(doc '$.a') FROM emp
    1:23-24 Expected: ), found: '$.a'
SELECT JSON_QUERY(doc, '$.b' WITH) FROM emp
    1:30-34 Expected: ), found: WITH
SELECT empno FROM emp WHERE sal > ANY (1, 2
    1:41-42 Expected: ), found: ,
SELECT empno FROM emp WHERE sal ^ = 
    1:35-36 Expected: an expression, found: =
SELECT XMLELEMENT("e" ename) FROM emp
    1:23-28 Expected: ), found: ename
SELECT XMLFOREST(ename AS) FROM emp
    1:24-26 Expected: ), found: AS
EXPLAIN PLAN SELECT 1 FROM dual
    1:14-20 Expected: end of statement, found: SELECT
EXPLAIN PLAN FOR SELEC 1 FROM dual
    1:18-23 Unknown keyword 'SELEC'. Did you mean SELECT?
ALTER SESION SET x = 1
    1:7-13 Expected: one of VIEW or TYPE or TABLE or INDEX or ROLE or POLICY or CONNECTOR, found: SESION
ALTER TABLE emp ADDD (c1 NUMBER)
    1:17-21 Expected: ADD, RENAME, PARTITION, SWAP, DROP, or SET TBLPROPERTIES after ALTER TABLE, found: ADDD
CREATE TABLE t (id NUMBER, nm VARCHAR2(10)
    1:42-43 Expected: ',' or ')' after column definition, found: EOF
CREATE TABLE t (tablespace NUMBER id)
    1:35-37 Expected: ',' or ')' after column definition, found: id
GRANT SELCT emp TO scott
    1:7-12 Unknown keyword 'SELCT'. Did you mean SELECT?
GRANT TO scott
    1:7-9 Expected: a privilege keyword, found: TO
SELECT model FROM emp MODEL DIMENSION BY x
    1:29-38 Expected: end of statement, found: DIMENSION
SELECT empno FROM emp PIVOT (SUM(sal) FOR deptno (10))
    1:50-51 Expected: IN, found: (
SELECT 'JSON_TRANSFORM(' FORM emp
    1:26-30 Unknown keyword 'FORM'. Did you mean FROM?
SELECT empno /* XMLTABLE( PASSING */ FORM emp
    1:38-42 Unknown keyword 'FORM'. Did you mean FROM?
SELECT empno "MODEL" FORM emp
    1:22-26 Unknown keyword 'FORM'. Did you mean FROM?
SELECT empno FROM emp LIMIT 5 5
    1:31-32 Expected: end of statement, found: 5
SELECT empno FROM emp ORDER sal
    1:23-28 Expected: end of statement, found: ORDER
SELECT empno, FROM emp limit
    1:20-23 Expected an expression, found: FROM
SELECT empno FROM emp WHERE sal >
    1:33-34 Expected: an expression, found: EOF
SELECT empno FROM emp FETCH FIRST ROWS 5 ONLY
    1:40-41 Expected: one of ONLY or WITH TIES, found: 5
WITH r AS (SELECT 1 FROM dual) SEARCH DEPTH BY id SET o SELECT * FROM r
    1:32-38 Expected: SELECT, VALUES, or a subquery in the query body, found: SEARCH
SELECT empno FROM emp HAVING GROUP BY empno
    1:36-38 Expected: end of statement, found: BY
WITH FUNCTION f RETURN NUMBER IS BEGIN RETURN 1; END;
    1:15-16 Expected: AS, found: f
SELECT model, pivot_ FROM emp
    1:8-13 Unknown column 'model' || 1:15-21 Unknown column 'pivot_'
SELECT model.nope FROM emp model
    1:14-18 Unknown column 'nope' in table 'emp'
SELECT e.versions FROM emp e
    1:10-18 Unknown column 'versions' in table 'emp'
SELECT nope AS filter FROM emp exclude
    1:8-12 Unknown column 'nope'
SELECT nope nested FROM emp
    1:8-12 Unknown column 'nope'
SELECT xmltable, nope FROM emp
    1:8-16 Unknown column 'xmltable' || 1:18-22 Unknown column 'nope'
SELECT keep, returning_, wait, scn FROM emp
    1:8-12 Unknown column 'keep' || 1:14-24 Unknown column 'returning_' || 1:26-30 Unknown column 'wait' || 1:32-35 Unknown column 'scn'
SELECT l.nope FROM emp limit, dept l
    1:10-14 Unknown column 'nope' in table 'dept'
SELECT limit.nope FROM emp limit
    1:14-18 Unknown column 'nope' in table 'emp'
SELECT 0.1 f + 1 FROM dual
    1:14-15 Expected: end of statement, found: +
INSERT INTO dept (deptno) VALUES (0.1 f)
    1:39-40 Expected: ), found: f
INSERT INTO dept (deptno) VALUES (0.1x)
    1:38-39 Expected: ), found: x
INSERT INTO dept (deptno) VALUES (0.1fd)
    1:38-40 Expected: ), found: fd
INSERT INTO dept (deptno) VALUES (0.1f 2)
    1:40-41 Expected: ), found: 2
SELECT 1f, nope FROM emp
    1:12-16 Unknown column 'nope'
DROP USER
    1:6-10 Expected: CONNECTOR, DATABASE, EXTENSION, FUNCTION, INDEX, POLICY, PROCEDURE, ROLE, SCHEMA, SECRET, SEQUENCE, STAGE, TABLE, TRIGGER, TYPE, or VIEW after DROP, found: USER
DROP USER 1
    1:6-10 Expected: CONNECTOR, DATABASE, EXTENSION, FUNCTION, INDEX, POLICY, PROCEDURE, ROLE, SCHEMA, SECRET, SEQUENCE, STAGE, TABLE, TRIGGER, TYPE, or VIEW after DROP, found: USER
DROP USER scott CASCAD
    1:6-10 Expected: CONNECTOR, DATABASE, EXTENSION, FUNCTION, INDEX, POLICY, PROCEDURE, ROLE, SCHEMA, SECRET, SEQUENCE, STAGE, TABLE, TRIGGER, TYPE, or VIEW after DROP, found: USER
DROP USR scott
    1:6-9 Expected: CONNECTOR, DATABASE, EXTENSION, FUNCTION, INDEX, POLICY, PROCEDURE, ROLE, SCHEMA, SECRET, SEQUENCE, STAGE, TABLE, TRIGGER, TYPE, or VIEW after DROP, found: USR
CREATE ROLE r IDENTIFED BY x
    1:15-24 Expected: end of statement, found: IDENTIFED
TRUNCATE TABLE emp REUSE
    1:20-25 Expected: end of statement, found: REUSE
"##;

/// Oracle 이 아닌 DB 에서 같은 문장의 결과. 이 모듈이 생기기 전과 같다 (`-` 는 표시 없음)
const OTHER_DATABASES: &str = r##"
# SELECT ts FROM emp WHERE ts < SYSTIMESTAMP
Mssql: 1:31-43 Unknown column 'SYSTIMESTAMP'
Mysql: 1:31-43 Unknown column 'SYSTIMESTAMP'
Postgres: 1:31-43 Unknown column 'SYSTIMESTAMP'
Sqlite: 1:31-43 Unknown column 'SYSTIMESTAMP'
# SELECT MAX(sal) KEEP (DENSE_RANK LAST ORDER BY sal) FROM emp
Mssql: 1:22-23 Expected: end of statement, found: (
Mysql: 1:22-23 Expected: end of statement, found: (
Postgres: 1:22-23 Expected: end of statement, found: (
Sqlite: 1:22-23 Expected: end of statement, found: (
# SELECT q'[It's]' FROM emp
Mssql: 1:16-17 Unterminated string literal
Mysql: 1:16-17 Unterminated string literal
Postgres: 1:16-17 Unterminated string literal
Sqlite: 1:16-17 Unterminated string literal
# SELECT UNIQUE job FROM emp
Mssql: 1:8-14 Unknown column 'UNIQUE'
Mysql: 1:8-14 Unknown column 'UNIQUE'
Postgres: 1:8-14 Unknown column 'UNIQUE'
Sqlite: 1:8-14 Unknown column 'UNIQUE'
# SELECT XMLELEMENT(e, ename) FROM emp
Mssql: 1:19-20 Unknown column 'e'
Mysql: 1:19-20 Unknown column 'e'
Postgres: 1:19-20 Unknown column 'e'
Sqlite: 1:19-20 Unknown column 'e'
# UPDATE emp SET sal = DEFAULT
Mssql: -
Mysql: -
Postgres: -
Sqlite: 1:22-29 Unknown column 'DEFAULT'
# UPDATE emp SET sal = 1 RETURNING sal INTO :s
Mssql: 1:38-42 Expected: end of statement, found: INTO
Mysql: 1:38-42 Expected: end of statement, found: INTO
Postgres: 1:38-42 Expected: end of statement, found: INTO
Sqlite: 1:38-42 Expected: end of statement, found: INTO
# SELECT * FROM emp FOR UPDATE WAIT 5
Mssql: 1:30-34 Expected: end of statement, found: WAIT
Mysql: 1:30-34 Expected: end of statement, found: WAIT
Postgres: 1:30-34 Expected: end of statement, found: WAIT
Sqlite: 1:30-34 Expected: end of statement, found: WAIT
# MERGE INTO emp e USING dept d ON (e.nope = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1 WHERE d.loc = 'A'
Mssql: 1:93-98 Expected: WHEN, found: WHERE
Mysql: 1:93-98 Expected: WHEN, found: WHERE
Postgres: 1:93-98 Expected: WHEN, found: WHERE
Sqlite: 1:93-98 Expected: WHEN, found: WHERE
# MERGE INTO emp e USING dept d ON (e.nope = d.deptno) WHEN MATCHED THEN UPDATE SET e.sal = 1
Mssql: -
Mysql: -
Postgres: -
Sqlite: -
# SELECT JSON_VALUE(doc, '$.a' RETURNING NUMBER) FROM emp
Mssql: -
Mysql: -
Postgres: -
Sqlite: 1:30-39 Expected: ), found: RETURNING
# SELECT * FROM emp@remote
Mssql: 1:15-25 Unknown table 'emp@remote'
Mysql: 1:15-25 Unknown table 'emp@remote'
Postgres: 1:18-19 Expected: end of statement, found: @
Sqlite: 1:18-19 Expected: end of statement, found: @
# ALTER SESSION SET x = 1
Mssql: 1:7-14 Expected: one of VIEW or TYPE or TABLE or INDEX or ROLE or POLICY or CONNECTOR, found: SESSION
Mysql: 1:7-14 Expected: one of VIEW or TYPE or TABLE or INDEX or ROLE or POLICY or CONNECTOR, found: SESSION
Postgres: 1:7-14 Expected: one of VIEW or TYPE or TABLE or INDEX or ROLE or POLICY or CONNECTOR, found: SESSION
Sqlite: 1:7-14 Expected: one of VIEW or TYPE or TABLE or INDEX or ROLE or POLICY or CONNECTOR, found: SESSION
# CREATE TABLE t (id INT) TABLESPACE users
Mssql: 1:25-35 Expected: end of statement, found: TABLESPACE
Mysql: 1:25-35 Expected: end of statement, found: TABLESPACE
Postgres: 1:25-35 Expected: end of statement, found: TABLESPACE
Sqlite: 1:25-35 Expected: end of statement, found: TABLESPACE
# SELECT 1\n/\nSELECT 2
Mssql: 3:8-9 Expected: end of statement, found: 2
Mysql: 3:8-9 Expected: end of statement, found: 2
Postgres: 3:8-9 Expected: end of statement, found: 2
Sqlite: 3:8-9 Expected: end of statement, found: 2
"##;
