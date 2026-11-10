use crate::error::DbError;
use crate::model::{DataValue, DatabaseKind};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 단일 행의 변경 상태
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RowChangeAction {
    Update,
    Insert,
    Delete,
}

/// 변경된 셀 정보
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellDiff {
    pub column_name: String,
    pub original_value: DataValue,
    pub new_value: DataValue,
}

/// 단일 행의 변경 정보 (Primary Key 기준)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowDiff {
    pub table_name: String,
    pub schema_name: Option<String>,
    pub action: RowChangeAction,
    /// 복합 PK일 수 있으므로 컬럼명 -> 값 맵
    pub primary_keys: HashMap<String, DataValue>,
    /// 변경된 셀들 (Update 시 사용)
    pub changed_cells: Vec<CellDiff>,
    /// 신규 삽입될 전체 컬럼 및 값 (Insert 시 사용)
    pub insert_values: HashMap<String, DataValue>,
}

pub struct SqlReverseGenerator;

impl SqlReverseGenerator {
    /// 단일 RowDiff를 실제 실행 가능한 SQL 구문으로 역생성
    pub fn generate_sql(diff: &RowDiff, dialect: DatabaseKind) -> Result<String, DbError> {
        let table_identifier = if let Some(schema) = &diff.schema_name {
            format!("{}.{}", Self::escape_identifier(schema, dialect), Self::escape_identifier(&diff.table_name, dialect))
        } else {
            Self::escape_identifier(&diff.table_name, dialect)
        };

        match diff.action {
            RowChangeAction::Update => {
                if diff.changed_cells.is_empty() {
                    return Err(DbError::Other("No cells changed in update".to_string()));
                }

                let set_clauses: Vec<String> = diff
                    .changed_cells
                    .iter()
                    .map(|c| {
                        format!(
                            "{} = {}",
                            Self::escape_identifier(&c.column_name, dialect),
                            Self::value_to_sql_literal(&c.new_value)
                        )
                    })
                    .collect();

                let where_clauses = Self::build_where_clause(&diff.primary_keys, &diff.changed_cells, dialect)?;

                Ok(format!(
                    "UPDATE {} SET {} WHERE {};",
                    table_identifier,
                    set_clauses.join(", "),
                    where_clauses
                ))
            }

            RowChangeAction::Insert => {
                // 모든 컬럼이 비어 있으면 DB 기본값으로만 한 행을 삽입한다
                if diff.insert_values.is_empty() {
                    return match dialect {
                        DatabaseKind::Mysql => Ok(format!("INSERT INTO {} () VALUES ();", table_identifier)),
                        DatabaseKind::Oracle => Err(DbError::Other(
                            "Oracle requires at least one column value for INSERT".to_string(),
                        )),
                        _ => Ok(format!("INSERT INTO {} DEFAULT VALUES;", table_identifier)),
                    };
                }

                // HashMap 순서는 비결정적이므로 컬럼명 순으로 정렬해 항상 같은 SQL 을 만든다
                let mut entries: Vec<(&String, &DataValue)> = diff.insert_values.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));

                let cols: Vec<String> = entries.iter().map(|(c, _)| Self::escape_identifier(c, dialect)).collect();
                let vals: Vec<String> = entries.iter().map(|(_, v)| Self::value_to_sql_literal(v)).collect();

                Ok(format!(
                    "INSERT INTO {} ({}) VALUES ({});",
                    table_identifier,
                    cols.join(", "),
                    vals.join(", ")
                ))
            }

