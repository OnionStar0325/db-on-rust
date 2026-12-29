use crate::error::DbError;
use crate::model::{BoundValue, DataValue, DatabaseKind};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};

/// 바인딩 변수 감지 규칙
#[derive(Debug, Clone)]
pub struct BindingPattern {
    pub name: String,
    pub regex: Regex,
}

impl BindingPattern {
    pub fn new(name: &str, pattern: &str) -> Result<Self, DbError> {
        let regex = Regex::new(pattern)?;
        Ok(Self {
            name: name.to_string(),
            regex,
        })
    }
}

/// SQL 에서 찾은 바인딩 변수 하나 (바이트 위치)
struct Found {
    start: usize,
    end: usize,
    name: String,
}

/// SQL 변수 바인더. 변수를 찾는 곳(목록, 가리기, 값 넣기)은 모두 같은 규칙([`VariableBinder::find`])을 쓴다
pub struct VariableBinder {
    patterns: Vec<BindingPattern>,
}

impl Default for VariableBinder {
    fn default() -> Self {
        let mut binder = Self {
            patterns: Vec::new(),
        };

        // 기본 패턴 1: 콜론 바인딩 (예: :user_id) - 문자열 리터럴/연산자 제외 고려
        let colon = BindingPattern::new(
            "colon",
            r"(?:^|[^:\w])(?P<full>:(?P<name>[a-zA-Z_][a-zA-Z0-9_]*))",
        )
        .expect("valid regex");

        // 기본 패턴 2: 달러 바인딩 (예: $user_id 또는 $1)
        let dollar = BindingPattern::new(
            "dollar",
            r"(?:^|[^\$\w])(?P<full>\$(?P<name>[a-zA-Z0-9_]+))",
        )
        .expect("valid regex");

        binder.patterns.push(colon);
        binder.patterns.push(dollar);
        binder
    }
}

impl VariableBinder {
    pub fn new() -> Self {
        Self::default()
    }

    /// 사용자 정의 패턴 추가 (정규식 내 'name' 명명된 캡처 그룹 필수 또는 첫 번째 캡처 그룹 사용)
    pub fn add_custom_pattern(&mut self, name: &str, regex_pattern: &str) -> Result<(), DbError> {
        let pattern = BindingPattern::new(name, regex_pattern)?;
        self.patterns.push(pattern);
        Ok(())
    }

    /// MyBatis 스타일 pattern 추가 (#{var})
    pub fn add_mybatis_pattern(&mut self) -> Result<(), DbError> {
        self.add_custom_pattern("mybatis", r"#\{(?P<name>[a-zA-Z_][a-zA-Z0-9_]*)\}")
    }

    /// Template literal 스타일 pattern 추가 (${var})
    pub fn add_template_pattern(&mut self) -> Result<(), DbError> {
        self.add_custom_pattern("template", r"\$\{(?P<name>[a-zA-Z_][a-zA-Z0-9_]*)\}")
    }

    /// 규칙 하나로 찾은 변수들 (앞에서부터). JSON_OBJECT 의 `키:값` 콜론은 변수의 시작이 아니다
    fn find(rule: &BindingPattern, sql: &str, kind: DatabaseKind) -> Vec<Found> {
        let colons = if rule.name == "colon" { json_key_colons(sql, kind) } else { BTreeSet::new() };
        let actions = if rule.name == "dollar" && kind == DatabaseKind::Mssql { merge_actions(sql) } else { BTreeSet::new() };
        let mut out: Vec<Found> = Vec::new();
        for caps in rule.regex.captures_iter(sql) {
            let Some(span) = caps.name("full").or_else(|| caps.get(0)) else { continue };
            if colons.contains(&span.start()) || actions.contains(&span.start()) {
                continue;
            }
            let name = caps.name("name").or_else(|| caps.get(1)).map_or("", |m| m.as_str()).to_string();
            out.push(Found { start: span.start(), end: span.end(), name });
        }
        // `'id'::v`: 첫 콜론은 구분자이고 둘째 콜론부터 변수다 (정규식은 `::` 를 변수로 보지 않는다)
        for at in colons {
            let rest = &sql[at + 1..];
            if let Some(caps) = rest.starts_with(':').then(|| rule.regex.captures(rest)).flatten() {
                if let (Some(full), Some(name)) = (caps.name("full").filter(|m| m.start() == 0), caps.name("name")) {
                    out.push(Found { start: at + 1, end: at + 1 + full.end(), name: name.as_str().to_string() });
                }
            }
        }
        out.sort_by_key(|f| f.start);
        out
    }

