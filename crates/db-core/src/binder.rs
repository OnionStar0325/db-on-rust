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
