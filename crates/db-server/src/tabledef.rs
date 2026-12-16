//! 테이블 정의 탭: 컬럼, 제약조건, 인덱스, 트리거, 이 테이블을 참조하는 외래 키, 테이블 정보, DDL.
//!
//! 이름(선택적으로 스키마)은 Ctrl+Q 정의 보기(describe.rs)와 같은 방식으로 찾는다: 스키마 캐시 → 시노님 → DB.
//! 각 항목은 DB 카탈로그를 직접 읽으며, 한 항목이 실패해도(권한 등) 나머지는 보여 준다 (`errors` 에 항목별 오류).
//! 카탈로그 쿼리는 DB 마다 같은 열 순서로 결과를 내도록 맞춰 두고, 묶기(제약조건·인덱스의 컬럼 목록)는 여기서 한다.

use axum::extract::{Json, State};
use db_core::{DataValue, DatabaseKind, DbConnection, DbError};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::cache;
use crate::describe::{default_schema, find_in, find_synonym, unquote, Found};
use crate::AppState;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
pub struct TableDefRequest {
    pub kind: DatabaseKind,
    pub connection_url: String,
    /// 이름 앞의 한정자 (`HR.EMP` 의 HR). 없으면 기본/현재 스키마 우선
    #[serde(default)]
    pub schema: Option<String>,
    pub name: String,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
pub struct DefColumn {
    pub position: String,
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    /// 기본 키 안에서의 순서 (기본 키 컬럼이 아니면 None)
    pub pk: Option<String>,
    pub comment: Option<String>,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
pub struct DefConstraint {
    pub name: String,
    /// PRIMARY KEY | UNIQUE | FOREIGN KEY | CHECK | (DB 고유 종류)
    pub kind: String,
    pub columns: Vec<String>,
    pub ref_table: Option<String>,
    pub ref_columns: Vec<String>,
    pub on_delete: Option<String>,
    pub condition: Option<String>,
    pub status: Option<String>,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
pub struct DefIndex {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: Option<String>,
    pub status: Option<String>,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
pub struct DefTrigger {
    pub name: String,
    /// BEFORE | AFTER | INSTEAD OF ...
    pub timing: String,
    /// INSERT OR UPDATE ...
    pub event: String,
    /// ROW | STATEMENT (모르면 빈 값)
    pub level: String,
    /// 트리거와 연계된 컬럼 (UPDATE OF 목록, 본문의 NEW./OLD. 참조 등)
    pub columns: Vec<String>,
    pub status: Option<String>,
    /// 트리거 정의 (다시 만들 수 있는 문장)
    pub body: Option<String>,
}

#[derive(Serialize, Default, Debug, Clone, PartialEq)]
pub struct DefReference {
    pub name: String,
    /// 참조하는 테이블 (`스키마.테이블`)
    pub table: String,
    pub columns: Vec<String>,
    /// 이 테이블에서 참조되는 컬럼
    pub ref_columns: Vec<String>,
    pub on_delete: Option<String>,
}

#[derive(Serialize, Default, Debug)]
pub struct TableDefinition {
    pub schema: Option<String>,
    pub name: Option<String>,
    /// TABLE | VIEW
    pub object_type: Option<String>,
    /// 시노님을 거쳐 찾았으면 `OWNER.SYNONYM`
    pub via_synonym: Option<String>,
    /// 테이블 정보 (키, 값). 키는 화면에서 번역한다 (object_type, num_rows, ...)
    pub info: Vec<(String, String)>,
    pub columns: Vec<DefColumn>,
    pub constraints: Vec<DefConstraint>,
    pub indexes: Vec<DefIndex>,
    pub triggers: Vec<DefTrigger>,
    pub referenced_by: Vec<DefReference>,
    pub ddl: Option<String>,
    /// 카탈로그에서 만든 DDL 인지 (DB 가 주는 DDL 이 아니면 true)
    pub ddl_generated: bool,
    /// DB 가 주는 DDL 을 쓰지 못한 까닭: `no_privilege` (Oracle 다른 소유자의 오브젝트, SELECT_CATALOG_ROLE 없음)
    pub ddl_note: Option<String>,
    /// 항목별 오류 (info, columns, constraints, indexes, triggers, referenced_by, ddl)
    pub errors: BTreeMap<String, String>,
    /// 테이블을 찾지 못했거나 접속하지 못함
    pub error: Option<String>,
}

type Row = Vec<Option<String>>;

fn cell(v: DataValue) -> Option<String> {
    match v {
        DataValue::Null => None,
        other => Some(other.to_display_string()),
    }
}

fn get(r: &Row, i: usize) -> Option<String> {
    r.get(i).cloned().flatten().filter(|s| !s.is_empty())
}

fn text(r: &Row, i: usize) -> String {
    get(r, i).unwrap_or_default()
}

/// 문자열 리터럴 안에 넣을 값 (작은따옴표를 겹친다. MySQL 은 역슬래시도)
fn lit(kind: DatabaseKind, s: &str) -> String {
    let s = s.replace('\'', "''");
    if kind == DatabaseKind::Mysql {
        s.replace('\\', "\\\\")
    } else {
        s
    }
}

async fn query(c: &mut dyn DbConnection, sql: &str) -> Result<(Vec<String>, Vec<Row>), DbError> {
    let r = c.execute_query(sql, &[], CancellationToken::new()).await?;
    let names = r.columns.iter().map(|m| m.name.to_lowercase()).collect();
    Ok((names, r.rows.into_iter().map(|row| row.values.into_iter().map(cell).collect()).collect()))
}

/// 항목 하나를 읽는다. 실패하면 오류를 기록하고 빈 목록
async fn section(c: &mut dyn DbConnection, errors: &mut BTreeMap<String, String>, key: &str, sql: &str) -> Vec<Row> {
    match query(c, sql).await {
        Ok((_, rows)) => rows,
        Err(e) => {
            errors.insert(key.to_string(), e.to_string());
            Vec::new()
        }
    }
}

/// 이어진 행을 key 가 같은 것끼리 묶는다 (처음 나온 순서 유지)
fn group(rows: Vec<Row>, key: impl Fn(&Row) -> String) -> Vec<Vec<Row>> {
    let mut out: Vec<(String, Vec<Row>)> = Vec::new();
    for r in rows {
        let k = key(&r);
        match out.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => v.push(r),
            None => out.push((k, vec![r])),
        }
    }
    out.into_iter().map(|(_, v)| v).collect()
}

/// 묶음에서 한 열의 값들 (중복·빈 값 제외, 순서 유지)
fn list(g: &[Row], i: usize) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for r in g {
        if let Some(s) = get(r, i) {
            if !v.contains(&s) {
                v.push(s);
            }
        }
    }
    v
}

fn yes(s: Option<String>) -> bool {
    matches!(s.as_deref().map(str::to_ascii_uppercase).as_deref(), Some("Y" | "YES" | "1" | "TRUE" | "UNIQUE"))
}

/// [position, name, type, nullable(Y/N), default, pk 순서, comment]
fn parse_columns(rows: Vec<Row>) -> Vec<DefColumn> {
    rows.into_iter()
        .map(|r| DefColumn {
            position: text(&r, 0),
            name: text(&r, 1),
            data_type: text(&r, 2),
            nullable: yes(get(&r, 3)),
            default: get(&r, 4).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            pk: get(&r, 5).filter(|s| s != "0"),
            comment: get(&r, 6),
        })
        .collect()
}

fn constraint_kind(raw: &str) -> String {
    match raw {
        "P" | "p" | "PRIMARY KEY" => "PRIMARY KEY",
        "U" | "u" | "UNIQUE" => "UNIQUE",
        "R" | "f" | "FOREIGN KEY" => "FOREIGN KEY",
        "C" | "c" | "CHECK" => "CHECK",
        "x" => "EXCLUDE",
        "t" => "TRIGGER",
        "V" => "CHECK OPTION",
        "O" => "READ ONLY",
        other => other,
    }
    .to_string()
}

fn constraint_rank(kind: &str) -> u8 {
    match kind {
        "PRIMARY KEY" => 0,
        "UNIQUE" => 1,
        "FOREIGN KEY" => 2,
        "CHECK" => 3,
        _ => 4,
    }
}

/// 삭제 규칙 코드 (PostgreSQL confdeltype) → 이름
fn delete_rule(raw: Option<String>) -> Option<String> {
    raw.map(|s| match s.as_str() {
        "a" => "NO ACTION".into(),
        "r" => "RESTRICT".into(),
        "c" => "CASCADE".into(),
        "n" => "SET NULL".into(),
        "d" => "SET DEFAULT".into(),
        _ => s.replace('_', " "),
    })
}

/// [name, type, column, ref_table, ref_column, on_delete, condition, status] (이름, 컬럼 순서로 정렬된 행)
fn parse_constraints(rows: Vec<Row>) -> Vec<DefConstraint> {
    let mut out: Vec<DefConstraint> = group(rows, |r| text(r, 0))
        .into_iter()
        .map(|g| {
            let f = &g[0];
            let kind = constraint_kind(&text(f, 1));
            let fk = kind == "FOREIGN KEY";
            DefConstraint {
                name: text(f, 0),
                columns: list(&g, 2),
                ref_table: get(f, 3).filter(|_| fk),
                ref_columns: if fk { list(&g, 4) } else { Vec::new() },
                on_delete: delete_rule(get(f, 5)).filter(|_| fk),
                condition: get(f, 6).map(|s| check_body(s.trim())),
                status: get(f, 7),
                kind,
            }
        })
        // Oracle 의 NOT NULL 은 시스템이 만든 CHECK 제약: 컬럼 목록의 널 허용 열로 이미 보인다
        .filter(|c| !(c.kind == "CHECK" && c.name.starts_with("SYS_C") && c.condition.as_deref().is_some_and(is_not_null_check)))
        .collect();
    out.sort_by_key(|c| constraint_rank(&c.kind));
    out
}

/// `"NAME" IS NOT NULL` (컬럼 하나의 NOT NULL)
fn is_not_null_check(s: &str) -> bool {
    s.to_ascii_uppercase().ends_with(" IS NOT NULL") && s.split_whitespace().count() == 4
}

/// `CHECK ((x > 0))` (PostgreSQL 정의) → `(x > 0)`
fn check_body(s: &str) -> String {
    let upper = s.to_ascii_uppercase();
    if upper.starts_with("CHECK (") && s.ends_with(')') {
        return s[7..s.len() - 1].to_string();
    }
    if upper.starts_with("CHECK (") {
        // 끝에 NOT VALID 등이 붙은 경우
        if let Some(end) = s.rfind(')') {
            return s[7..end].to_string();
        }
    }
    s.to_string()
}

/// [name, unique(Y/N), column, type, status]
fn parse_indexes(rows: Vec<Row>) -> Vec<DefIndex> {
    group(rows, |r| text(r, 0))
        .into_iter()
        .map(|g| DefIndex { name: text(&g[0], 0), unique: yes(get(&g[0], 1)), columns: list(&g, 2), index_type: get(&g[0], 3), status: get(&g[0], 4) })
        .collect()
}

/// [name, table, column, ref_column, on_delete] (테이블, 이름, 순서로 정렬된 행)
fn parse_references(rows: Vec<Row>) -> Vec<DefReference> {
    group(rows, |r| format!("{}\n{}", text(r, 1), text(r, 0)))
        .into_iter()
        .map(|g| DefReference { name: text(&g[0], 0), table: text(&g[0], 1), columns: list(&g, 2), ref_columns: list(&g, 3), on_delete: delete_rule(get(&g[0], 4)) })
        .collect()
}

/// [name, timing, event, level, column, status, body, (body 앞에 붙일 머리)]
fn parse_triggers(rows: Vec<Row>, table_columns: &[DefColumn]) -> Vec<DefTrigger> {
    group(rows, |r| text(r, 0))
        .into_iter()
        .map(|g| {
            let f = &g[0];
            let body = match (get(f, 7), get(f, 6)) {
                (Some(head), Some(b)) => Some(format!("{head}{b}")),
                (None, b) => b,
                (Some(head), None) => Some(head),
            };
            let mut columns = list(&g, 4);
            if let Some(b) = &body {
                // 문장 단위 트리거는 NEW/OLD 를 쓸 수 없다 (PostgreSQL 은 행 단위 트리거와 함수를 같이 쓸 수 있어 본문에 있어도 무시)
                for c in trigger_columns(b, table_columns, text(f, 3) != "STATEMENT") {
                    if !columns.iter().any(|x| x.eq_ignore_ascii_case(&c)) {
                        columns.push(c);
                    }
                }
            }
            DefTrigger { name: text(f, 0), timing: text(f, 1), event: text(f, 2), level: text(f, 3), columns, status: get(f, 5), body }
        })
        .collect()
}

/// 트리거 본문에서 테이블 컬럼을 쓰는 곳: `UPDATE OF a, b`, `NEW.a` / `OLD.a` / `:NEW.a`,
/// SQL Server 의 `UPDATE(a)` 와 `inserted.a` / `deleted.a`. 컬럼 순서대로. `row_level` 이 아니면 NEW/OLD 는 보지 않는다
pub fn trigger_columns(body: &str, columns: &[DefColumn], row_level: bool) -> Vec<String> {
    let pseudo = if row_level { "new|old|inserted|deleted" } else { "inserted|deleted" };
    let q = r#"["`\[]?"#;
    let qe = r#"["`\]]?"#;
    let update_of = Regex::new(r"(?is)\bupdate\s+of\s+(.+?)\s+on\s").unwrap();
    let of_list: Vec<String> = update_of
        .captures(body)
        .map(|c| c[1].split(',').map(|s| s.trim().trim_matches(|ch| ch == '"' || ch == '`' || ch == '[' || ch == ']').to_lowercase()).collect())
        .unwrap_or_default();
    columns
        .iter()
        .filter(|c| {
            let name = regex::escape(&c.name);
            let used = Regex::new(&format!(r"(?i)\b(?:{pseudo})\s*\.\s*{q}{name}{qe}(?:\W|$)"))
                .map(|re| re.is_match(body))
                .unwrap_or(false)
                || Regex::new(&format!(r"(?i)\bupdate\s*\(\s*{q}{name}{qe}\s*\)")).map(|re| re.is_match(body)).unwrap_or(false);
            used || of_list.contains(&c.name.to_lowercase())
        })
        .map(|c| c.name.clone())
        .collect()
}

/// 카탈로그 값으로 만든 DDL (DB 가 DDL 을 주지 않을 때)
fn build_ddl(kind: DatabaseKind, schema: &str, name: &str, d: &TableDefinition) -> String {
    let qn = |s: &str| match kind {
        DatabaseKind::Mysql => format!("`{}`", s.replace('`', "``")),
        DatabaseKind::Mssql => format!("[{}]", s.replace(']', "]]")),
        _ if s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !s.chars().next().is_some_and(|c| c.is_ascii_digit()) => s.to_string(),
        _ => format!("\"{}\"", s.replace('"', "\"\"")),
    };
    let cols = |v: &[String]| v.iter().map(|c| qn(c)).collect::<Vec<_>>().join(", ");
    let table = format!("{}.{}", qn(schema), qn(name));
    let mut lines: Vec<String> = d
        .columns
        .iter()
        .map(|c| {
            let mut s = format!("    {} {}", qn(&c.name), c.data_type);
            if let Some(def) = &c.default {
                let u = def.to_ascii_uppercase();
                if u.starts_with("IDENTITY") || u.starts_with("GENERATED") || u == "AUTO_INCREMENT" {
                    s.push_str(&format!(" {def}"));
                } else {
                    s.push_str(&format!(" DEFAULT {def}"));
                }
            }
            if !c.nullable {
                s.push_str(" NOT NULL");
            }
            s
        })
        .collect();
    for k in &d.constraints {
        let body = match k.kind.as_str() {
            "PRIMARY KEY" | "UNIQUE" => format!("{} ({})", k.kind, cols(&k.columns)),
            "FOREIGN KEY" => {
                let mut s = format!("FOREIGN KEY ({}) REFERENCES {} ({})", cols(&k.columns), k.ref_table.clone().unwrap_or_default(), cols(&k.ref_columns));
                if let Some(r) = k.on_delete.as_deref().filter(|r| *r != "NO ACTION" && *r != "RESTRICT") {
                    s.push_str(&format!(" ON DELETE {r}"));
                }
                s
            }
            "CHECK" => format!("CHECK ({})", k.condition.clone().unwrap_or_default()),
            _ => continue,
        };
        // 시스템이 붙인 이름(Oracle SYS_C...)은 쓰지 않는다: 다시 만들 때 DB 가 새 이름을 붙인다
        if kind == DatabaseKind::Oracle && k.name.starts_with("SYS_C") {
            lines.push(format!("    {body}"));
        } else {
            lines.push(format!("    CONSTRAINT {} {body}", qn(&k.name)));
        }
    }
    let mut out = format!("CREATE TABLE {table} (\n{}\n);", lines.join(",\n"));
    let backing: Vec<&str> = d.constraints.iter().map(|k| k.name.as_str()).collect();
    for i in d.indexes.iter().filter(|i| !backing.contains(&i.name.as_str())) {
        out.push_str(&format!("\n\nCREATE {}INDEX {} ON {table} ({});", if i.unique { "UNIQUE " } else { "" }, qn(&i.name), i.columns.join(", ")));
    }
    // 코멘트 (COMMENT ON 문이 있는 Oracle, PostgreSQL)
    if matches!(kind, DatabaseKind::Oracle | DatabaseKind::Postgres) {
        let text = |v: &str| format!("'{}'", v.replace('\'', "''"));
        if let Some((_, v)) = d.info.iter().find(|(k, _)| k == "table_comment") {
            out.push_str(&format!("\n\nCOMMENT ON TABLE {table} IS {};", text(v)));
        }
        for c in d.columns.iter().filter(|c| c.comment.is_some()) {
            out.push_str(&format!("\nCOMMENT ON COLUMN {table}.{} IS {};", qn(&c.name), text(c.comment.as_deref().unwrap_or_default())));
        }
    }
    out
}

// ---------------------------------------------------------------- DB 별 카탈로그

async fn load_oracle(c: &mut dyn DbConnection, s: &str, t: &str, d: &mut TableDefinition) {
    let k = DatabaseKind::Oracle;
    let (s, t) = (lit(k, s), lit(k, t));
    let e = &mut d.errors;
    let info = format!(
        "SELECT o.OBJECT_TYPE AS object_type, o.OWNER AS owner, t.TABLESPACE_NAME AS tablespace, t.NUM_ROWS AS num_rows, \
         TO_CHAR(t.LAST_ANALYZED, 'YYYY-MM-DD HH24:MI:SS') AS last_analyzed, TO_CHAR(o.CREATED, 'YYYY-MM-DD HH24:MI:SS') AS created, \
         TO_CHAR(o.LAST_DDL_TIME, 'YYYY-MM-DD HH24:MI:SS') AS last_ddl, o.STATUS AS status, t.PARTITIONED AS partitioned, t.TEMPORARY AS temporary, \
         m.COMMENTS AS table_comment \
         FROM ALL_OBJECTS o LEFT JOIN ALL_TABLES t ON t.OWNER = o.OWNER AND t.TABLE_NAME = o.OBJECT_NAME \
         LEFT JOIN ALL_TAB_COMMENTS m ON m.OWNER = o.OWNER AND m.TABLE_NAME = o.OBJECT_NAME \
         WHERE o.OWNER = '{s}' AND o.OBJECT_NAME = '{t}' AND o.OBJECT_TYPE IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW') \
         ORDER BY DECODE(o.OBJECT_TYPE, 'MATERIALIZED VIEW', 0, 1)"
    );
    d.info = info_rows(c, e, &info).await;
    let columns = format!(
        "SELECT c.COLUMN_ID, c.COLUMN_NAME, c.DATA_TYPE || CASE \
           WHEN c.DATA_TYPE IN ('VARCHAR2', 'NVARCHAR2', 'CHAR', 'NCHAR') THEN '(' || c.CHAR_LENGTH || CASE WHEN c.CHAR_USED = 'C' AND c.DATA_TYPE IN ('VARCHAR2', 'CHAR') THEN ' CHAR' END || ')' \
           WHEN c.DATA_TYPE IN ('RAW', 'UROWID') THEN '(' || c.DATA_LENGTH || ')' \
           WHEN c.DATA_TYPE = 'NUMBER' AND c.DATA_PRECISION IS NOT NULL THEN '(' || c.DATA_PRECISION || CASE WHEN c.DATA_SCALE > 0 THEN ',' || c.DATA_SCALE END || ')' \
           WHEN c.DATA_TYPE = 'NUMBER' AND c.DATA_SCALE = 0 THEN '(*,0)' \
           WHEN c.DATA_TYPE = 'FLOAT' AND c.DATA_PRECISION IS NOT NULL THEN '(' || c.DATA_PRECISION || ')' END, \
         c.NULLABLE, c.DATA_DEFAULT, \
         (SELECT MIN(cc.POSITION) FROM ALL_CONSTRAINTS k JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = k.OWNER AND cc.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
           WHERE k.OWNER = c.OWNER AND k.TABLE_NAME = c.TABLE_NAME AND k.CONSTRAINT_TYPE = 'P' AND cc.COLUMN_NAME = c.COLUMN_NAME), \
         m.COMMENTS \
         FROM ALL_TAB_COLUMNS c LEFT JOIN ALL_COL_COMMENTS m ON m.OWNER = c.OWNER AND m.TABLE_NAME = c.TABLE_NAME AND m.COLUMN_NAME = c.COLUMN_NAME \
         WHERE c.OWNER = '{s}' AND c.TABLE_NAME = '{t}' ORDER BY c.COLUMN_ID"
    );
    d.columns = parse_columns(section(c, e, "columns", &columns).await);
    let constraints = format!(
        "SELECT k.CONSTRAINT_NAME, k.CONSTRAINT_TYPE, cc.COLUMN_NAME, r.OWNER || '.' || r.TABLE_NAME, rc.COLUMN_NAME, \
         CASE WHEN k.CONSTRAINT_TYPE = 'R' THEN k.DELETE_RULE END, k.SEARCH_CONDITION, k.STATUS \
         FROM ALL_CONSTRAINTS k \
         LEFT JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = k.OWNER AND cc.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND cc.TABLE_NAME = k.TABLE_NAME \
         LEFT JOIN ALL_CONSTRAINTS r ON r.OWNER = k.R_OWNER AND r.CONSTRAINT_NAME = k.R_CONSTRAINT_NAME \
         LEFT JOIN ALL_CONS_COLUMNS rc ON rc.OWNER = r.OWNER AND rc.CONSTRAINT_NAME = r.CONSTRAINT_NAME AND rc.POSITION = cc.POSITION \
         WHERE k.OWNER = '{s}' AND k.TABLE_NAME = '{t}' ORDER BY k.CONSTRAINT_NAME, cc.POSITION"
    );
    d.constraints = parse_constraints(section(c, e, "constraints", &constraints).await);
    d.indexes = read_indexes(c, k, &s, &t, e).await;
    let triggers = format!(
        "SELECT g.TRIGGER_NAME, REGEXP_REPLACE(g.TRIGGER_TYPE, ' (EACH ROW|STATEMENT|EVENT)$', ''), g.TRIGGERING_EVENT, \
         CASE WHEN g.TRIGGER_TYPE LIKE '%EACH ROW' THEN 'ROW' WHEN g.TRIGGER_TYPE LIKE '%STATEMENT' THEN 'STATEMENT' END, \
         tc.COLUMN_NAME, g.STATUS, g.TRIGGER_BODY, \
         'CREATE OR REPLACE TRIGGER ' || g.DESCRIPTION || CASE WHEN g.WHEN_CLAUSE IS NOT NULL THEN 'WHEN (' || g.WHEN_CLAUSE || ')' || CHR(10) END \
         FROM ALL_TRIGGERS g LEFT JOIN ALL_TRIGGER_COLS tc ON tc.TRIGGER_OWNER = g.OWNER AND tc.TRIGGER_NAME = g.TRIGGER_NAME \
           AND tc.TABLE_OWNER = g.TABLE_OWNER AND tc.TABLE_NAME = g.TABLE_NAME \
         WHERE g.TABLE_OWNER = '{s}' AND g.TABLE_NAME = '{t}' ORDER BY g.TRIGGER_NAME"
    );
    d.triggers = parse_triggers(section(c, e, "triggers", &triggers).await, &d.columns);
    let refs = format!(
        "SELECT k.CONSTRAINT_NAME, k.OWNER || '.' || k.TABLE_NAME, cc.COLUMN_NAME, rc.COLUMN_NAME, k.DELETE_RULE \
         FROM ALL_CONSTRAINTS k \
         JOIN ALL_CONSTRAINTS r ON r.OWNER = k.R_OWNER AND r.CONSTRAINT_NAME = k.R_CONSTRAINT_NAME \
         JOIN ALL_CONS_COLUMNS cc ON cc.OWNER = k.OWNER AND cc.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
         JOIN ALL_CONS_COLUMNS rc ON rc.OWNER = r.OWNER AND rc.CONSTRAINT_NAME = r.CONSTRAINT_NAME AND rc.POSITION = cc.POSITION \
         WHERE k.CONSTRAINT_TYPE = 'R' AND r.OWNER = '{s}' AND r.TABLE_NAME = '{t}' \
         ORDER BY k.OWNER, k.TABLE_NAME, k.CONSTRAINT_NAME, cc.POSITION"
    );
    d.referenced_by = parse_references(section(c, e, "referenced_by", &refs).await);

