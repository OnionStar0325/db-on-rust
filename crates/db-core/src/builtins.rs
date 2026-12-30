//! DBMS 별 내장 함수 자료.
//!
//! 자동 완성, 인자 도움말, 글자 색, Ctrl+클릭, 오류 표시가 모두 이 자료를 쓴다.
//! 원본은 `builtins/*.json` (함수 하나가 한 줄)이고 화면도 같은 파일을 받아 쓴다.
//!
//! 항목의 뜻
//!  - `forms`: 공식 문서의 인자 모양. `[]` 는 선택, `...` 는 되풀이, `{a | b}` 는 하나 고르기
//!  - `since`: 필요한 버전. 없으면 문서에서 확인한 가장 오래된 버전에도 있거나 확인하지 못한 것
//!  - `until`: 그 버전 문서까지만 있다 (그 뒤에 없어짐)
//!  - `bare`: 괄호 없이 쓴다 (SYSDATE, CURRENT_DATE)
//!  - `table`: FROM 에 쓰는 테이블 함수
//!  - `nocall`: `이름(` 꼴로 부르지 않는다 (Oracle `KEEP (DENSE_RANK FIRST ...)`)
//!  - `minor`: 관리용·내부용. 설명이 없다

use crate::DatabaseKind;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Builtin {
    /// 대문자 이름
    pub name: String,
    /// 종류 (string, number, datetime, aggregate, window, json, table ...)
    pub kind: String,
    #[serde(default)]
    pub forms: Vec<String>,
    #[serde(default)]
    pub returns: Option<String>,
    #[serde(default)]
    pub en: Option<String>,
    #[serde(default)]
    pub ko: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub deprecated: bool,
    #[serde(default)]
    pub bare: bool,
    #[serde(default)]
    pub table: bool,
    #[serde(default)]
    pub nocall: bool,
    #[serde(default)]
    pub minor: bool,
    /// 공식 문서 주소 (`base` 뒤에 붙인다. 다른 곳이면 전체 주소)
    pub url: String,
}

impl Builtin {
    /// 인자를 받지 않는 함수 (`PI()`)
    fn no_args(&self) -> bool {
        !self.forms.is_empty() && self.forms.iter().all(|f| f.contains("()"))
    }