    /// SQL에서 감지된 모든 고유 변수명 목록 추출
    pub fn extract_variables(&self, sql: &str, kind: DatabaseKind) -> Vec<String> {
        let vars: BTreeSet<String> = self.patterns.iter().flat_map(|rule| Self::find(rule, sql, kind)).map(|f| f.name).collect();
        vars.into_iter().collect()
    }

    /// 바인딩 변수를 같은 길이의 더미 값("1" + 공백)으로 마스킹한다.
    /// 구문 검사 시 라인/컬럼 위치를 유지하기 위한 용도.
    pub fn mask_variables(&self, sql: &str, kind: DatabaseKind) -> String {
        let mut out = sql.to_string();
        for rule in &self.patterns {
            for Found { start, end, .. } in Self::find(rule, &out, kind).into_iter().rev() {
                let mask = format!("1{}", " ".repeat(end - start - 1));
                out.replace_range(start..end, &mask);
            }
        }
        out
    }

    /// 사용자가 입력한 값을 이스케이프한 SQL 리터럴로 직접 치환한다.
    /// (드라이버가 아직 파라미터 바인딩을 지원하지 않으므로 사용)
    /// - 빈 문자열 / "null" → NULL
    /// - 숫자 → 숫자 리터럴
    /// - 그 외 → 작은따옴표 이스케이프된 문자열 (MSSQL은 N'' 접두)
    ///
    /// 값이 없는 변수는 원본 그대로 둔다.
    pub fn inline_literals(
        &self,
        sql: &str,
        values: &HashMap<String, String>,
        target_db: DatabaseKind,
    ) -> String {
        // 치환된 리터럴이 다른 패턴에 재매칭되지 않도록 센티널로 먼저 바꾼 뒤 마지막에 복원
        let mut literals: Vec<String> = Vec::new();
        let mut out = sql.to_string();

        for rule in &self.patterns {
            let mut edits: Vec<(usize, usize, String)> = Vec::new();
            for f in Self::find(rule, &out, target_db) {
                let Some(raw) = values.get(&f.name) else { continue };
                literals.push(to_sql_literal(raw, target_db));
                edits.push((f.start, f.end, format!("\u{1}{}\u{1}", literals.len() - 1)));
            }
            for (start, end, rep) in edits.into_iter().rev() {
                out.replace_range(start..end, &rep);
            }
        }

        for (i, lit) in literals.iter().enumerate() {
            out = out.replace(&format!("\u{1}{}\u{1}", i), lit);
        }
        out
    }

    /// 변수 치환 (SQL Injection 방지를 위해 직접 리터럴 변환 또는 DBMS별 Placeholder 변환)
    pub fn prepare_for_db(
        &self,
        sql: &str,
        params: &HashMap<String, DataValue>,
        target_db: DatabaseKind,
    ) -> (String, Vec<BoundValue>) {
        let mut final_sql = sql.to_string();
        let mut bound_values = Vec::new();
        let mut param_index = 1;

        // 모든 패턴에 대해 매칭된 변수를 DBMS 플레이스홀더로 치환 (값이 없으면 원본 유지)
        for rule in &self.patterns {
            let mut replaced = String::with_capacity(final_sql.len());
            let mut copied = 0;
            for f in Self::find(rule, &final_sql, target_db) {
                let Some(val) = params.get(&f.name) else { continue };
                bound_values.push(BoundValue { name: f.name, value: val.clone() });
                replaced.push_str(&final_sql[copied..f.start]);
                replaced.push_str(&match target_db {
                    DatabaseKind::Postgres => format!("${param_index}"),
                    DatabaseKind::Mysql | DatabaseKind::Sqlite | DatabaseKind::Custom => "?".to_string(),
                    DatabaseKind::Mssql => format!("@p{param_index}"),
                    DatabaseKind::Oracle => format!(":{param_index}"),
                });
                copied = f.end;
                param_index += 1;
            }
            replaced.push_str(&final_sql[copied..]);
            final_sql = replaced;
        }

        (final_sql, bound_values)
    }
}