    // DDL: DBMS_METADATA (저장소 속성은 빼고 문장 끝에 ; 를 붙인다). 권한이 없으면 카탈로그로 만든다
    let _ = c
        .execute_statement(
            "BEGIN DBMS_METADATA.SET_TRANSFORM_PARAM(DBMS_METADATA.SESSION_TRANSFORM, 'SEGMENT_ATTRIBUTES', FALSE); \
             DBMS_METADATA.SET_TRANSFORM_PARAM(DBMS_METADATA.SESSION_TRANSFORM, 'SQLTERMINATOR', TRUE); END;",
            &[],
            CancellationToken::new(),
        )
        .await;
    let what = if d.object_type.as_deref() == Some("VIEW") { "VIEW" } else { "TABLE" };
    match query(c, &format!("SELECT DBMS_METADATA.GET_DDL('{what}', '{t}', '{s}') FROM DUAL")).await {
        Ok((_, rows)) if rows.first().and_then(|r| get(r, 0)).is_some() => {
            let mut ddl = rows[0][0].clone().unwrap_or_default().trim().to_string();
            for dep in ["INDEX", "COMMENT"] {
                if let Ok((_, r)) = query(c, &format!("SELECT DBMS_METADATA.GET_DEPENDENT_DDL('{dep}', '{t}', '{s}') FROM DUAL")).await {
                    if let Some(x) = r.first().and_then(|r| get(r, 0)) {
                        ddl.push_str("\n\n");
                        ddl.push_str(x.trim());
                    }
                }
            }
            d.ddl = Some(ddl);
        }
        Ok(_) => {}
        // ORA-31603: 다른 소유자(시노님으로 연 테이블 등)의 오브젝트는 SELECT_CATALOG_ROLE 이 없으면 DBMS_METADATA 로 읽지 못한다.
        // 오류로 보이지 않고 원 소유자의 카탈로그로 만든다 (테이블은 table_definition 에서, 뷰는 ALL_VIEWS 의 정의로)
        Err(err) if err.to_string().contains("ORA-31603") => {
            d.ddl_note = Some("no_privilege".into());
            if what == "VIEW" {
                let sql = format!("SELECT TEXT FROM ALL_VIEWS WHERE OWNER = '{s}' AND VIEW_NAME = '{t}'");
                if let Ok((_, rows)) = query(c, &sql).await {
                    if let Some(text) = rows.first().and_then(|r| get(r, 0)) {
                        let q = |x: &str| format!("\"{}\"", x.replace("''", "'").replace('"', "\"\""));
                        d.ddl = Some(format!("CREATE OR REPLACE VIEW {}.{} AS\n{};", q(&s), q(&t), text.trim_end()));
                        d.ddl_generated = true;
                    }
                }
            }
        }
        Err(err) => {
            d.errors.insert("ddl".into(), err.to_string());
        }
    }
}

async fn load_postgres(c: &mut dyn DbConnection, s: &str, t: &str, d: &mut TableDefinition) {
    let k = DatabaseKind::Postgres;
    let (s, t) = (lit(k, s), lit(k, t));
    let rel = format!("JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{s}' AND c.relname = '{t}'");
    let e = &mut d.errors;
    let info = format!(
        "SELECT CASE c.relkind WHEN 'r' THEN 'TABLE' WHEN 'p' THEN 'PARTITIONED TABLE' WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' \
           WHEN 'f' THEN 'FOREIGN TABLE' ELSE c.relkind::text END AS object_type, \
         pg_get_userbyid(c.relowner) AS owner, COALESCE(ts.spcname, 'pg_default') AS tablespace, CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint END AS num_rows, \
         pg_size_pretty(pg_total_relation_size(c.oid)) AS total_size, \
         (SELECT GREATEST(st.last_analyze, st.last_autoanalyze)::text FROM pg_stat_all_tables st WHERE st.relid = c.oid) AS last_analyzed, \
         obj_description(c.oid, 'pg_class') AS table_comment \
         FROM pg_class c LEFT JOIN pg_tablespace ts ON ts.oid = c.reltablespace {rel} AND c.relkind IN ('r', 'p', 'v', 'm', 'f')"
    );
    d.info = info_rows(c, e, &info).await;
    let columns = format!(
        "SELECT a.attnum, a.attname, format_type(a.atttypid, a.atttypmod), CASE WHEN a.attnotnull THEN 'N' ELSE 'Y' END, \
         pg_get_expr(dd.adbin, dd.adrelid), \
         (SELECT array_position(k.conkey, a.attnum) FROM pg_constraint k WHERE k.conrelid = c.oid AND k.contype = 'p'), \
         col_description(c.oid, a.attnum) \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid LEFT JOIN pg_attrdef dd ON dd.adrelid = a.attrelid AND dd.adnum = a.attnum \
         {rel} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
    );
    d.columns = parse_columns(section(c, e, "columns", &columns).await);
    let constraints = format!(
        "SELECT k.conname, k.contype::text, a.attname, fn.nspname || '.' || fc.relname, fa.attname, \
         CASE WHEN k.contype = 'f' THEN k.confdeltype::text END, \
         CASE WHEN k.contype IN ('c', 'x') THEN pg_get_constraintdef(k.oid) END, \
         CASE WHEN k.convalidated THEN 'ENABLED' ELSE 'NOT VALIDATED' END \
         FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid \
         LEFT JOIN LATERAL unnest(k.conkey) WITH ORDINALITY AS ck(attnum, ord) ON true \
         LEFT JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = ck.attnum \
         LEFT JOIN pg_class fc ON fc.oid = k.confrelid LEFT JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
         LEFT JOIN pg_attribute fa ON fa.attrelid = k.confrelid AND fa.attnum = k.confkey[ck.ord] \
         {rel} AND k.contype <> 'n' ORDER BY k.conname, ck.ord"
    );
    d.constraints = parse_constraints(section(c, e, "constraints", &constraints).await);
    d.indexes = read_indexes(c, k, &s, &t, e).await;
    let triggers = format!(
        "SELECT g.tgname, CASE WHEN g.tgtype::int & 2 = 2 THEN 'BEFORE' WHEN g.tgtype::int & 64 = 64 THEN 'INSTEAD OF' ELSE 'AFTER' END, \
         concat_ws(' OR ', CASE WHEN g.tgtype::int & 4 = 4 THEN 'INSERT' END, CASE WHEN g.tgtype::int & 16 = 16 THEN 'UPDATE' END, \
           CASE WHEN g.tgtype::int & 8 = 8 THEN 'DELETE' END, CASE WHEN g.tgtype::int & 32 = 32 THEN 'TRUNCATE' END), \
         CASE WHEN g.tgtype::int & 1 = 1 THEN 'ROW' ELSE 'STATEMENT' END, a.attname, \
         CASE g.tgenabled WHEN 'D' THEN 'DISABLED' ELSE 'ENABLED' END, \
         pg_get_triggerdef(g.oid, true) || ';' || chr(10) || chr(10) || pg_get_functiondef(g.tgfoid) \
         FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid \
         LEFT JOIN LATERAL unnest(g.tgattr::int2[]) AS ta(attnum) ON true LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = ta.attnum \
         {rel} AND NOT g.tgisinternal ORDER BY g.tgname"
    );
    d.triggers = parse_triggers(section(c, e, "triggers", &triggers).await, &d.columns);
    let refs = format!(
        "SELECT k.conname, n.nspname || '.' || c.relname, a.attname, fa.attname, k.confdeltype::text \
         FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_class fc ON fc.oid = k.confrelid JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
         CROSS JOIN LATERAL unnest(k.conkey) WITH ORDINALITY AS ck(attnum, ord) \
         JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = ck.attnum \
         JOIN pg_attribute fa ON fa.attrelid = k.confrelid AND fa.attnum = k.confkey[ck.ord] \
         WHERE k.contype = 'f' AND fn.nspname = '{s}' AND fc.relname = '{t}' ORDER BY 2, 1, ck.ord"
    );
    d.referenced_by = parse_references(section(c, e, "referenced_by", &refs).await);
    if d.object_type.as_deref() == Some("VIEW") {
        let sql = format!("SELECT 'CREATE OR REPLACE VIEW ' || quote_ident(n.nspname) || '.' || quote_ident(c.relname) || ' AS' || chr(10) || pg_get_viewdef(c.oid, true) FROM pg_class c {rel}");
        single_ddl(c, d, &sql).await;
    }
}

async fn load_mysql(c: &mut dyn DbConnection, s: &str, t: &str, d: &mut TableDefinition) {
    let k = DatabaseKind::Mysql;
    let (rs, rt) = (s, t);
    let (s, t) = (lit(k, s), lit(k, t));
    let e = &mut d.errors;
    let info = format!(
        "SELECT TABLE_TYPE AS object_type, ENGINE AS engine, TABLE_ROWS AS num_rows, DATA_LENGTH + INDEX_LENGTH AS total_bytes, \
         AUTO_INCREMENT AS auto_increment, TABLE_COLLATION AS collation, CAST(CREATE_TIME AS CHAR) AS created, CAST(UPDATE_TIME AS CHAR) AS updated, \
         CASE WHEN TABLE_TYPE = 'VIEW' THEN NULL ELSE TABLE_COMMENT END AS table_comment \
         FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{s}' AND TABLE_NAME = '{t}'"
    );
    d.info = info_rows(c, e, &info).await;
    let columns = format!(
        "SELECT c.ORDINAL_POSITION, c.COLUMN_NAME, c.COLUMN_TYPE, CASE c.IS_NULLABLE WHEN 'YES' THEN 'Y' ELSE 'N' END, \
         TRIM(CONCAT(COALESCE(c.COLUMN_DEFAULT, ''), ' ', COALESCE(c.EXTRA, ''))), \
         (SELECT k.ORDINAL_POSITION FROM information_schema.KEY_COLUMN_USAGE k WHERE k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME \
           AND k.CONSTRAINT_NAME = 'PRIMARY' AND k.COLUMN_NAME = c.COLUMN_NAME), \
         c.COLUMN_COMMENT \
         FROM information_schema.COLUMNS c WHERE c.TABLE_SCHEMA = '{s}' AND c.TABLE_NAME = '{t}' ORDER BY c.ORDINAL_POSITION"
    );
    d.columns = parse_columns(section(c, e, "columns", &columns).await);
    let constraints = format!(
        "SELECT tc.CONSTRAINT_NAME, tc.CONSTRAINT_TYPE, k.COLUMN_NAME, CONCAT(k.REFERENCED_TABLE_SCHEMA, '.', k.REFERENCED_TABLE_NAME), \
         k.REFERENCED_COLUMN_NAME, rc.DELETE_RULE, NULL, NULL \
         FROM information_schema.TABLE_CONSTRAINTS tc \
         LEFT JOIN information_schema.KEY_COLUMN_USAGE k ON k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME AND k.TABLE_NAME = tc.TABLE_NAME \
         LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS rc ON rc.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND rc.CONSTRAINT_NAME = tc.CONSTRAINT_NAME AND rc.TABLE_NAME = tc.TABLE_NAME \
         WHERE tc.TABLE_SCHEMA = '{s}' AND tc.TABLE_NAME = '{t}' ORDER BY tc.CONSTRAINT_NAME, k.ORDINAL_POSITION"
    );
    d.constraints = parse_constraints(section(c, e, "constraints", &constraints).await);
    // CHECK 조건 (MySQL 8.0.16+, MariaDB 10.2+). 없는 버전이면 조건 없이 둔다
    if d.constraints.iter().any(|x| x.kind == "CHECK") {
        if let Ok((_, rows)) = query(c, &format!("SELECT CONSTRAINT_NAME, CHECK_CLAUSE FROM information_schema.CHECK_CONSTRAINTS WHERE CONSTRAINT_SCHEMA = '{s}'")).await {
            for x in d.constraints.iter_mut().filter(|x| x.kind == "CHECK") {
                x.condition = rows.iter().find(|r| get(r, 0).as_deref() == Some(x.name.as_str())).and_then(|r| get(r, 1));
            }
        }
    }
    let e = &mut d.errors;
    d.indexes = read_indexes(c, k, &s, &t, e).await;
    let triggers = format!(
        "SELECT TRIGGER_NAME, ACTION_TIMING, EVENT_MANIPULATION, ACTION_ORIENTATION, NULL, 'ENABLED', ACTION_STATEMENT, \
         CONCAT('CREATE TRIGGER `', TRIGGER_NAME, '` ', ACTION_TIMING, ' ', EVENT_MANIPULATION, ' ON `', EVENT_OBJECT_TABLE, '` FOR EACH ', ACTION_ORIENTATION, CHAR(10)) \
         FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA = '{s}' AND EVENT_OBJECT_TABLE = '{t}' ORDER BY TRIGGER_NAME"
    );
    d.triggers = parse_triggers(section(c, e, "triggers", &triggers).await, &d.columns);
    let e = &mut d.errors;
    let refs = format!(
        "SELECT k.CONSTRAINT_NAME, CONCAT(k.TABLE_SCHEMA, '.', k.TABLE_NAME), k.COLUMN_NAME, k.REFERENCED_COLUMN_NAME, rc.DELETE_RULE \
         FROM information_schema.KEY_COLUMN_USAGE k \
         LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS rc ON rc.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND rc.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND rc.TABLE_NAME = k.TABLE_NAME \
         WHERE k.REFERENCED_TABLE_SCHEMA = '{s}' AND k.REFERENCED_TABLE_NAME = '{t}' ORDER BY 2, 1, k.ORDINAL_POSITION"
    );
    d.referenced_by = parse_references(section(c, e, "referenced_by", &refs).await);
    let q = |x: &str| format!("`{}`", x.replace('`', "``"));
    match query(c, &format!("SHOW CREATE TABLE {}.{}", q(rs), q(rt))).await {
        Ok((_, rows)) => d.ddl = rows.first().and_then(|r| get(r, 1)).map(|x| format!("{x};")),
        Err(err) => {
            d.errors.insert("ddl".into(), err.to_string());
        }
    }
}

async fn load_mssql(c: &mut dyn DbConnection, s: &str, t: &str, d: &mut TableDefinition) {
    let k = DatabaseKind::Mssql;
    let br = |x: &str| format!("[{}]", x.replace(']', "]]"));
    let oid = format!("OBJECT_ID(N'{}')", lit(k, &format!("{}.{}", br(s), br(t))));
    let e = &mut d.errors;
    let info = format!(
        "SELECT o.type_desc AS object_type, \
         (SELECT SUM(p.rows) FROM sys.partitions p WHERE p.object_id = o.object_id AND p.index_id IN (0, 1)) AS num_rows, \
         CONVERT(varchar(30), o.create_date, 120) AS created, CONVERT(varchar(30), o.modify_date, 120) AS updated, \
         (SELECT CAST(ep.value AS nvarchar(4000)) FROM sys.extended_properties ep WHERE ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.class = 1 \
           AND ep.name = 'MS_Description') AS table_comment \
         FROM sys.objects o WHERE o.object_id = {oid}"
    );
    d.info = info_rows(c, e, &info).await;
    let columns = format!(
        "SELECT c.column_id, c.name, \
         CASE WHEN ty.name IN ('varchar', 'char', 'varbinary', 'binary') THEN ty.name + '(' + CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length AS varchar(10)) END + ')' \
           WHEN ty.name IN ('nvarchar', 'nchar') THEN ty.name + '(' + CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length / 2 AS varchar(10)) END + ')' \
           WHEN ty.name IN ('decimal', 'numeric') THEN ty.name + '(' + CAST(c.precision AS varchar(10)) + ',' + CAST(c.scale AS varchar(10)) + ')' \
           WHEN ty.name IN ('datetime2', 'time', 'datetimeoffset') THEN ty.name + '(' + CAST(c.scale AS varchar(10)) + ')' \
           ELSE ty.name END, \
         CASE WHEN c.is_nullable = 1 THEN 'Y' ELSE 'N' END, \
         CASE WHEN c.is_identity = 1 THEN 'IDENTITY(' + CAST(ic.seed_value AS varchar(30)) + ',' + CAST(ic.increment_value AS varchar(30)) + ')' \
           WHEN c.is_computed = 1 THEN 'AS ' + cc.definition ELSE dc.definition END, \
         (SELECT ixc.key_ordinal FROM sys.indexes ix JOIN sys.index_columns ixc ON ixc.object_id = ix.object_id AND ixc.index_id = ix.index_id \
           WHERE ix.object_id = c.object_id AND ix.is_primary_key = 1 AND ixc.column_id = c.column_id), \
         CAST(ep.value AS nvarchar(4000)) \
         FROM sys.columns c JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
         LEFT JOIN sys.default_constraints dc ON dc.object_id = c.default_object_id \
         LEFT JOIN sys.identity_columns ic ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
         LEFT JOIN sys.computed_columns cc ON cc.object_id = c.object_id AND cc.column_id = c.column_id \
         LEFT JOIN sys.extended_properties ep ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.class = 1 AND ep.name = 'MS_Description' \
         WHERE c.object_id = {oid} ORDER BY c.column_id"
    );
    d.columns = parse_columns(section(c, e, "columns", &columns).await);
    let constraints = format!(
        "SELECT kc.name, CASE kc.type WHEN 'PK' THEN 'P' ELSE 'U' END, col.name, NULL, NULL, NULL, NULL, 'ENABLED', ic.key_ordinal AS ord \
         FROM sys.key_constraints kc JOIN sys.index_columns ic ON ic.object_id = kc.parent_object_id AND ic.index_id = kc.unique_index_id \
         JOIN sys.columns col ON col.object_id = ic.object_id AND col.column_id = ic.column_id WHERE kc.parent_object_id = {oid} \
         UNION ALL \
         SELECT fk.name, 'R', pc.name, SCHEMA_NAME(rt.schema_id) + '.' + rt.name, rc.name, fk.delete_referential_action_desc, NULL, \
         CASE WHEN fk.is_disabled = 1 THEN 'DISABLED' ELSE 'ENABLED' END, fkc.constraint_column_id \
         FROM sys.foreign_keys fk JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
         JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
         JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
         JOIN sys.objects rt ON rt.object_id = fk.referenced_object_id WHERE fk.parent_object_id = {oid} \
         UNION ALL \
         SELECT ck.name, 'C', col.name, NULL, NULL, NULL, ck.definition, CASE WHEN ck.is_disabled = 1 THEN 'DISABLED' ELSE 'ENABLED' END, 1 \
         FROM sys.check_constraints ck LEFT JOIN sys.columns col ON col.object_id = ck.parent_object_id AND col.column_id = ck.parent_column_id \
         WHERE ck.parent_object_id = {oid} \
         ORDER BY 1, 9"
    );
    d.constraints = parse_constraints(section(c, e, "constraints", &constraints).await);
    d.indexes = read_indexes(c, k, s, t, e).await;
    let triggers = format!(
        "SELECT tr.name, CASE WHEN tr.is_instead_of_trigger = 1 THEN 'INSTEAD OF' ELSE 'AFTER' END, \
         STUFF((SELECT ' OR ' + te.type_desc FROM sys.trigger_events te WHERE te.object_id = tr.object_id FOR XML PATH('')), 1, 4, ''), \
         'STATEMENT', NULL, CASE WHEN tr.is_disabled = 1 THEN 'DISABLED' ELSE 'ENABLED' END, OBJECT_DEFINITION(tr.object_id) \
         FROM sys.triggers tr WHERE tr.parent_id = {oid} ORDER BY tr.name"
    );
    d.triggers = parse_triggers(section(c, e, "triggers", &triggers).await, &d.columns);
    let e = &mut d.errors;
    let refs = format!(
        "SELECT fk.name, SCHEMA_NAME(pt.schema_id) + '.' + pt.name, pc.name, rc.name, fk.delete_referential_action_desc \
         FROM sys.foreign_keys fk JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
         JOIN sys.objects pt ON pt.object_id = fk.parent_object_id \
         JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
         JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
         WHERE fk.referenced_object_id = {oid} ORDER BY 2, 1, fkc.constraint_column_id"
    );
    d.referenced_by = parse_references(section(c, e, "referenced_by", &refs).await);
    if d.object_type.as_deref() == Some("VIEW") {
        single_ddl(c, d, &format!("SELECT OBJECT_DEFINITION({oid})")).await;
    }
}

async fn load_sqlite(c: &mut dyn DbConnection, s: &str, t: &str, d: &mut TableDefinition) {
    let k = DatabaseKind::Sqlite;
    let (ls, lt) = (lit(k, s), lit(k, t));
    let master = format!("\"{}\".sqlite_master", s.replace('"', "\"\""));
    let e = &mut d.errors;
    d.info = info_rows(c, e, &format!("SELECT upper(type) AS object_type FROM {master} WHERE name = '{lt}' AND type IN ('table', 'view')")).await;
    let columns = format!(
        "SELECT cid + 1, name, type, CASE WHEN \"notnull\" = 1 THEN 'N' ELSE 'Y' END, dflt_value, NULLIF(pk, 0), NULL \
         FROM pragma_table_info('{lt}', '{ls}') ORDER BY cid"
    );
    d.columns = parse_columns(section(c, e, "columns", &columns).await);
    // 기본 키(컬럼 목록), UNIQUE(인덱스 origin = 'u'), 외래 키. CHECK 는 DDL 에서 본다
    let constraints = format!(
        "SELECT 'PRIMARY KEY', 'P', name, NULL, NULL, NULL, NULL, NULL, pk FROM pragma_table_info('{lt}', '{ls}') WHERE pk > 0 \
         UNION ALL \
         SELECT il.name, 'U', ii.name, NULL, NULL, NULL, NULL, NULL, ii.seqno FROM pragma_index_list('{lt}', '{ls}') il \
           JOIN pragma_index_info(il.name, '{ls}') ii WHERE il.origin = 'u' \
         UNION ALL \
         SELECT 'FK #' || f.id, 'R', f.\"from\", f.\"table\", f.\"to\", f.on_delete, NULL, NULL, f.seq FROM pragma_foreign_key_list('{lt}', '{ls}') f \
         ORDER BY 1, 9"
    );
    d.constraints = parse_constraints(section(c, e, "constraints", &constraints).await);
    d.indexes = read_indexes(c, k, s, t, e).await;
    let trig = section(c, e, "triggers", &format!("SELECT name, sql FROM {master} WHERE type = 'trigger' AND tbl_name = '{lt}' ORDER BY name")).await;
    let rows: Vec<Row> = trig
        .into_iter()
        .map(|r| {
            let sql = text(&r, 1);
            let (timing, event) = sqlite_trigger_head(&sql);
            vec![get(&r, 0), Some(timing), Some(event), Some("ROW".into()), None, None, Some(sql)]
        })
        .collect();
    d.triggers = parse_triggers(rows, &d.columns);
    let e = &mut d.errors;
    let refs = format!(
        "SELECT 'FK #' || f.id, m.name, f.\"from\", COALESCE(f.\"to\", ''), f.on_delete FROM {master} m JOIN pragma_foreign_key_list(m.name, '{ls}') f \
         WHERE m.type = 'table' AND f.\"table\" = '{lt}' COLLATE NOCASE ORDER BY m.name, f.id, f.seq"
    );
    d.referenced_by = parse_references(section(c, e, "referenced_by", &refs).await);
    // DDL: 테이블, 인덱스, 트리거 정의 (sqlite_master 에 저장된 원문)
    match query(c, &format!("SELECT sql FROM {master} WHERE tbl_name = '{lt}' AND sql IS NOT NULL ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'view' THEN 0 WHEN 'index' THEN 1 ELSE 2 END, name")).await {
        Ok((_, rows)) => {
            let parts: Vec<String> = rows.iter().filter_map(|r| get(r, 0)).map(|x| format!("{};", x.trim_end_matches(';'))).collect();
            d.ddl = (!parts.is_empty()).then(|| parts.join("\n\n"));
        }
        Err(err) => {
            d.errors.insert("ddl".into(), err.to_string());
        }
    }
}

/// 인덱스 목록. 실패하면 errors 의 `indexes` 에 기록하고 빈 목록.
/// Oracle·PostgreSQL·MySQL 은 스키마·이름을 문자열 리터럴용으로 바꾼 값(lit), SQL Server·SQLite 는 원래 이름을 받는다
async fn read_indexes(c: &mut dyn DbConnection, kind: DatabaseKind, s: &str, t: &str, e: &mut BTreeMap<String, String>) -> Vec<DefIndex> {
    match kind {
        DatabaseKind::Oracle => {
            let indexes = format!(
                "SELECT i.INDEX_NAME, i.UNIQUENESS, ic.COLUMN_NAME, i.INDEX_TYPE, i.STATUS, ic.DESCEND, x.COLUMN_EXPRESSION \
                 FROM ALL_INDEXES i JOIN ALL_IND_COLUMNS ic ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME \
                 LEFT JOIN ALL_IND_EXPRESSIONS x ON x.INDEX_OWNER = ic.INDEX_OWNER AND x.INDEX_NAME = ic.INDEX_NAME AND x.COLUMN_POSITION = ic.COLUMN_POSITION \
                 WHERE i.TABLE_OWNER = '{s}' AND i.TABLE_NAME = '{t}' ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION"
            );
            // 함수 기반·내림차순 인덱스의 컬럼은 숨은 컬럼(SYS_NC...$)이다: 식(LONG 이라 SQL 에서 잇지 못함)으로 바꾼다
            let rows = section(c, e, "indexes", &indexes)
                .await
                .into_iter()
                .map(|mut r| {
                    let col = oracle_index_column(get(&r, 2), get(&r, 6), get(&r, 5).as_deref() == Some("DESC"));
                    r[2] = Some(col);
                    r
                })
                .collect();
            parse_indexes(rows)
        }
        DatabaseKind::Postgres => {
            let indexes = format!(
                "SELECT ic.relname, CASE WHEN i.indisunique THEN 'Y' ELSE 'N' END, \
                 COALESCE(a.attname, pg_get_indexdef(i.indexrelid, k.ord::int, true)) || CASE WHEN (i.indoption::int2[])[k.ord - 1] & 1 = 1 THEN ' DESC' ELSE '' END, am.amname, CASE WHEN i.indisvalid THEN 'VALID' ELSE 'INVALID' END \
                 FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid JOIN pg_class c ON c.oid = i.indrelid JOIN pg_am am ON am.oid = ic.relam \
                 CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
                 LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum AND k.attnum <> 0 \
                 JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{s}' AND c.relname = '{t}' ORDER BY ic.relname, k.ord"
            );
            parse_indexes(section(c, e, "indexes", &indexes).await)
        }
        DatabaseKind::Mysql => {
            // 함수 인덱스의 식은 STATISTICS.EXPRESSION (MySQL 8.0.13+). 그 열이 없는 버전(MariaDB 등)은 (expression) 으로 둔다
            let indexes = |expr: &str| {
                format!(
                    "SELECT INDEX_NAME, CASE WHEN NON_UNIQUE = 0 THEN 'Y' ELSE 'N' END, \
                     CONCAT(COALESCE(COLUMN_NAME, {expr}, '(expression)'), CASE WHEN COLLATION = 'D' THEN ' DESC' ELSE '' END), INDEX_TYPE, NULL \
                     FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = '{s}' AND TABLE_NAME = '{t}' ORDER BY INDEX_NAME, SEQ_IN_INDEX"
                )
            };
            let rows = match query(c, &indexes("CONCAT('(', EXPRESSION, ')')")).await {
                Ok((_, rows)) => rows,
                Err(_) => section(c, e, "indexes", &indexes("NULL")).await,
            };
            parse_indexes(rows)
        }
        DatabaseKind::Mssql => {
            let oid = mssql_oid(s, t);
            let indexes = format!(
                "SELECT ix.name, CASE WHEN ix.is_unique = 1 THEN 'Y' ELSE 'N' END, col.name + CASE WHEN ic.is_descending_key = 1 THEN ' DESC' ELSE '' END, \
                 ix.type_desc, CASE WHEN ix.is_disabled = 1 THEN 'DISABLED' ELSE 'VALID' END \
                 FROM sys.indexes ix JOIN sys.index_columns ic ON ic.object_id = ix.object_id AND ic.index_id = ix.index_id \
                 JOIN sys.columns col ON col.object_id = ic.object_id AND col.column_id = ic.column_id \
                 WHERE ix.object_id = {oid} AND ix.index_id > 0 AND ic.is_included_column = 0 ORDER BY ix.name, ic.key_ordinal"
            );
            parse_indexes(section(c, e, "indexes", &indexes).await)
        }
        DatabaseKind::Sqlite => {
            let (ls, lt) = (lit(kind, s), lit(kind, t));
            let indexes = format!(
                "SELECT il.name, CASE il.\"unique\" WHEN 1 THEN 'Y' ELSE 'N' END, COALESCE(ii.name, '(expression)') || CASE ii.\"desc\" WHEN 1 THEN ' DESC' ELSE '' END, \
                 CASE il.origin WHEN 'pk' THEN 'PRIMARY KEY' WHEN 'u' THEN 'UNIQUE' ELSE 'INDEX' END, CASE il.partial WHEN 1 THEN 'PARTIAL' END \
                 FROM pragma_index_list('{lt}', '{ls}') il JOIN pragma_index_xinfo(il.name, '{ls}') ii WHERE ii.key = 1 ORDER BY il.name, ii.seqno"
            );
            parse_indexes(section(c, e, "indexes", &indexes).await)
        }
        #[allow(unreachable_patterns)]
        _ => Vec::new(),
    }
}

/// SQL Server 오브젝트 id 식 (`OBJECT_ID(N'[s].[t]')`)
fn mssql_oid(s: &str, t: &str) -> String {
    let br = |x: &str| format!("[{}]", x.replace(']', "]]"));
    format!("OBJECT_ID(N'{}')", lit(DatabaseKind::Mssql, &format!("{}.{}", br(s), br(t))))
}

/// 테이블 코멘트를 읽는 쿼리 (한 행 한 열). 코멘트가 없는 DB 는 None
fn comment_sql(kind: DatabaseKind, s: &str, t: &str) -> Option<String> {
    let (ls, lt) = (lit(kind, s), lit(kind, t));
    match kind {
        DatabaseKind::Oracle => Some(format!("SELECT COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER = '{ls}' AND TABLE_NAME = '{lt}'")),
        DatabaseKind::Postgres => Some(format!(
            "SELECT obj_description(c.oid, 'pg_class') FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{ls}' AND c.relname = '{lt}'"
        )),
        DatabaseKind::Mysql => Some(format!(
            "SELECT CASE WHEN TABLE_TYPE = 'VIEW' THEN NULL ELSE TABLE_COMMENT END FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{ls}' AND TABLE_NAME = '{lt}'"
        )),
        DatabaseKind::Mssql => Some(format!(
            "SELECT CAST(ep.value AS nvarchar(4000)) FROM sys.extended_properties ep WHERE ep.major_id = {} AND ep.minor_id = 0 AND ep.class = 1 AND ep.name = 'MS_Description'",
            mssql_oid(s, t)
        )),
        _ => None,
    }
}

/// 컬럼 코멘트를 읽는 쿼리 (컬럼명, 코멘트. 컬럼 순서대로, 코멘트가 있는 것만). 코멘트가 없는 DB 는 None
fn column_comments_sql(kind: DatabaseKind, s: &str, t: &str) -> Option<String> {
    let (ls, lt) = (lit(kind, s), lit(kind, t));
    match kind {
        DatabaseKind::Oracle => Some(format!(
            "SELECT m.COLUMN_NAME, m.COMMENTS FROM ALL_COL_COMMENTS m JOIN ALL_TAB_COLUMNS c ON c.OWNER = m.OWNER AND c.TABLE_NAME = m.TABLE_NAME AND c.COLUMN_NAME = m.COLUMN_NAME              WHERE m.OWNER = '{ls}' AND m.TABLE_NAME = '{lt}' AND m.COMMENTS IS NOT NULL ORDER BY c.COLUMN_ID"
        )),
        DatabaseKind::Postgres => Some(format!(
            "SELECT a.attname, col_description(c.oid, a.attnum) FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace              WHERE n.nspname = '{ls}' AND c.relname = '{lt}' AND a.attnum > 0 AND NOT a.attisdropped AND col_description(c.oid, a.attnum) IS NOT NULL ORDER BY a.attnum"
        )),
        DatabaseKind::Mysql => Some(format!(
            "SELECT COLUMN_NAME, COLUMN_COMMENT FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = '{ls}' AND TABLE_NAME = '{lt}' AND COLUMN_COMMENT <> '' ORDER BY ORDINAL_POSITION"
        )),
        DatabaseKind::Mssql => Some(format!(
            "SELECT c.name, CAST(ep.value AS nvarchar(4000)) FROM sys.columns c JOIN sys.extended_properties ep ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.class = 1 AND ep.name = 'MS_Description'              WHERE c.object_id = {} ORDER BY c.column_id",
            mssql_oid(s, t)
        )),
        _ => None,
    }
}

/// read_details 결과
pub(crate) struct TableDetailRows {
    pub comment: Option<String>,
    /// (컬럼명, 코멘트) 컬럼 순서대로
    pub column_comments: Vec<(String, String)>,
    pub indexes: Vec<DefIndex>,
}

/// Quick View·자동 완성용: 테이블 코멘트, 컬럼 코멘트, 인덱스만 읽는다. 둘 다 읽지 못하면 오류
pub(crate) async fn read_details(c: &mut dyn DbConnection, kind: DatabaseKind, s: &str, t: &str) -> Result<TableDetailRows, String> {
    let mut errors = BTreeMap::new();
    let comment = match comment_sql(kind, s, t) {
        Some(sql) => match query(c, &sql).await {
            Ok((_, rows)) => rows.first().and_then(|r| get(r, 0)).filter(|x| !x.trim().is_empty()),
            Err(e) => {
                errors.insert("comment".to_string(), e.to_string());
                None
            }
        },
        None => None,
    };
    // 컬럼 코멘트는 못 읽어도 나머지는 보여 준다
    let column_comments = match column_comments_sql(kind, s, t) {
        Some(sql) => match query(c, &sql).await {
            Ok((_, rows)) => rows
                .iter()
                .filter_map(|r| Some((get(r, 0)?, get(r, 1).filter(|x| !x.trim().is_empty())?)))
                .collect(),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    let lits = matches!(kind, DatabaseKind::Oracle | DatabaseKind::Postgres | DatabaseKind::Mysql);
    let (is, it) = if lits { (lit(kind, s), lit(kind, t)) } else { (s.to_string(), t.to_string()) };
    let indexes = read_indexes(c, kind, &is, &it, &mut errors).await;
    match errors.get("indexes") {
        Some(e) => Err(e.clone()),
        None => Ok(TableDetailRows { comment, column_comments, indexes }),
    }
}


/// 스키마 캐시용: 스키마 안 모든 테이블·뷰의 인덱스, 테이블 코멘트, 컬럼 코멘트를 한 번에 읽는다.
/// 테이블 이름 → 상세. 인덱스·코멘트가 없는 테이블은 들어 있지 않다. 인덱스를 못 읽으면 오류
pub(crate) async fn read_schema_details(c: &mut dyn DbConnection, kind: DatabaseKind, schema: &str) -> Result<HashMap<String, TableDetailRows>, String> {
    let s = lit(kind, schema);
    // 행: [테이블, 인덱스, UNIQUE(Y/N), 컬럼, 종류, 상태] (테이블, 인덱스, 컬럼 순서로 정렬)
    let index_rows: Vec<Row> = match kind {
        DatabaseKind::Oracle => {
            let sql = format!(
                "SELECT i.TABLE_NAME, i.INDEX_NAME, i.UNIQUENESS, ic.COLUMN_NAME, i.INDEX_TYPE, i.STATUS, ic.DESCEND, x.COLUMN_EXPRESSION \
                 FROM ALL_INDEXES i JOIN ALL_IND_COLUMNS ic ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME \
                 LEFT JOIN ALL_IND_EXPRESSIONS x ON x.INDEX_OWNER = ic.INDEX_OWNER AND x.INDEX_NAME = ic.INDEX_NAME AND x.COLUMN_POSITION = ic.COLUMN_POSITION \
                 WHERE i.TABLE_OWNER = '{s}' ORDER BY i.TABLE_NAME, i.INDEX_NAME, ic.COLUMN_POSITION"
            );
            query(c, &sql)
                .await
                .map_err(|e| e.to_string())?
                .1
                .into_iter()
                .map(|mut r| {
                    r[3] = Some(oracle_index_column(get(&r, 3), get(&r, 7), get(&r, 6).as_deref() == Some("DESC")));
                    r.truncate(6);
                    r
                })
                .collect()
        }
        DatabaseKind::Postgres => {
            let sql = format!(
                "SELECT c.relname, ic.relname, CASE WHEN i.indisunique THEN 'Y' ELSE 'N' END, \
                 COALESCE(a.attname, pg_get_indexdef(i.indexrelid, k.ord::int, true)) || CASE WHEN (i.indoption::int2[])[k.ord - 1] & 1 = 1 THEN ' DESC' ELSE '' END, am.amname, CASE WHEN i.indisvalid THEN 'VALID' ELSE 'INVALID' END \
                 FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid JOIN pg_class c ON c.oid = i.indrelid JOIN pg_am am ON am.oid = ic.relam \
                 CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
                 LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum AND k.attnum <> 0 \
                 JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{s}' ORDER BY c.relname, ic.relname, k.ord"
            );
            query(c, &sql).await.map_err(|e| e.to_string())?.1
        }
        DatabaseKind::Mysql => {
            let sql = |expr: &str| {
                format!(
                    "SELECT TABLE_NAME, INDEX_NAME, CASE WHEN NON_UNIQUE = 0 THEN 'Y' ELSE 'N' END, \
                     CONCAT(COALESCE(COLUMN_NAME, {expr}, '(expression)'), CASE WHEN COLLATION = 'D' THEN ' DESC' ELSE '' END), INDEX_TYPE, NULL \
                     FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = '{s}' ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX"
                )
            };
            match query(c, &sql("CONCAT('(', EXPRESSION, ')')")).await {
                Ok((_, rows)) => rows,
                Err(_) => query(c, &sql("NULL")).await.map_err(|e| e.to_string())?.1,
            }
        }
        DatabaseKind::Mssql => {
            let sql = format!(
                "SELECT o.name, ix.name, CASE WHEN ix.is_unique = 1 THEN 'Y' ELSE 'N' END, col.name + CASE WHEN ic.is_descending_key = 1 THEN ' DESC' ELSE '' END, \
                 ix.type_desc, CASE WHEN ix.is_disabled = 1 THEN 'DISABLED' ELSE 'VALID' END \
                 FROM sys.indexes ix JOIN sys.objects o ON o.object_id = ix.object_id \
                 JOIN sys.index_columns ic ON ic.object_id = ix.object_id AND ic.index_id = ix.index_id \
                 JOIN sys.columns col ON col.object_id = ic.object_id AND col.column_id = ic.column_id \
                 WHERE SCHEMA_NAME(o.schema_id) = N'{s}' AND o.is_ms_shipped = 0 AND ix.index_id > 0 AND ic.is_included_column = 0 \
                 ORDER BY o.name, ix.name, ic.key_ordinal"
            );
            query(c, &sql).await.map_err(|e| e.to_string())?.1
        }
        DatabaseKind::Sqlite => {
            let q = schema.replace('"', "\"\"");
            let sql = format!(
                "SELECT m.name, il.name, CASE il.\"unique\" WHEN 1 THEN 'Y' ELSE 'N' END, COALESCE(ii.name, '(expression)') || CASE ii.\"desc\" WHEN 1 THEN ' DESC' ELSE '' END, \
                 CASE il.origin WHEN 'pk' THEN 'PRIMARY KEY' WHEN 'u' THEN 'UNIQUE' ELSE 'INDEX' END, CASE il.partial WHEN 1 THEN 'PARTIAL' END \
                 FROM \"{q}\".sqlite_master m JOIN pragma_index_list(m.name, '{s}') il JOIN pragma_index_xinfo(il.name, '{s}') ii \
                 WHERE m.type = 'table' AND ii.key = 1 ORDER BY m.name, il.name, ii.seqno"
            );
            query(c, &sql).await.map_err(|e| e.to_string())?.1
        }
        #[allow(unreachable_patterns)]
        _ => Vec::new(),
    };
    // 코멘트: [테이블, 코멘트], [테이블, 컬럼, 코멘트] (컬럼 순서). 못 읽으면 코멘트 없이 둔다
    let (table_sql, column_sql) = match kind {
        DatabaseKind::Oracle => (
            Some(format!("SELECT TABLE_NAME, COMMENTS FROM ALL_TAB_COMMENTS WHERE OWNER = '{s}' AND COMMENTS IS NOT NULL")),
            Some(format!(
                "SELECT m.TABLE_NAME, m.COLUMN_NAME, m.COMMENTS FROM ALL_COL_COMMENTS m JOIN ALL_TAB_COLUMNS c ON c.OWNER = m.OWNER AND c.TABLE_NAME = m.TABLE_NAME AND c.COLUMN_NAME = m.COLUMN_NAME \
                 WHERE m.OWNER = '{s}' AND m.COMMENTS IS NOT NULL ORDER BY m.TABLE_NAME, c.COLUMN_ID"
            )),
        ),
        DatabaseKind::Postgres => (
            Some(format!(
                "SELECT c.relname, d.description FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_description d ON d.objoid = c.oid AND d.classoid = 'pg_class'::regclass AND d.objsubid = 0 WHERE n.nspname = '{s}'"
            )),
            Some(format!(
                "SELECT c.relname, a.attname, d.description FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_description d ON d.objoid = c.oid AND d.classoid = 'pg_class'::regclass AND d.objsubid > 0 \
                 JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = d.objsubid AND NOT a.attisdropped \
                 WHERE n.nspname = '{s}' ORDER BY c.relname, a.attnum"
            )),
        ),
        DatabaseKind::Mysql => (
            Some(format!("SELECT TABLE_NAME, TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{s}' AND TABLE_TYPE <> 'VIEW' AND TABLE_COMMENT <> ''")),
            Some(format!(
                "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_COMMENT FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = '{s}' AND COLUMN_COMMENT <> '' ORDER BY TABLE_NAME, ORDINAL_POSITION"
            )),
        ),
        DatabaseKind::Mssql => (
            Some(format!(
                "SELECT o.name, CAST(ep.value AS nvarchar(4000)) FROM sys.extended_properties ep JOIN sys.objects o ON o.object_id = ep.major_id \
                 WHERE ep.class = 1 AND ep.minor_id = 0 AND ep.name = 'MS_Description' AND SCHEMA_NAME(o.schema_id) = N'{s}'"
            )),
            Some(format!(
                "SELECT o.name, col.name, CAST(ep.value AS nvarchar(4000)) FROM sys.extended_properties ep JOIN sys.objects o ON o.object_id = ep.major_id \
                 JOIN sys.columns col ON col.object_id = ep.major_id AND col.column_id = ep.minor_id \
                 WHERE ep.class = 1 AND ep.minor_id > 0 AND ep.name = 'MS_Description' AND SCHEMA_NAME(o.schema_id) = N'{s}' ORDER BY o.name, col.column_id"
            )),
        ),
        _ => (None, None),
    };
    let mut out: HashMap<String, TableDetailRows> = HashMap::new();
    let mut by_table: HashMap<String, Vec<Row>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for r in index_rows {
        let t = text(&r, 0);
        if !by_table.contains_key(&t) {
            order.push(t.clone());
        }
        by_table.entry(t).or_default().push(r[1..].to_vec());
    }
    for t in order {
        let rows = by_table.remove(&t).unwrap_or_default();
        details_entry(&mut out, t).indexes = parse_indexes(rows);
    }
    if let Some(sql) = table_sql {
        if let Ok((_, rows)) = query(c, &sql).await {
            for r in rows {
                if let (Some(t), Some(v)) = (get(&r, 0), get(&r, 1).filter(|x| !x.trim().is_empty())) {
                    details_entry(&mut out, t).comment = Some(v);
                }
            }
        }
    }
    if let Some(sql) = column_sql {
        if let Ok((_, rows)) = query(c, &sql).await {
            for r in rows {
                if let (Some(t), Some(col), Some(v)) = (get(&r, 0), get(&r, 1), get(&r, 2).filter(|x| !x.trim().is_empty())) {
                    details_entry(&mut out, t).column_comments.push((col, v));
                }
            }
        }
    }
    Ok(out)
}

fn details_entry(out: &mut HashMap<String, TableDetailRows>, table: String) -> &mut TableDetailRows {
    out.entry(table).or_insert_with(|| TableDetailRows { comment: None, column_comments: Vec::new(), indexes: Vec::new() })
}

/// Oracle 인덱스 컬럼 표시: 식이 있으면 식(내림차순 컬럼의 식 `"NAME"` 은 따옴표를 벗긴다), 내림차순이면 ` DESC`
fn oracle_index_column(name: Option<String>, expr: Option<String>, desc: bool) -> String {
    let base = match expr.map(|x| x.trim().to_string()) {
        Some(x) if x.len() > 2 && x.starts_with('"') && x.ends_with('"') && !x[1..x.len() - 1].contains('"') => x[1..x.len() - 1].to_string(),
        Some(x) => x,
        None => name.unwrap_or_default(),
    };
    if desc {
        format!("{base} DESC")
    } else {
        base
    }
}

/// SQLite 트리거 정의의 시점과 이벤트: `CREATE TRIGGER x AFTER UPDATE OF a ON t` → ("AFTER", "UPDATE")
fn sqlite_trigger_head(sql: &str) -> (String, String) {
    let re = Regex::new(r"(?is)\btrigger\s+(?:if\s+not\s+exists\s+)?\S+\s+(before|after|instead\s+of)?\s*(delete|insert|update)\b").unwrap();
    match re.captures(sql) {
        Some(c) => (
            c.get(1).map(|m| m.as_str().split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase()).unwrap_or_else(|| "BEFORE".into()),
            c[2].to_uppercase(),
        ),
        None => (String::new(), String::new()),
    }
}

/// 한 행짜리 정보 쿼리 → (열 이름, 값) 목록. 빈 값은 뺀다
async fn info_rows(c: &mut dyn DbConnection, errors: &mut BTreeMap<String, String>, sql: &str) -> Vec<(String, String)> {
    match query(c, sql).await {
        Ok((names, rows)) => match rows.into_iter().next() {
            Some(r) => names.into_iter().zip(r).filter_map(|(k, v)| v.filter(|s| !s.trim().is_empty()).map(|v| (k, v))).collect(),
            None => Vec::new(),
        },
        Err(e) => {
            errors.insert("info".into(), e.to_string());
            Vec::new()
        }
    }
}

async fn single_ddl(c: &mut dyn DbConnection, d: &mut TableDefinition, sql: &str) {
    match query(c, sql).await {
        Ok((_, rows)) => d.ddl = rows.first().and_then(|r| get(r, 0)),
        Err(err) => {
            d.errors.insert("ddl".into(), err.to_string());
        }
    }
}

/// 이름을 실제 (스키마, 테이블, 뷰 여부, 시노님) 로 바꾼다: 캐시 → 시노님 → DB
async fn resolve(state: &AppState, req: &TableDefRequest) -> Result<(String, String, bool, Option<String>), String> {
    let name = unquote(&req.name);
    let schema = req.schema.as_deref().map(unquote).filter(|s| !s.is_empty());
    let default = default_schema(req.kind, &req.connection_url);
    let url = req.connection_url.clone();
    let cached = cache::with_schemas(state, req.kind, &url, |schemas| {
        if let Some(f) = find_in(schemas, schema.as_deref(), default.as_deref(), &name) {
            return Some((f, None));
        }
        let (syn, owner, target) = find_synonym(schemas, schema.as_deref(), default.as_deref(), &name)?;
        find_in(schemas, Some(&owner), None, &target).map(|f| (f, Some(syn)))
    });
    match cached {
        Some(((sch, Found::Table(t)), via)) => return Ok((if t.schema.is_empty() { sch } else { t.schema }, t.name, t.is_view, via)),
        Some(((_, _), _)) => return Err(format!("{} is not a table", req.name)),
        None => {}
    }
    // 캐시에 없으면 DB 에서 컬럼을 읽어 본다 (describe 와 같은 순서)
    let work = async {
        let mut p = state.factory.get_driver(req.kind)?.schema_provider(&url).await?;
        let sch = match (&schema, req.kind) {
            (Some(s), DatabaseKind::Oracle) if !s.starts_with('"') => s.to_uppercase(),
            (Some(s), _) => s.clone(),
            (None, DatabaseKind::Oracle) => default.clone().unwrap_or_default(),
            (None, DatabaseKind::Sqlite) => "main".to_string(),
            (None, _) => p.current_schema().await?.unwrap_or_default(),
        };
        let tname = if req.kind == DatabaseKind::Oracle && !req.name.trim().starts_with('"') { name.to_uppercase() } else { name.clone() };
        if !p.get_columns(&sch, &tname).await?.is_empty() {
            let view = p.get_view_source(&sch, &tname).await.is_ok();
            return Ok::<_, DbError>(Some((sch, tname, view, None)));
        }
        if schema.is_none() {
            if let Some((owner, target)) = p.resolve_synonym(&tname).await? {
                if !p.get_columns(&owner, &target).await?.is_empty() {
                    let view = p.get_view_source(&owner, &target).await.is_ok();
                    return Ok(Some((owner, target, view, Some(tname))));
                }
            }
        }
        Ok(None)
    };
    match tokio::time::timeout(TIMEOUT, work).await {
        Ok(Ok(Some(found))) => Ok(found),
        Ok(Ok(None)) => Err(format!("table not found: {}", req.schema.as_ref().map(|s| format!("{s}.{}", req.name)).unwrap_or_else(|| req.name.clone()))),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!("timeout ({}s)", TIMEOUT.as_secs())),
    }
}

pub async fn table_definition(State(state): State<AppState>, Json(req): Json<TableDefRequest>) -> Json<TableDefinition> {
    let mut out = TableDefinition::default();
    let (schema, name, is_view, via) = match resolve(&state, &req).await {
        Ok(x) => x,
        Err(e) => {
            out.error = Some(e);
            return Json(out);
        }
    };
    out.schema = Some(schema.clone());
    out.name = Some(name.clone());
    out.object_type = Some(if is_view { "VIEW" } else { "TABLE" }.into());
    out.via_synonym = via;

    let cfg = crate::pool_config(&state, &req.connection_url);
    let mut pooled = match state.pool.acquire(&state.factory, req.kind, &req.connection_url, &cfg).await {
        Ok(c) => c,
        Err(e) => {
            out.error = Some(e.to_string());
            return Json(out);
        }
    };
    pooled.begin_op();
    let work = async {
        let c = pooled.conn();
        // 캐시 없이 DB 에서 찾은 시노님은 이름만 안다: 접속 사용자 → PUBLIC 순서로 소유자를 붙인다
        if req.kind == DatabaseKind::Oracle {
            if let Some(syn) = out.via_synonym.clone().filter(|v| !v.contains('.')) {
                let sql = format!(
                    "SELECT OWNER FROM ALL_SYNONYMS WHERE SYNONYM_NAME = '{}' AND OWNER IN (USER, 'PUBLIC') ORDER BY DECODE(OWNER, 'PUBLIC', 1, 0)",
                    lit(req.kind, &syn)
                );
                if let Ok((_, rows)) = query(c, &sql).await {
                    if let Some(owner) = rows.first().and_then(|r| get(r, 0)) {
                        out.via_synonym = Some(format!("{owner}.{syn}"));
                    }
                }
            }
        }
        match req.kind {
            DatabaseKind::Oracle => load_oracle(c, &schema, &name, &mut out).await,
            DatabaseKind::Postgres => load_postgres(c, &schema, &name, &mut out).await,
            DatabaseKind::Mysql => load_mysql(c, &schema, &name, &mut out).await,
            DatabaseKind::Mssql => load_mssql(c, &schema, &name, &mut out).await,
            DatabaseKind::Sqlite => load_sqlite(c, &schema, &name, &mut out).await,
            #[allow(unreachable_patterns)]
            _ => out.error = Some("table definition is not supported for this database".into()),
        }
    };
    if tokio::time::timeout(TIMEOUT, work).await.is_err() {
        // 끝나지 않은 문장이 남은 연결은 풀에 돌려보내지 않는다 (begin_op 상태로 drop)
        let mut o = TableDefinition { schema: Some(schema), name: Some(name), object_type: Some(if is_view { "VIEW" } else { "TABLE" }.into()), ..Default::default() };
        o.error = Some(format!("timeout ({}s)", TIMEOUT.as_secs()));
        return Json(o);
    }
    pooled.end_op();
    // 뷰 정의는 info 의 object_type 으로 판단한다 (시노님·캐시가 뷰 여부를 모를 수 있다)
    if let Some((_, v)) = out.info.iter().find(|(k, _)| k == "object_type") {
        if v.to_ascii_uppercase().contains("VIEW") && !v.to_ascii_uppercase().contains("MATERIALIZED") {
            out.object_type = Some("VIEW".into());
        }
    }
    if out.ddl.is_none() && !out.columns.is_empty() && out.object_type.as_deref() != Some("VIEW") {
        out.ddl = Some(build_ddl(req.kind, &schema, &name, &out));
        out.ddl_generated = true;
    }
    Json(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(v: &[Option<&str>]) -> Row {
        v.iter().map(|x| x.map(str::to_string)).collect()
    }

    fn col(name: &str) -> DefColumn {
        DefColumn { name: name.into(), ..Default::default() }
    }

    #[test]
    fn groups_constraint_columns_and_orders_by_kind() {
        let rows = vec![
            row(&[Some("FK_DEPT"), Some("R"), Some("DEPT_ID"), Some("HR.DEPT"), Some("ID"), Some("CASCADE"), None, Some("ENABLED")]),
            row(&[Some("PK_EMP"), Some("P"), Some("ID"), None, None, None, None, Some("ENABLED")]),
            row(&[Some("PK_EMP"), Some("P"), Some("SEQ"), None, None, None, None, Some("ENABLED")]),
            row(&[Some("SYS_C001"), Some("C"), Some("NAME"), None, None, None, Some("\"NAME\" IS NOT NULL"), Some("ENABLED")]),
            row(&[Some("CK_SAL"), Some("c"), Some("SAL"), None, None, None, Some("CHECK ((sal > 0))"), None]),
        ];
        let out = parse_constraints(rows);
        assert_eq!(out.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["PK_EMP", "FK_DEPT", "CK_SAL"]);
        assert_eq!(out[0].columns, ["ID", "SEQ"]);
        assert_eq!(out[1].ref_table.as_deref(), Some("HR.DEPT"));
        assert_eq!(out[1].on_delete.as_deref(), Some("CASCADE"));
        assert_eq!(out[2].condition.as_deref(), Some("(sal > 0)"));
    }

    #[test]
    fn finds_trigger_columns() {
        let cols = [col("ID"), col("SAL"), col("NAME"), col("DEPT_ID")];
        let ora = "BEGIN :NEW.sal := :new.SAL * 2; IF UPDATING('X') THEN NULL; END IF; END;";
        assert_eq!(trigger_columns(ora, &cols, true), ["SAL"]);
        let pg = "CREATE TRIGGER t BEFORE UPDATE OF name, \"dept_id\" ON emp FOR EACH ROW EXECUTE FUNCTION f()";
        assert_eq!(trigger_columns(pg, &cols, true), ["NAME", "DEPT_ID"]);
        let ms = "CREATE TRIGGER t ON emp AFTER UPDATE AS IF UPDATE([Sal]) SELECT inserted.id FROM inserted";
        assert_eq!(trigger_columns(ms, &cols, false), ["ID", "SAL"]);
        // 접두어만 같은 컬럼은 아니다
        assert!(trigger_columns("SET NEW.salary = 1", &cols, true).is_empty());
        // 문장 단위 트리거의 NEW. 는 컬럼 연계가 아니다
        assert!(trigger_columns("BEGIN NEW.sal := 1; END", &cols, false).is_empty());
    }

    #[test]
    fn shows_oracle_index_expressions() {
        assert_eq!(oracle_index_column(Some("SYS_NC00007$".into()), Some("\"NAME\"".into()), true), "NAME DESC");
        assert_eq!(oracle_index_column(Some("SYS_NC00008$".into()), Some("UPPER(\"NAME\")".into()), false), "UPPER(\"NAME\")");
        assert_eq!(oracle_index_column(Some("ID".into()), None, false), "ID");
    }

    #[test]
    fn parses_sqlite_trigger_head() {
        assert_eq!(sqlite_trigger_head("CREATE TRIGGER IF NOT EXISTS trg AFTER UPDATE OF a ON t BEGIN END"), ("AFTER".into(), "UPDATE".into()));
        assert_eq!(sqlite_trigger_head("create trigger trg instead  of insert on v begin end"), ("INSTEAD OF".into(), "INSERT".into()));
        assert_eq!(sqlite_trigger_head("CREATE TRIGGER trg DELETE ON t BEGIN END"), ("BEFORE".into(), "DELETE".into()));
    }

    #[test]
    fn builds_ddl_from_catalog() {
        let d = TableDefinition {
            columns: vec![
                DefColumn { name: "id".into(), data_type: "int".into(), nullable: false, default: Some("IDENTITY(1,1)".into()), ..Default::default() },
                DefColumn { name: "name".into(), data_type: "varchar(50)".into(), nullable: true, default: Some("'x'".into()), ..Default::default() },
            ],
            constraints: vec![DefConstraint { name: "pk_t".into(), kind: "PRIMARY KEY".into(), columns: vec!["id".into()], ..Default::default() }],
            indexes: vec![
                DefIndex { name: "pk_t".into(), unique: true, columns: vec!["id".into()], ..Default::default() },
                DefIndex { name: "ix_name".into(), unique: false, columns: vec!["name DESC".into()], ..Default::default() },
            ],
            ..Default::default()
        };
        assert_eq!(
            build_ddl(DatabaseKind::Mssql, "dbo", "t", &d),
            "CREATE TABLE [dbo].[t] (\n    [id] int IDENTITY(1,1) NOT NULL,\n    [name] varchar(50) DEFAULT 'x',\n    CONSTRAINT [pk_t] PRIMARY KEY ([id])\n);\n\nCREATE INDEX [ix_name] ON [dbo].[t] (name DESC);"
        );
    }
}
