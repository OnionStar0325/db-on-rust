use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 자동완성 후보의 분류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompletionKind {
    Keyword,
    Function,
    Database,
    Schema,
    Table,
    View,
    Column,
    /// 저장 프로시저 (함수는 Function)
    Procedure,
    /// 시퀀스
    Sequence,
}

/// 자동완성 아이템
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: Option<String>,
    pub insert_text: Option<String>,
}

#[derive(Default)]
struct TrieNode {
    children: HashMap<char, TrieNode>,
    items: Vec<CompletionItem>,
}

/// 고속 인메모리 자동 완성 색인 엔진
pub struct AutocompleteIndex {
    root: TrieNode,
}

impl Default for AutocompleteIndex {
    fn default() -> Self {
        let mut index = Self {
            root: TrieNode::default(),
        };
        index.load_default_keywords();
        index
    }
}

impl AutocompleteIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// 기본 ANSI/Common SQL 키워드 적재
    fn load_default_keywords(&mut self) {
        let keywords = [
            "SELECT", "FROM", "WHERE", "GROUP BY", "HAVING", "ORDER BY",
            "INSERT INTO", "UPDATE", "DELETE FROM", "JOIN", "LEFT JOIN",
            "RIGHT JOIN", "INNER JOIN", "FULL JOIN", "ON", "AND", "OR",
            "NOT", "IN", "IS NULL", "IS NOT NULL", "BETWEEN", "LIKE",
            "CREATE TABLE", "ALTER TABLE", "DROP TABLE", "TRUNCATE",
            "UNION", "UNION ALL", "LIMIT", "OFFSET", "DISTINCT", "AS",
            "CASE", "WHEN", "THEN", "ELSE", "END", "EXISTS", "INDEX",
        ];

        for kw in keywords {
            self.insert(CompletionItem {
                label: kw.to_string(),
                kind: CompletionKind::Keyword,
                detail: Some("SQL Keyword".to_string()),
                insert_text: None,
            });
        }

        let funcs = [
            "COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "NULLIF",
            "LOWER", "UPPER", "TRIM", "CONCAT", "SUBSTRING", "NOW",
            "CURRENT_TIMESTAMP", "CAST", "ROUND",
        ];

        for func in funcs {
            self.insert(CompletionItem {
                label: func.to_string(),
                kind: CompletionKind::Function,
                detail: Some("SQL Function".to_string()),
                insert_text: Some(format!("{}($0)", func)),
            });
        }
    }

    /// 색인에 아이템 추가
    pub fn insert(&mut self, item: CompletionItem) {
        let key = item.label.to_lowercase();
        let mut node = &mut self.root;

        for ch in key.chars() {
            node = node.children.entry(ch).or_default();
        }

        node.items.push(item);
    }

    /// 접두어(Prefix) 기반 자동완성 목록 검색
    pub fn search(&self, prefix: &str, limit: usize) -> Vec<CompletionItem> {
        let prefix_lower = prefix.to_lowercase();
        let mut node = &self.root;

        for ch in prefix_lower.chars() {
            if let Some(next_node) = node.children.get(&ch) {
                node = next_node;
            } else {
                return Vec::new(); // 매칭되는 항목 없음
            }
        }

        let mut results = Vec::new();
        self.collect_items(node, &mut results, limit);
        results
    }

    fn collect_items(&self, node: &TrieNode, results: &mut Vec<CompletionItem>, limit: usize) {
        if results.len() >= limit {
            return;
        }

        for item in &node.items {
            results.push(item.clone());
            if results.len() >= limit {
                return;
            }
        }

        for child in node.children.values() {
            self.collect_items(child, results, limit);
            if results.len() >= limit {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keyword_search() {
        let index = AutocompleteIndex::default();
        let results = index.search("sel", 10);
        assert!(!results.is_empty());
        assert_eq!(results[0].label, "SELECT");
    }

    #[test]
    fn test_table_insertion_and_search() {
        let mut index = AutocompleteIndex::default();
        index.insert(CompletionItem {
            label: "user_accounts".to_string(),
            kind: CompletionKind::Table,
            detail: Some("Table in public schema".to_string()),
            insert_text: None,
        });

        let results = index.search("user_", 5);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "user_accounts");
    }
}