/// SQL Server: MERGE 의 OUTPUT 절에 쓴 `$action` 의 바이트 위치. 변수가 아니라 행마다 한 일(INSERT 등)을 알려 주는 값이다
fn merge_actions(sql: &str) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    let b = sql.as_bytes();
    let has = |w: &[u8]| b.windows(w.len()).any(|x| x.eq_ignore_ascii_case(w));
    if !has(b"$action") || !has(b"merge") {
        return found;
    }
    let until = |from: usize, end: &str| sql.get(from..).and_then(|s| s.find(end)).map_or(b.len(), |k| from + k + end.len());
    let is_name = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'#' | b'@') || c >= 0x80;
    let (mut merge, mut output) = (false, false);
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1)) {
            (b'-', Some(b'-')) => i = until(i, "\n"),
            (b'/', Some(b'*')) => i = until(i + 2, "*/"),
            (b'\'', _) => i = until(i + 1, "'"),
            (b'"', _) => i = until(i + 1, "\""),
            (b'[', _) => i = until(i + 1, "]"),
            (b';', _) => {
                (merge, output) = (false, false);
                i += 1;
            }
            (c, _) if is_name(c) => {
                let from = i;
                while i < b.len() && is_name(b[i]) {
                    i += 1;
                }
                let word = &sql[from..i];
                merge |= word.eq_ignore_ascii_case("merge");
                output |= merge && word.eq_ignore_ascii_case("output");
                if output && word.eq_ignore_ascii_case("$action") {
                    found.insert(from);
                }
            }
            _ => i += 1,
        }
    }
    found
}

