use crate::error::DbError;
use crate::model::{BoundValue, DataValue, DatabaseKind};
use regex::Regex;
use std::collections::{HashMap, HashSet};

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

/// SQL 변수 바인더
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

    /// SQL에서 감지된 모든 고유 변수명 목록 추출
    pub fn extract_variables(&self, sql: &str) -> Vec<String> {
        let mut vars = HashSet::new();

        for rule in &self.patterns {
            for caps in rule.regex.captures_iter(sql) {
                if let Some(m) = caps.name("name") {
                    vars.insert(m.as_str().to_string());
                } else if caps.len() > 1 {
                    vars.insert(caps.get(1).unwrap().as_str().to_string());
                }
            }
        }

        let mut sorted_vars: Vec<String> = vars.into_iter().collect();
        sorted_vars.sort();
        sorted_vars
    }

    /// 바인딩 변수를 같은 길이의 더미 값("1" + 공백)으로 마스킹한다.
    /// 구문 검사 시 라인/컬럼 위치를 유지하기 위한 용도.
    pub fn mask_variables(&self, sql: &str) -> String {
        let mut out = sql.to_string();
        for rule in &self.patterns {
            let snapshot = out.clone();
            let mut spans: Vec<(usize, usize)> = Vec::new();
            for caps in rule.regex.captures_iter(&snapshot) {
                if let Some(m) = caps.name("full").or_else(|| caps.get(0)) {
                    spans.push((m.start(), m.end()));
                }
            }
            for (start, end) in spans.into_iter().rev() {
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
            let snapshot = out.clone();
            let mut edits: Vec<(usize, usize, String)> = Vec::new();
            for caps in rule.regex.captures_iter(&snapshot) {
                let name = caps
                    .name("name")
                    .or_else(|| caps.get(1))
                    .map(|m| m.as_str())
                    .unwrap_or("");
                let Some(raw) = values.get(name) else { continue };
                let Some(span) = caps.name("full").or_else(|| caps.get(0)) else { continue };
                literals.push(to_sql_literal(raw, target_db));
                edits.push((span.start(), span.end(), format!("\u{1}{}\u{1}", literals.len() - 1)));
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

        // 모든 패턴에 대해 매칭된 변수를 DBMS 플레이스홀더로 치환
        for rule in &self.patterns {
            let replaced = rule.regex.replace_all(&final_sql, |caps: &regex::Captures| {
                let var_name = if let Some(m) = caps.name("name") {
                    m.as_str()
                } else {
                    caps.get(1).map_or("", |m| m.as_str())
                };

                let full_matched = if let Some(m) = caps.name("full") {
                    m.as_str()
                } else {
                    caps.get(0).unwrap().as_str()
                };

                if let Some(val) = params.get(var_name) {
                    bound_values.push(BoundValue {
                        name: var_name.to_string(),
                        value: val.clone(),
                    });

                    // DBMS별 플레이스홀더 생성
                    let placeholder = match target_db {
                        DatabaseKind::Postgres => format!("${}", param_index),
                        DatabaseKind::Mysql | DatabaseKind::Sqlite => "?".to_string(),
                        DatabaseKind::Mssql => format!("@p{}", param_index),
                        DatabaseKind::Oracle => format!(":{}", param_index),
                        DatabaseKind::Custom => "?".to_string(),
                    };

                    param_index += 1;
                    caps.get(0).unwrap().as_str().replace(full_matched, &placeholder)
                } else {
                    // 매칭되는 값이 없으면 원본 유지
                    caps.get(0).unwrap().as_str().to_string()
                }
            });

            final_sql = replaced.to_string();
        }

        (final_sql, bound_values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_variable_extraction() {
        let binder = VariableBinder::default();
        let sql = "SELECT * FROM users WHERE id = :user_id AND dept_id = $dept AND age > :min_age";
        let vars = binder.extract_variables(sql);

        assert_eq!(vars, vec!["dept", "min_age", "user_id"]);
    }

    #[test]
    fn test_custom_mybatis_variable() {
        let mut binder = VariableBinder::default();
        binder.add_mybatis_pattern().unwrap();

        let sql = "SELECT * FROM orders WHERE order_no = #{orderNo} AND status = :status";
        let vars = binder.extract_variables(sql);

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
        return trimmed.to_string();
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
        let masked = binder().mask_variables(sql);
        assert_eq!(masked.len(), sql.len());
        assert_eq!(masked, "WHERE id = 1       AND x = 1   ");
    }
}
