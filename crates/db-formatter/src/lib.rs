use regex::{Regex, RegexBuilder};

#[derive(Debug, Clone)]
pub struct FormatterConfig {
    pub uppercase_keywords: bool,
    pub indent_spaces: usize,
    pub lines_between_queries: usize,
}

impl Default for FormatterConfig {
    fn default() -> Self {
        Self {
            uppercase_keywords: true,
            indent_spaces: 2,
            lines_between_queries: 2,
        }
    }
}

pub struct SqlFormatter {
    config: FormatterConfig,
}

impl SqlFormatter {
    pub fn new(config: FormatterConfig) -> Self {
        Self { config }
    }

    pub fn format(&self, sql: &str) -> String {
        let mut formatted = sql.trim().to_string();

        let major_clauses = [
            "SELECT", "FROM", "WHERE", "GROUP BY", "HAVING", "ORDER BY",
            "LIMIT", "OFFSET", "UNION", "UNION ALL", "INSERT INTO",
            "VALUES", "UPDATE", "SET", "DELETE FROM", "LEFT JOIN",
            "RIGHT JOIN", "INNER JOIN", "CROSS JOIN", "JOIN",
        ];

        // 1. 주요 절 대문자화 및 줄바꿈 적용
        for clause in &major_clauses {
            let pattern = format!(r"(?i)\b{}\b", regex::escape(clause));
            if let Ok(re) = RegexBuilder::new(&pattern).case_insensitive(true).build() {
                let replacement = if self.config.uppercase_keywords {
                    format!("\n{}", clause)
                } else {
                    format!("\n{}", clause.to_lowercase())
                };
                formatted = re.replace_all(&formatted, replacement.as_str()).to_string();
            }
        }

        // 2. AND / OR 절 처리
        let sub_clauses = ["AND", "OR"];
        let indent = " ".repeat(self.config.indent_spaces);
        for clause in &sub_clauses {
            let pattern = format!(r"(?i)\b{}\b", clause);
            if let Ok(re) = RegexBuilder::new(&pattern).case_insensitive(true).build() {
                let replacement = if self.config.uppercase_keywords {
                    format!("\n{}{}", indent, clause)
                } else {
                    format!("\n{}{}", indent, clause.to_lowercase())
                };
                formatted = re.replace_all(&formatted, replacement.as_str()).to_string();
            }
        }

        // 3. 연속 공백 및 빈 줄 정리
        let multi_newline = Regex::new(r"\n\s*\n+").unwrap();
        formatted = multi_newline.replace_all(&formatted, "\n").to_string();

        formatted.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_sql_formatting() {
        let formatter = SqlFormatter::new(FormatterConfig::default());
        let sql = "select id, name from users where status = 1 and age > 20 order by id desc";
        let formatted = formatter.format(sql);

        assert!(formatted.contains("SELECT id, name"));
        assert!(formatted.contains("\nFROM users"));
        assert!(formatted.contains("\nWHERE status = 1"));
        assert!(formatted.contains("\n  AND age > 20"));
        assert!(formatted.contains("\nORDER BY id desc"));
    }
}