/// JSON 을 만드는 함수에서 키와 값을 나누는 콜론의 바이트 위치 (`JSON_OBJECT('id':empno)`).
/// 서버가 받는 자리만 본다 (Oracle 26ai, PostgreSQL 18, SQL Server 2025 에서 확인):
/// - Oracle: `JSON_OBJECT(...)`, `JSON {...}`. 키가 문자열이나 `)` 로 끝날 때만. 이름 뒤의 `:x` 는 Oracle 도 변수로 읽는다
/// - PostgreSQL, SQL Server: `JSON_OBJECT(...)`, `JSON_OBJECTAGG(...)`. 키는 이름이나 식이어도 된다.
///   `::` 는 PostgreSQL 에서는 형 변환이고, SQL Server 는 이 자리에서 받지 않는다
fn json_key_colons(sql: &str, kind: DatabaseKind) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    let oracle = kind == DatabaseKind::Oracle;
    let postgres = kind == DatabaseKind::Postgres;
    let mssql = kind == DatabaseKind::Mssql;
    if !(oracle || postgres || mssql) || !sql.contains(':') || !sql.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"json")) {
        return found;
    }
    // 길이가 같은 글자로만 바꾸므로 위치가 그대로다
    let plain = if oracle { crate::plain_q_quotes(sql) } else { None };
    let sql = plain.as_deref().unwrap_or(sql);
    let b = sql.as_bytes();

    /// 앞 토큰: 키의 끝이 될 수 있는지 판단한다
    #[derive(Clone, Copy, PartialEq)]
    enum Prev {
        None,
        Name,
        Str,
        Close,
        Other,
    }
    /// 괄호 하나. json: JSON 을 만드는 함수의 괄호인지, key: 지금 항목의 키를 읽는 중인지
    struct Level {
        json: bool,
        key: bool,
    }
    /// 키의 끝이 아닌 단어
    const NOT_KEY_END: &[&str] = &["AND", "OR", "NOT", "CASE", "WHEN", "THEN", "ELSE", "IN", "IS", "LIKE", "BETWEEN", "DISTINCT", "SELECT", "WHERE", "FROM", "AS", "COLLATE"];

    let is_name = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'#' | 1) || c >= 0x80;
    let until = |from: usize, end: &str| sql.get(from..).and_then(|s| s.find(end)).map_or(b.len(), |k| from + k + end.len());
    let mut levels: Vec<Level> = Vec::new();
    let mut prev = Prev::None;
    let mut word = "";
    // `x.json_object(...)` 는 사용자 함수다
    let mut after_dot = false;
    let mut word_after_dot = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or(0);
        match c {
            _ if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'-' if next == b'-' => {
                i = until(i, "\n");
                continue;
            }
            b'/' if next == b'*' => {
                i = until(i + 2, "*/");
                continue;
            }
            b'\'' => {
                // PostgreSQL 의 E'...' 는 역슬래시로 이스케이프한다
                let escapes = postgres && prev == Prev::Name && word.eq_ignore_ascii_case("e") && b[i - 1].eq_ignore_ascii_case(&b'e');
                i += 1;
                while i < b.len() && (b[i] != b'\'' || b.get(i + 1) == Some(&b'\'')) {
                    i += if b[i] == b'\'' || (escapes && b[i] == b'\\') { 2 } else { 1 };
                }
                i += 1;
                prev = Prev::Str;
            }
            b'"' => {
                i = until(i + 1, "\"");
                prev = Prev::Name;
                word = "";
            }
            b'[' if mssql => {
                // 대괄호 이름 `[it's]`. 안의 `]` 는 `]]` 로 쓴다
                i = until(i + 1, "]");
                while b.get(i) == Some(&b']') {
                    i = until(i + 1, "]");
                }
                prev = Prev::Name;
                word = "";
            }
            b'$' if postgres && (next == b'$' || next.is_ascii_alphabetic() || next == b'_') && !(prev == Prev::Name && is_name(b[i - 1])) => {
                // 달러 인용 `$tag$ ... $tag$`. 아니면 변수 `$name` 이다
                let tag = b[i + 1..].iter().position(|&c| !is_name(c) || c == b'$').map(|k| i + 1 + k).filter(|&k| b[k] == b'$');
                i = match tag {
                    Some(t) => until(t + 1, &sql[i..=t]),
                    None => i + 1,
                };
                prev = if tag.is_some() { Prev::Str } else { Prev::Name };
            }
            _ if is_name(c) => {
                let from = i;
                while i < b.len() && is_name(b[i]) {
                    i += 1;
                }
                word = &sql[from..i];
                word_after_dot = after_dot;
                prev = if NOT_KEY_END.iter().any(|w| word.eq_ignore_ascii_case(w)) { Prev::Other } else { Prev::Name };
                if let Some(l) = levels.last_mut().filter(|l| l.json) {
                    // `키 VALUE 값`: 키가 끝났다
                    if word.eq_ignore_ascii_case("VALUE") || (oracle && word.eq_ignore_ascii_case("IS")) {
                        l.key = false;
                    }
                }
            }
            b'(' | b'[' | b'{' => {
                let named = |names: &[&str]| prev == Prev::Name && !word_after_dot && names.iter().any(|n| word.eq_ignore_ascii_case(n));
                let json = match c {
                    b'(' if oracle => named(&["JSON_OBJECT"]),
                    b'(' => named(&["JSON_OBJECT", "JSON_OBJECTAGG"]),
                    b'{' => oracle && named(&["JSON"]),
                    _ => false,
                };
                levels.push(Level { json, key: true });
                prev = Prev::Other;
                i += 1;
            }
            b')' | b']' | b'}' => {
                levels.pop();
                prev = Prev::Close;
                i += 1;
            }
            b',' => {
                if let Some(l) = levels.last_mut() {
                    l.key = true;
                }
                prev = Prev::Other;
                i += 1;
            }
            b';' => {
                levels.clear();
                prev = Prev::None;
                i += 1;
            }
            b':' if !oracle && next == b':' => {
                prev = Prev::Other;
                i += 2;
            }
            b':' => {
                let key_end = match prev {
                    Prev::Str | Prev::Close => true,
                    Prev::Name => !oracle,
                    Prev::None | Prev::Other => false,
                };
                if let Some(l) = levels.last_mut().filter(|l| l.json && l.key && key_end) {
                    l.key = false;
                    found.insert(i);
                }
                prev = Prev::Other;
                i += 1;
            }
            _ => {
                prev = Prev::Other;
                i += 1;
            }
        }
        after_dot = c == b'.';
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_action_is_not_a_variable() {
        let binder = VariableBinder::new();
        let merge = "MERGE t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET n = $n OUTPUT 'it''s; x', $action, inserted.id, :v;";
        assert_eq!(binder.extract_variables(merge, DatabaseKind::Mssql), ["n", "v"]);
        assert!(binder.mask_variables(merge, DatabaseKind::Mssql).contains("$action"));
        let values = HashMap::from([("action".to_string(), "1".to_string()), ("n".to_string(), "2".to_string())]);
        assert!(binder.inline_literals(merge, &values, DatabaseKind::Mssql).contains("SET n = 2 OUTPUT 'it''s; x', $action,"));
        assert_eq!(binder.extract_variables("merge t using s on 1 = 1 when matched then delete output $ACTION", DatabaseKind::Mssql), Vec::<String>::new());
        // MERGE 의 OUTPUT 밖과 다른 DB 에서는 전처럼 변수다
        for sql in [
            "SELECT * FROM t WHERE a = $action",
            "UPDATE t SET a = 1 OUTPUT $action",
            "MERGE t USING s ON t.a = $action WHEN MATCHED THEN DELETE",
            "MERGE t USING s ON 1 = 1 WHEN MATCHED THEN DELETE OUTPUT deleted.id; SELECT $action",
            "-- merge output\nSELECT $action",
        ] {
            assert_eq!(binder.extract_variables(sql, DatabaseKind::Mssql), ["action"], "{sql}");
        }
        assert_eq!(binder.extract_variables("MERGE INTO t USING s ON (1 = 1) OUTPUT $action", DatabaseKind::Oracle), ["action"]);
    }

    #[test]
    fn test_default_variable_extraction() {
        let binder = VariableBinder::default();
        let sql = "SELECT * FROM users WHERE id = :user_id AND dept_id = $dept AND age > :min_age";
        let vars = binder.extract_variables(sql, DatabaseKind::Sqlite);

        assert_eq!(vars, vec!["dept", "min_age", "user_id"]);
    }

    #[test]
    fn test_custom_mybatis_variable() {
        let mut binder = VariableBinder::default();
        binder.add_mybatis_pattern().unwrap();

        let sql = "SELECT * FROM orders WHERE order_no = #{orderNo} AND status = :status";
        let vars = binder.extract_variables(sql, DatabaseKind::Sqlite);

        assert_eq!(vars, vec!["orderNo", "status"]);
    }
}