            RowChangeAction::Delete => {
                let where_clauses = Self::build_where_clause(&diff.primary_keys, &diff.changed_cells, dialect)?;
                Ok(format!("DELETE FROM {} WHERE {};", table_identifier, where_clauses))
            }
        }
    }

    /// 식별자 Escaping (DBMS별 따옴표/백틱 규격)
    fn escape_identifier(name: &str, dialect: DatabaseKind) -> String {
        match dialect {
            DatabaseKind::Mysql => format!("`{}`", name.replace('`', "``")),
            DatabaseKind::Mssql => format!("[{}]", name.replace(']', "]]")),
            DatabaseKind::Postgres | DatabaseKind::Sqlite | DatabaseKind::Oracle | DatabaseKind::Custom => {
                format!("\"{}\"", name.replace('"', "\"\""))
            }
        }
    }

    /// 리터럴 값 변환
    fn value_to_sql_literal(value: &DataValue) -> String {
        match value {
            DataValue::Null => "NULL".to_string(),
            DataValue::Bool(b) => if *b { "TRUE".to_string() } else { "FALSE".to_string() },
            DataValue::Int(i) => i.to_string(),
            DataValue::Float(f) => f.to_string(),
            DataValue::Text(s) => format!("'{}'", s.replace('\'', "''")),
            DataValue::Json(j) => format!("'{}'", j.to_string().replace('\'', "''")),
            DataValue::DateTime(dt) => format!("'{}'", dt.replace('\'', "''")),
            DataValue::Bytes(b) => format!("X'{}'", hex::encode(b)),
        }
    }

    /// WHERE 조건절 생성 (Primary Key가 있으면 PK 기준, 없으면 낙관적 락으로 원본 값 매칭)
    fn build_where_clause(
        pks: &HashMap<String, DataValue>,
        changed_cells: &[CellDiff],
        dialect: DatabaseKind,
    ) -> Result<String, DbError> {
        let mut clauses = Vec::new();

        if !pks.is_empty() {
            // HashMap 순서는 비결정적이므로 컬럼명 순으로 정렬해 항상 같은 SQL 을 만든다
            let mut keys: Vec<&String> = pks.keys().collect();
            keys.sort();
            for pk_col in keys {
                let pk_val = &pks[pk_col];
                clauses.push(match pk_val {
                    DataValue::Null => format!("{} IS NULL", Self::escape_identifier(pk_col, dialect)),
                    other => format!(
                        "{} = {}",
                        Self::escape_identifier(pk_col, dialect),
                        Self::value_to_sql_literal(other)
                    ),
                });
            }
        } else {
            // PK가 없을 경우 충돌 방지를 위해 변경 전 모든 셀을 WHERE 조건에 대입
            for cell in changed_cells {
                let val_str = match &cell.original_value {
                    DataValue::Null => format!("{} IS NULL", Self::escape_identifier(&cell.column_name, dialect)),
                    other => format!(
                        "{} = {}",
                        Self::escape_identifier(&cell.column_name, dialect),
                        Self::value_to_sql_literal(other)
                    ),
                };
                clauses.push(val_str);
            }
        }

        if clauses.is_empty() {
            return Err(DbError::Other("Cannot generate safe WHERE clause: no PK or original values found".to_string()));
        }

        Ok(clauses.join(" AND "))
    }
}

// 16진수 인코딩용 경량 모듈
mod hex {
    pub fn encode(data: &[u8]) -> String {
        data.iter().map(|b| format!("{:02X}", b)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_update_sql_generation() {
        let mut pks = HashMap::new();
        pks.insert("id".to_string(), DataValue::Int(100));

        let diff = RowDiff {
            table_name: "users".to_string(),
            schema_name: Some("public".to_string()),
            action: RowChangeAction::Update,
            primary_keys: pks,
            changed_cells: vec![
                CellDiff {
                    column_name: "nickname".to_string(),
                    original_value: DataValue::Text("old_nick".to_string()),
                    new_value: DataValue::Text("new_nick".to_string()),
                }
            ],
            insert_values: HashMap::new(),
        };

        let sql = SqlReverseGenerator::generate_sql(&diff, DatabaseKind::Postgres).unwrap();
        assert_eq!(sql, "UPDATE \"public\".\"users\" SET \"nickname\" = 'new_nick' WHERE \"id\" = 100;");
    }
}