    /// 고르면 에디터에 넣을 스니펫 (`$0` 은 커서 자리)
    pub fn snippet(&self) -> String {
        // 스니펫에서 `$` 는 자리 표시라서 이름에 있으면 막는다
        let name = self.name.replace('$', "\\$");
        if self.bare || self.nocall {
            name
        } else if self.no_args() {
            format!("{name}()")
        } else {
            format!("{name}($0)")
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinSet {
    pub db: String,
    /// 자료를 맞춘 문서의 버전
    pub version: String,
    /// 문서 주소의 앞부분
    pub base: String,
    pub functions: Vec<Builtin>,
    #[serde(skip)]
    by_name: HashMap<String, usize>,
}

impl BuiltinSet {
    /// 이름으로 찾는다 (대소문자 구분 없음)
    pub fn get(&self, name: &str) -> Option<&Builtin> {
        self.by_name.get(&name.to_uppercase()).map(|&i| &self.functions[i])
    }
}

const ORACLE: &str = include_str!("../builtins/oracle.json");
const MSSQL: &str = include_str!("../builtins/mssql.json");
const MYSQL: &str = include_str!("../builtins/mysql.json");
const POSTGRES: &str = include_str!("../builtins/postgres.json");
const SQLITE: &str = include_str!("../builtins/sqlite.json");

fn parse(json: &str) -> BuiltinSet {
    let mut set: BuiltinSet = serde_json::from_str(json).expect("builtins/*.json");
    set.by_name = set.functions.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect();
    set
}

/// 그 DBMS 의 자료 원문 (화면이 그대로 받아 쓴다). 알 수 없는 DBMS 면 None
pub fn builtins_json(kind: DatabaseKind) -> Option<&'static str> {
    match kind {
        DatabaseKind::Oracle => Some(ORACLE),
        DatabaseKind::Mssql => Some(MSSQL),
        DatabaseKind::Mysql => Some(MYSQL),
        DatabaseKind::Postgres => Some(POSTGRES),
        DatabaseKind::Sqlite => Some(SQLITE),
        DatabaseKind::Custom => None,
    }
}

/// 그 DBMS 의 자료 (처음 쓸 때 한 번만 해석한다). 알 수 없는 DBMS 면 None
pub fn builtins(kind: DatabaseKind) -> Option<&'static BuiltinSet> {
    static SETS: [LazyLock<BuiltinSet>; 5] = [
        LazyLock::new(|| parse(ORACLE)),
        LazyLock::new(|| parse(MSSQL)),
        LazyLock::new(|| parse(MYSQL)),
        LazyLock::new(|| parse(POSTGRES)),
        LazyLock::new(|| parse(SQLITE)),
    ];
    let i = match kind {
        DatabaseKind::Oracle => 0,
        DatabaseKind::Mssql => 1,
        DatabaseKind::Mysql => 2,
        DatabaseKind::Postgres => 3,
        DatabaseKind::Sqlite => 4,
        DatabaseKind::Custom => return None,
    };
    Some(&SETS[i])
}

/// 괄호 없이 쓰는 내장 함수인지 (`SYSDATE`, `CURRENT_USER`)
pub fn is_bare_builtin(kind: DatabaseKind, name: &str) -> bool {
    builtins(kind).and_then(|s| s.get(name)).is_some_and(|f| f.bare)
}

/// 글자를 치기 전에 보여 줄 만큼 자주 쓰는 함수. 접속이 없을 때도 이것만 제안한다
pub const COMMON_FUNCTIONS: &[&str] = &[
    "AVG", "CAST", "COALESCE", "CONCAT", "COUNT", "CURRENT_TIMESTAMP", "LOWER", "MAX", "MIN", "NULLIF", "ROUND", "SUM", "TRIM", "UPPER",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const KINDS: [DatabaseKind; 5] = [DatabaseKind::Oracle, DatabaseKind::Mssql, DatabaseKind::Mysql, DatabaseKind::Postgres, DatabaseKind::Sqlite];

    /// 괄호 짝이 맞는지 (따옴표 안은 보지 않는다)
    fn balanced(form: &str) -> bool {
        let mut stack = Vec::new();
        let mut quoted = false;
        for c in form.chars() {
            match c {
                '\'' => quoted = !quoted,
                _ if quoted => {}
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                ')' | ']' | '}' if stack.pop() != Some(c) => return false,
                _ => {}
            }
        }
        stack.is_empty() && !quoted
    }

    #[test]
    fn data_is_well_formed() {
        for kind in KINDS {
            let set = builtins(kind).unwrap();
            assert!(set.base.starts_with("https://") && set.base.ends_with('/'), "{}", set.base);
            let mut seen = HashSet::new();
            let mut last = "";
            for f in &set.functions {
                let at = format!("{} {}", set.db, f.name);
                assert!(seen.insert(&f.name), "중복: {at}");
                assert!(last <= f.name.as_str(), "이름 순서: {at}");
                last = &f.name;
                assert_eq!(f.name, f.name.to_uppercase(), "대문자: {at}");
                assert!(!f.url.is_empty() && !f.url.contains(' '), "문서 주소: {at}");
                assert!(!f.kind.is_empty(), "종류: {at}");
                assert!(f.minor || !f.forms.is_empty(), "인자 모양 없음: {at}");
                for form in &f.forms {
                    assert!(balanced(form), "괄호 짝: {at}: {form}");
                    for bad in ["(,", "( ,", ",)", ", )", ",,", "  "] {
                        assert!(!form.contains(bad) || form.contains("[,]"), "빈 인자 {bad:?}: {at}: {form}");
                    }
                    assert!(f.nocall || form.to_uppercase().contains(&f.name), "이름이 없는 모양: {at}: {form}");
                    assert!(f.bare || f.nocall || form.contains('('), "괄호 없음: {at}: {form}");
                }
                if !f.minor {
                    for (lang, text) in [("en", &f.en), ("ko", &f.ko)] {
                        let text = text.as_deref().unwrap_or("");
                        assert!(!text.trim().is_empty(), "설명 {lang}: {at}");
                        assert!(text.chars().count() <= 200, "설명이 길다 {lang}: {at}");
                    }
                    let hangul = |s: &str| s.chars().any(|c| ('가'..='힣').contains(&c));
                    assert!(hangul(f.ko.as_deref().unwrap()), "ko 가 한국어가 아니다: {at}");
                    assert!(!hangul(f.en.as_deref().unwrap()), "en 에 한국어: {at}");
                }
                assert!(f.until.is_none() || f.deprecated, "없어진 함수는 폐기 표시도: {at}");
                assert!(f.kind != "table" || f.table, "테이블 함수 표시: {at}");
            }
        }
    }

    #[test]
    fn lists_do_not_mix_databases() {
        // 한 DBMS 에만 있는 함수가 다른 목록에 섞이지 않았는지
        for (own, names) in [
            (DatabaseKind::Oracle, &["NVL2", "SYS_CONNECT_BY_PATH", "ADD_MONTHS", "SYSTIMESTAMP"][..]),
            (DatabaseKind::Mssql, &["GETDATE", "DATEFROMPARTS", "SCOPE_IDENTITY", "@@ROWCOUNT"]),
            (DatabaseKind::Mysql, &["DATE_FORMAT", "FIND_IN_SET", "JSON_UNQUOTE", "UTC_TIMESTAMP"]),
            (DatabaseKind::Postgres, &["PG_TYPEOF", "TO_TSVECTOR", "ARRAY_AGG", "PG_SLEEP"]),
            (DatabaseKind::Sqlite, &["JULIANDAY", "TYPEOF", "LAST_INSERT_ROWID", "JSON_GROUP_ARRAY"]),
        ] {
            for name in names {
                for kind in KINDS {
                    assert_eq!(builtins(kind).unwrap().get(name).is_some(), kind == own, "{name} in {kind:?}");
                }
            }
        }
    }

    #[test]
    fn documentation_urls_belong_to_the_database() {
        for (kind, host) in [
            (DatabaseKind::Oracle, "https://docs.oracle.com/"),
            (DatabaseKind::Mssql, "https://learn.microsoft.com/"),
            (DatabaseKind::Mysql, "https://dev.mysql.com/doc/"),
            (DatabaseKind::Postgres, "https://www.postgresql.org/docs/"),
            (DatabaseKind::Sqlite, "https://www.sqlite.org/"),
        ] {
            let set = builtins(kind).unwrap();
            assert!(set.base.starts_with(host));
            for f in &set.functions {
                assert!(!f.url.starts_with("http") || f.url.starts_with(host), "{} {}", f.name, f.url);
            }
        }
    }

    #[test]
    fn snippets() {
        let snip = |kind, name| builtins(kind).unwrap().get(name).unwrap_or_else(|| panic!("{name}")).snippet();
        assert_eq!(snip(DatabaseKind::Oracle, "nvl"), "NVL($0)");
        assert_eq!(snip(DatabaseKind::Oracle, "SYSDATE"), "SYSDATE");
        assert_eq!(snip(DatabaseKind::Mssql, "GETDATE"), "GETDATE()");
        assert_eq!(snip(DatabaseKind::Mssql, "@@ROWCOUNT"), "@@ROWCOUNT");
        assert_eq!(snip(DatabaseKind::Mysql, "NOW"), "NOW($0)");
        assert_eq!(snip(DatabaseKind::Postgres, "NOW"), "NOW()");
        assert_eq!(snip(DatabaseKind::Sqlite, "CURRENT_TIMESTAMP"), "CURRENT_TIMESTAMP");
    }

    #[test]
    fn bare_functions() {
        for (kind, bare, call) in [
            (DatabaseKind::Oracle, &["sysdate", "uid", "user", "sessiontimezone"][..], &["nvl", "sys_guid"][..]),
            (DatabaseKind::Mssql, &["system_user", "current_timestamp"], &["getdate", "suser_name"]),
            (DatabaseKind::Mysql, &["utc_date", "localtime"], &["now", "session_user"]),
            (DatabaseKind::Postgres, &["current_catalog", "session_user"], &["now", "version"]),
            (DatabaseKind::Sqlite, &["current_date"], &["date"]),
        ] {
            for n in bare {
                assert!(is_bare_builtin(kind, n), "{kind:?} {n}");
            }
            for n in call {
                assert!(builtins(kind).unwrap().get(n).is_some() && !is_bare_builtin(kind, n), "{kind:?} {n}");
            }
        }
        assert!(!is_bare_builtin(DatabaseKind::Custom, "sysdate"));
    }
}