fn to_sql_literal(raw: &str, target_db: DatabaseKind) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return "NULL".to_string();
    }
    let body = trimmed.strip_prefix('-').unwrap_or(trimmed);
    let is_number = !body.is_empty()
        && body.chars().filter(|c| *c == '.').count() <= 1
        && body.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !body.starts_with('.')
        && !body.ends_with('.');
    if is_number {
        return crate::literal::long_number_literal(trimmed, target_db).unwrap_or_else(|| trimmed.to_string());
    }
    match target_db {
        DatabaseKind::Mssql => format!("N'{}'", raw.replace('\'', "''")),
        _ => crate::literal::quote_string(raw, target_db),
    }
}

#[cfg(test)]
mod inline_tests {
    use super::*;

    fn binder() -> VariableBinder {
        let mut b = VariableBinder::new();
        b.add_mybatis_pattern().unwrap();
        b.add_template_pattern().unwrap();
        b
    }

    #[test]
    fn inlines_values_with_escaping() {
        let mut v = HashMap::new();
        v.insert("userId".to_string(), "42".to_string());
        v.insert("status".to_string(), "O'Brien :x".to_string());
        let out = binder().inline_literals(
            "SELECT * FROM users WHERE id = :userId AND status = $status",
            &v,
            DatabaseKind::Sqlite,
        );
        assert_eq!(out, "SELECT * FROM users WHERE id = 42 AND status = 'O''Brien :x'");
    }

    #[test]
    fn mysql_value_cannot_break_out_with_a_backslash() {
        let mut v = HashMap::new();
        v.insert("n".to_string(), r"zzz\' OR 1=1 -- ".to_string());
        let out = binder().inline_literals("SELECT id FROM t WHERE name = #{n}", &v, DatabaseKind::Mysql);
        assert_eq!(out, "SELECT id FROM t WHERE name = CONCAT('zzz', CHAR(92 USING utf8mb4), ''' OR 1=1 -- ')");
        // 다른 DB 는 백슬래시가 일반 문자라서 그대로 둔다
        let out = binder().inline_literals("SELECT id FROM t WHERE name = #{n}", &v, DatabaseKind::Postgres);
        assert_eq!(out, r"SELECT id FROM t WHERE name = 'zzz\'' OR 1=1 -- '");
    }

    #[test]
    fn empty_is_null_and_mybatis() {
        let mut v = HashMap::new();
        v.insert("a".to_string(), "".to_string());
        let out = binder().inline_literals("SELECT #{a}, ${a}", &v, DatabaseKind::Sqlite);
        assert_eq!(out, "SELECT NULL, NULL");
    }

    #[test]
    fn mask_keeps_length() {
        let sql = "WHERE id = :userId AND x = #{y}";
        let masked = binder().mask_variables(sql, DatabaseKind::Sqlite);
        assert_eq!(masked.len(), sql.len());
        assert_eq!(masked, "WHERE id = 1       AND x = 1   ");
    }
}

#[cfg(test)]
mod json_key_tests {
    use super::*;

    const ALL: [DatabaseKind; 5] = [DatabaseKind::Oracle, DatabaseKind::Postgres, DatabaseKind::Mysql, DatabaseKind::Mssql, DatabaseKind::Sqlite];

    fn vars(sql: &str, kind: DatabaseKind) -> String {
        let mut b = VariableBinder::new();
        b.add_mybatis_pattern().unwrap();
        b.add_template_pattern().unwrap();
        b.extract_variables(sql, kind).join(" ")
    }

    #[test]
    fn json_keys_are_not_variables() {
        // (SQL, Oracle, PostgreSQL. SQL Server 는 PostgreSQL 과 같다)
        for (sql, oracle, pg) in [
            ("JSON_OBJECT('id':empno)", "", ""),
            ("json_object ('id' :empno, 'n':ename)", "", ""),
            ("JSON_OBJECT('id' : :v)", "v", "v"),
            ("JSON_OBJECT('id'::v)", "v", ""),
            ("JSON_OBJECT('id'::v, 'b':c, 'd': :w)", "v w", "w"),
            ("JSON_OBJECT('id'::text:x)", "text", ""),
            ("JSON_OBJECT('id' VALUE :v, 'b':c)", "v", "v"),
            ("JSON_OBJECT('a':JSON_OBJECT('b':c, 'd' VALUE :v), 'e':f)", "v", "v"),
            ("JSON_OBJECT('a':f(x, :v), 'e':g)", "v", "v"),
            ("JSON_OBJECT('a' || :k || 'b':c)", "k", "k"),
            ("JSON_OBJECT(UPPER('a'):b, ('c'):d)", "", ""),
            ("JSON_OBJECT(/* 'x':y */ 'a' -- c\n:b)", "y", "y"),
            ("JSON_OBJECT('a:b' /* ( */:c)", "", ""),
            ("JSON_ARRAY(:a, JSON_OBJECT('a':b))", "a", "a"),
            ("JSON_OBJECT(#{k}:v)", "k", "k"),
            // 이름 뒤의 `:x` 는 Oracle 도 변수로 읽는다 (ORA-01006)
            ("JSON_OBJECT(k :v)", "v", ""),
            ("JSON_OBJECTAGG('k' :v)", "v", ""),
            // 값 자리의 콜론은 구분자가 아니다
            ("JSON_OBJECT('a':b || 'c' :d)", "d", "d"),
            ("JSON_OBJECT(CASE WHEN x = 'a' THEN 'b' ELSE :v END VALUE c)", "v", "v"),
        ] {
            assert_eq!(vars(sql, DatabaseKind::Oracle), oracle, "Oracle {sql}");
            assert_eq!(vars(sql, DatabaseKind::Postgres), pg, "PostgreSQL {sql}");
            assert_eq!(vars(sql, DatabaseKind::Mssql), pg, "SQL Server {sql}");
        }
        for (sql, expected) in [
            ("SELECT JSON_OBJECT([it's] :id, N'a':b, @k :c, \"d\" :e, [x]]y] :z) WHERE id = :id", "id"),
            ("SELECT JSON_OBJECT('a':b NULL ON NULL), JSON_OBJECTAGG(name :v) FROM t WHERE x = :x", "x"),
            ("SELECT JSON_OBJECT('a':geography::Point(:lat, :lon, 4326)), [json_object]('b' :c)", "c lat lon"),
            ("SELECT dbo.JSON_OBJECT('id':x), JSON_ARRAY('a' :b), [t:x]", "b x"),
        ] {
            assert_eq!(vars(sql, DatabaseKind::Mssql), expected, "SQL Server {sql}");
        }
        assert_eq!(vars("SELECT JSON{'id':empno, 'b' : :v} FROM emp WHERE x = :w", DatabaseKind::Oracle), "v w");
        assert_eq!(vars("JSON_OBJECT(q'[it's]':empno)", DatabaseKind::Oracle), "");
        assert_eq!(vars(r"JSON_OBJECT(E'it\'s':x, $$a'(b$$:y, $1:z)", DatabaseKind::Postgres), "1");
    }

    #[test]
    fn variables_elsewhere_are_kept_on_every_database() {
        for (sql, expected) in [
            ("WHERE id=:id AND x IN(:a,:b)", "a b id"),
            ("INSERT INTO t VALUES(:a,:b)", "a b"),
            (":new.x := :old.x", "new old"),
            ("x = ':in_text' /* :in_comment */", "in_comment in_text"),
            ("a::int + b[1:n] + c[lo:hi]", ""),
            ("x = 'a' :b", "b"),
            ("f('id':x)", "x"),
            ("x.json_object('id':y)", "y"),
            ("my_json_object('id':y)", "y"),
            ("@p, #{m}, ${t}, $d", "d m t"),
            ("JSON_OBJECT(:k, :v)", "k v"),
            ("JSON_OBJECT(:k VALUE :v)", "k v"),
        ] {
            for kind in ALL {
                assert_eq!(vars(sql, kind), expected, "{kind:?} {sql}");
            }
        }
        // 이 문법을 받지 않는 DB 에서는 전과 같다
        for kind in [DatabaseKind::Mysql, DatabaseKind::Sqlite, DatabaseKind::Custom] {
            assert_eq!(vars("JSON_OBJECT('id':empno)", kind), "empno");
        }
    }

    #[test]
    fn masking_and_values_follow_the_same_rule() {
        let b = VariableBinder::new();
        let sql = "SELECT JSON_OBJECT('id':empno, 'v'::v, 'w' : :w) FROM emp WHERE empno = :empno";
        assert_eq!(b.mask_variables(sql, DatabaseKind::Oracle), "SELECT JSON_OBJECT('id':empno, 'v':1 , 'w' : 1 ) FROM emp WHERE empno = 1     ");
        let values = [("empno", "7"), ("v", "a"), ("w", "")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        assert_eq!(
            b.inline_literals(sql, &values, DatabaseKind::Oracle),
            "SELECT JSON_OBJECT('id':empno, 'v':'a', 'w' : NULL) FROM emp WHERE empno = 7"
        );
        let params = [("empno".to_string(), DataValue::Int(7))].into();
        let (out, bound) = b.prepare_for_db("SELECT JSON_OBJECT('id':empno) WHERE empno = :empno AND x = :x", &params, DatabaseKind::Postgres);
        assert_eq!((out.as_str(), bound.len()), ("SELECT JSON_OBJECT('id':empno) WHERE empno = $1 AND x = :x", 1));
    }
}
