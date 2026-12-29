use crate::error::DbError;
use crate::literal::{number_literal, plain_number, quote_string};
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
                            Self::value_to_sql_literal(&c.new_value, dialect)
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
                let vals: Vec<String> = entries.iter().map(|(_, v)| Self::value_to_sql_literal(v, dialect)).collect();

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

    /// 문장 재사용(바인드 변수) 방식의 SQL 과 바인드 값. 값 자리는 모두 자리표시자로 만들어, 같은 모양의 변경이
    /// 같은 문장을 쓰게 한다 (DB 가 실행 계획/커서를 재사용).
    /// - UPDATE: `SET 컬럼 = ?` 와 PK 조건(`WHERE PK = ?`)
    /// - INSERT: `VALUES (?, ?, ...)` (컬럼은 이름순)
    /// - DELETE: PK 조건(`WHERE PK = ?`)
    ///
    /// PK 가 없는 UPDATE/DELETE 는 원본 값 비교가 필요하므로, 값 없는 INSERT 는 DB 기본값 문법이므로 리터럴 방식 그대로 만든다.
    pub fn generate_bound(diff: &RowDiff, dialect: DatabaseKind) -> Result<(String, Vec<DataValue>), DbError> {
        let literal = match diff.action {
            RowChangeAction::Insert => diff.insert_values.is_empty(),
            RowChangeAction::Update | RowChangeAction::Delete => diff.primary_keys.is_empty(),
        };
        if literal {
            return Ok((Self::generate_sql(diff, dialect)?, Vec::new()));
        }
        let table_identifier = match &diff.schema_name {
            Some(schema) => format!("{}.{}", Self::escape_identifier(schema, dialect), Self::escape_identifier(&diff.table_name, dialect)),
            None => Self::escape_identifier(&diff.table_name, dialect),
        };
        let mut values: Vec<DataValue> = Vec::new();
        let bind = |v: &DataValue, values: &mut Vec<DataValue>| -> String {
            let (v, wrap) = Self::bind_value(v, dialect);
            values.push(v);
            let ph = Self::placeholder(dialect, values.len());
            match wrap {
                Some(fmt) => format!("{}({ph}, '{}')", fmt.0, fmt.1),
                None => ph,
            }
        };
        // PK 조건 (NULL 은 바인드할 수 없어 IS NULL)
        let pk_where = |values: &mut Vec<DataValue>| -> String {
            let mut keys: Vec<&String> = diff.primary_keys.keys().collect();
            keys.sort();
            keys.into_iter()
                .map(|k| match &diff.primary_keys[k] {
                    DataValue::Null => format!("{} IS NULL", Self::escape_identifier(k, dialect)),
                    v => format!("{} = {}", Self::escape_identifier(k, dialect), bind(&Self::bind_key(v, dialect), values)),
                })
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let sql = match diff.action {
            RowChangeAction::Update => {
                if diff.changed_cells.is_empty() {
                    return Err(DbError::Other("No cells changed in update".to_string()));
                }
                let set_clauses: Vec<String> = diff
                    .changed_cells
                    .iter()
                    .map(|c| format!("{} = {}", Self::escape_identifier(&c.column_name, dialect), bind(&c.new_value, &mut values)))
                    .collect();
                let where_clause = pk_where(&mut values);
                format!("UPDATE {} SET {} WHERE {};", table_identifier, set_clauses.join(", "), where_clause)
            }
            RowChangeAction::Insert => {
                // HashMap 순서는 비결정적이므로 컬럼명 순으로 정렬해 같은 컬럼 구성이면 항상 같은 문장
                let mut entries: Vec<(&String, &DataValue)> = diff.insert_values.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let cols: Vec<String> = entries.iter().map(|(c, _)| Self::escape_identifier(c, dialect)).collect();
                let vals: Vec<String> = entries.iter().map(|(_, v)| bind(v, &mut values)).collect();
                format!("INSERT INTO {} ({}) VALUES ({});", table_identifier, cols.join(", "), vals.join(", "))
            }
            RowChangeAction::Delete => {
                let where_clause = pk_where(&mut values);
                format!("DELETE FROM {} WHERE {};", table_identifier, where_clause)
            }
        };
        Ok((sql, values))
    }

    /// n 번째(1부터) 바인드 자리표시자
    pub fn placeholder(dialect: DatabaseKind, n: usize) -> String {
        match dialect {
            DatabaseKind::Postgres => format!("${n}"),
            DatabaseKind::Mssql => format!("@P{n}"),
            DatabaseKind::Oracle => format!(":{n}"),
            DatabaseKind::Mysql | DatabaseKind::Sqlite | DatabaseKind::Custom => "?".to_string(),
        }
    }

    /// WHERE 에 바인드할 값. SQL Server 는 REAL 컬럼을 배정밀도 값과 비교하면 컬럼을 배정밀도로 넓혀, 0.1 로 읽은 행을 0.1 로 찾지
    /// 못한다. 단정밀도로 나타낼 수 있는 값은 글자로 보내 서버가 컬럼 형식으로 바꾸게 한다 (나머지는 `bind_value`)
    fn bind_key(v: &DataValue, dialect: DatabaseKind) -> DataValue {
        match v {
            DataValue::Float(f) if dialect == DatabaseKind::Mssql && is_single(*f) && plain_number(*f, dialect).is_none() => DataValue::Text(format!("{f:e}")),
            other => other.clone(),
        }
    }

    /// WHERE 에 쓸 리터럴. PostgreSQL 은 REAL 컬럼을 숫자 리터럴과 비교하면 배정밀도로 넓혀 비교하므로 (0.1 인 행을 0.1 로 찾지 못한다)
    /// 따옴표로 감싸 컬럼 형식으로 읽게 한다. SQL Server 도 지수 리터럴에서 그렇다 (십진수 리터럴은 컬럼 형식으로 바꾼다)
    fn key_literal(v: &DataValue, dialect: DatabaseKind) -> String {
        match v {
            DataValue::Float(f) if dialect == DatabaseKind::Postgres => format!("'{}'", number_literal(*f, dialect).trim_matches('\'')),
            DataValue::Float(f) if dialect == DatabaseKind::Mssql && is_single(*f) && plain_number(*f, dialect).is_none() => format!("'{f:e}'"),
            other => Self::value_to_sql_literal(other, dialect),
        }
    }

    /// 바인드할 값과, 자리표시자를 감쌀 변환 함수 (Oracle 날짜: 세션 NLS 와 상관없이 형식을 지정)
    fn bind_value(v: &DataValue, dialect: DatabaseKind) -> (DataValue, Option<(&'static str, &'static str)>) {
        match (v, dialect) {
            // SQL Server: 배정밀도로 바인드하면 DECIMAL 컬럼에 0.1 이 0.10000000000000000555 로 저장된다. 글자는 컬럼 형식으로 정확히 바뀐다
            (DataValue::Float(f), DatabaseKind::Mssql) => (plain_number(*f, dialect).map_or(v.clone(), DataValue::Text), None),
            // BOOLEAN 이 없거나 숫자 플래그로 쓰는 DB
            (DataValue::Bool(b), DatabaseKind::Oracle | DatabaseKind::Mssql) => (DataValue::Int(*b as i64), None),
            (DataValue::DateTime(dt), DatabaseKind::Oracle) => {
                let s = dt.trim();
                let has_fraction = s.contains('.');
                let has_tz = s.len() > 6 && {
                    let tail = &s[s.len() - 6..];
                    (tail.starts_with('+') || tail.starts_with('-')) && tail.as_bytes()[3] == b':'
                };
                let wrap = match (has_tz, has_fraction) {
                    (true, true) => ("TO_TIMESTAMP_TZ", "YYYY-MM-DD HH24:MI:SS.FF TZH:TZM"),
                    (true, false) => ("TO_TIMESTAMP_TZ", "YYYY-MM-DD HH24:MI:SS TZH:TZM"),
                    (false, true) => ("TO_TIMESTAMP", "YYYY-MM-DD HH24:MI:SS.FF"),
                    (false, false) => ("TO_TIMESTAMP", "YYYY-MM-DD HH24:MI:SS"),
                };
                (DataValue::Text(s.to_string()), Some(wrap))
            }
            (other, _) => (other.clone(), None),
        }
    }

    /// 화면·로그용: 문장 뒤에 바인드 값을 주석으로 붙인다 (`-- :1 = 'a', :2 = 10`). 바인드 값이 없으면 문장 그대로
    pub fn describe_bound(sql: &str, values: &[DataValue], dialect: DatabaseKind) -> String {
        if values.is_empty() {
            return sql.to_string();
        }
        let shown: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let name = match dialect {
                    DatabaseKind::Mysql | DatabaseKind::Sqlite | DatabaseKind::Custom => format!("?{}", i + 1),
                    _ => Self::placeholder(dialect, i + 1),
                };
                let lit = Self::value_to_sql_literal(v, dialect).replace(['\r', '\n'], " ");
                format!("{name} = {lit}")
            })
            .collect();
        format!("{sql} -- {}", shown.join(", "))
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

    /// 리터럴 값 변환 (DBMS 별로 불리언/바이너리/날짜 표기가 다르다)
    fn value_to_sql_literal(value: &DataValue, dialect: DatabaseKind) -> String {
        match value {
            DataValue::Null => "NULL".to_string(),
            DataValue::Bool(b) => match dialect {
                // BOOLEAN 리터럴이 없거나(Oracle < 23c, SQL Server) 숫자형 플래그로 쓰는 DB
                DatabaseKind::Oracle | DatabaseKind::Mssql => if *b { "1" } else { "0" }.to_string(),
                _ => if *b { "TRUE" } else { "FALSE" }.to_string(),
            },
            DataValue::Int(i) => i.to_string(),
            DataValue::UInt(u) => u.to_string(),
            DataValue::Float(f) => number_literal(*f, dialect),
            // 문자열 계열은 quote_string 으로 만든다 (MySQL 의 백슬래시 이스케이프까지 처리)
            DataValue::Text(s) => match dialect {
                DatabaseKind::Mssql => format!("N'{}'", s.replace('\'', "''")),
                _ => quote_string(s, dialect),
            },
            DataValue::Json(j) => quote_string(&j.to_string(), dialect),
            DataValue::DateTime(dt) => match dialect {
                DatabaseKind::Oracle => Self::oracle_datetime_literal(dt),
                _ => quote_string(dt, dialect),
            },
            DataValue::Bytes(b) => match dialect {
                DatabaseKind::Oracle => format!("HEXTORAW('{}')", hex::encode(b)),
                DatabaseKind::Mssql => format!("0x{}", hex::encode(b)),
                DatabaseKind::Postgres => format!("'\\x{}'::bytea", hex::encode(b)),
                _ => format!("X'{}'", hex::encode(b)),
            },
        }
    }

    /// Oracle 은 문자열을 날짜 컬럼에 암묵 변환할 때 세션 NLS 설정에 의존하므로, 형식을 명시한다.
    /// 입력 형식: `YYYY-MM-DD HH24:MI:SS[.FFFFFF][ +HH:MM]`
    fn oracle_datetime_literal(dt: &str) -> String {
        let s = dt.trim().replace('\'', "''");
        let has_fraction = s.contains('.');
        // 끝의 UTC 오프셋( +09:00 / -05:00 ) 여부
        let has_tz = s.len() > 6 && {
            let tail = &s[s.len() - 6..];
            (tail.starts_with('+') || tail.starts_with('-')) && tail.as_bytes()[3] == b':'
        };
        match (has_tz, has_fraction) {
            (true, true) => format!("TO_TIMESTAMP_TZ('{s}', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM')"),
            (true, false) => format!("TO_TIMESTAMP_TZ('{s}', 'YYYY-MM-DD HH24:MI:SS TZH:TZM')"),
            (false, true) => format!("TO_TIMESTAMP('{s}', 'YYYY-MM-DD HH24:MI:SS.FF')"),
            (false, false) => format!("TO_TIMESTAMP('{s}', 'YYYY-MM-DD HH24:MI:SS')"),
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
                        Self::key_literal(other, dialect)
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
                        Self::key_literal(other, dialect)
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

/// 단정밀도(REAL) 컬럼에서 읽은 값일 수 있는지: 단정밀도로 옮겨도 가장 짧은 표기가 같다
fn is_single(f: f64) -> bool {
    (f as f32).to_string() == f.to_string()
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

    #[test]
    fn bound_update_uses_placeholders_for_set_and_pk_only() {
        let diff = RowDiff {
            table_name: "EMP".into(),
            schema_name: None,
            action: RowChangeAction::Update,
            primary_keys: HashMap::from([("ID".to_string(), DataValue::Int(7)), ("DEPT".to_string(), DataValue::Text("A".into()))]),
            changed_cells: vec![
                CellDiff { column_name: "NAME".into(), original_value: DataValue::Text("x".into()), new_value: DataValue::Text("y".into()) },
                CellDiff { column_name: "HIRED".into(), original_value: DataValue::Null, new_value: DataValue::DateTime("2024-05-06 07:08:09".into()) },
                CellDiff { column_name: "OK".into(), original_value: DataValue::Null, new_value: DataValue::Bool(true) },
            ],
            insert_values: HashMap::new(),
        };
        let (sql, vals) = SqlReverseGenerator::generate_bound(&diff, DatabaseKind::Oracle).unwrap();
        assert_eq!(
            sql,
            "UPDATE \"EMP\" SET \"NAME\" = :1, \"HIRED\" = TO_TIMESTAMP(:2, 'YYYY-MM-DD HH24:MI:SS'), \"OK\" = :3 WHERE \"DEPT\" = :4 AND \"ID\" = :5;"
        );
        assert_eq!(vals[2], DataValue::Int(1));
        assert_eq!(vals.len(), 5);
        let (pg, _) = SqlReverseGenerator::generate_bound(&diff, DatabaseKind::Postgres).unwrap();
        assert!(pg.contains("\"NAME\" = $1") && pg.ends_with("\"ID\" = $5;"), "{pg}");
        let (ms, _) = SqlReverseGenerator::generate_bound(&diff, DatabaseKind::Mssql).unwrap();
        assert!(ms.starts_with("UPDATE [EMP] SET [NAME] = @P1") && ms.ends_with("[ID] = @P5;"), "{ms}");
        let (my, _) = SqlReverseGenerator::generate_bound(&diff, DatabaseKind::Mysql).unwrap();
        assert_eq!(my.matches('?').count(), 5);
        // 같은 컬럼을 고친 다른 행은 같은 문장 (재사용)
        let mut other = diff.clone();
        other.primary_keys.insert("ID".into(), DataValue::Int(8));
        assert_eq!(SqlReverseGenerator::generate_bound(&other, DatabaseKind::Oracle).unwrap().0, sql);
        // 표시: 문장 뒤 주석으로 값
        let shown = SqlReverseGenerator::describe_bound("UPDATE t SET a = ? WHERE id = ?;", &[DataValue::Text("o'k".into()), DataValue::Int(3)], DatabaseKind::Mysql);
        assert_eq!(shown, "UPDATE t SET a = ? WHERE id = ?; -- ?1 = 'o''k', ?2 = 3");
        // DELETE: PK 조건만 바인드
        let mut del = diff.clone();
        del.action = RowChangeAction::Delete;
        let (dsql, dvals) = SqlReverseGenerator::generate_bound(&del, DatabaseKind::Oracle).unwrap();
        assert_eq!(dsql, "DELETE FROM \"EMP\" WHERE \"DEPT\" = :1 AND \"ID\" = :2;");
        assert_eq!(dvals, vec![DataValue::Text("A".into()), DataValue::Int(7)]);
        // INSERT: 값 모두 바인드 (컬럼은 이름순, Oracle 날짜는 TO_TIMESTAMP)
        let ins = RowDiff {
            action: RowChangeAction::Insert,
            primary_keys: HashMap::new(),
            changed_cells: vec![],
            insert_values: HashMap::from([
                ("NAME".to_string(), DataValue::Text("n".into())),
                ("ID".to_string(), DataValue::Int(9)),
                ("HIRED".to_string(), DataValue::DateTime("2024-05-06 07:08:09".into())),
            ]),
            ..diff.clone()
        };
        let (isql, ivals) = SqlReverseGenerator::generate_bound(&ins, DatabaseKind::Oracle).unwrap();
        assert_eq!(isql, "INSERT INTO \"EMP\" (\"HIRED\", \"ID\", \"NAME\") VALUES (TO_TIMESTAMP(:1, 'YYYY-MM-DD HH24:MI:SS'), :2, :3);");
        assert_eq!(ivals.len(), 3);
        assert_eq!(SqlReverseGenerator::generate_bound(&ins, DatabaseKind::Mssql).unwrap().0, "INSERT INTO [EMP] ([HIRED], [ID], [NAME]) VALUES (@P1, @P2, @P3);");
        // 값 없는 INSERT, PK 없는 UPDATE/DELETE 는 리터럴 그대로
        let empty = RowDiff { insert_values: HashMap::new(), ..ins.clone() };
        assert!(SqlReverseGenerator::generate_bound(&empty, DatabaseKind::Postgres).unwrap().1.is_empty());
        let mut nopk = diff.clone();
        nopk.primary_keys.clear();
        assert!(SqlReverseGenerator::generate_bound(&nopk, DatabaseKind::Oracle).unwrap().1.is_empty());
    }

    #[test]
    fn single_precision_keys_compare_in_the_column_type() {
        let diff = |v: f64| RowDiff {
            table_name: "t".into(),
            schema_name: None,
            action: RowChangeAction::Update,
            primary_keys: HashMap::from([("r".to_string(), DataValue::Float(v))]),
            changed_cells: vec![CellDiff { column_name: "r".into(), original_value: DataValue::Null, new_value: DataValue::Float(v) }],
            insert_values: HashMap::new(),
        };
        // PostgreSQL: 조건만 따옴표로 감싼다
        assert_eq!(SqlReverseGenerator::generate_sql(&diff(0.1), DatabaseKind::Postgres).unwrap(), "UPDATE \"t\" SET \"r\" = 0.1 WHERE \"r\" = '0.1';");
        for kind in [DatabaseKind::Mssql, DatabaseKind::Oracle, DatabaseKind::Mysql, DatabaseKind::Sqlite] {
            assert!(SqlReverseGenerator::generate_sql(&diff(0.1), kind).unwrap().ends_with(" = 0.1;"), "{kind:?}");
        }
        // PK 가 없는 표의 원본 값 비교도 같다
        let mut nopk = diff(0.1);
        nopk.primary_keys.clear();
        nopk.changed_cells[0].original_value = DataValue::Float(0.1);
        assert!(SqlReverseGenerator::generate_sql(&nopk, DatabaseKind::Postgres).unwrap().ends_with("WHERE \"r\" = '0.1';"));
        // SQL Server 바인드: 글자로 보내 컬럼 형식(REAL, FLOAT, DECIMAL)으로 정확히 바꾸게 한다
        let bound = |v: f64, kind| SqlReverseGenerator::generate_bound(&diff(v), kind).unwrap().1;
        assert_eq!(bound(0.1, DatabaseKind::Mssql), [DataValue::Text("0.1".into()), DataValue::Text("0.1".into())]);
        assert_eq!(bound(0.30000000000000004, DatabaseKind::Mssql)[1], DataValue::Text("0.30000000000000004".into()));
        // 십진수에 담기지 않는 값: 단정밀도일 수 있으면 조건만 글자로, 아니면 배정밀도로
        assert_eq!(bound(1e-40, DatabaseKind::Mssql), [DataValue::Float(1e-40), DataValue::Text("1e-40".into())]);
        assert_eq!(bound(1e300, DatabaseKind::Mssql), [DataValue::Float(1e300), DataValue::Float(1e300)]);
        // 리터럴 조건도 같다
        let sql = |v: f64, kind| SqlReverseGenerator::generate_sql(&diff(v), kind).unwrap();
        assert_eq!(sql(1e-40, DatabaseKind::Mssql), "UPDATE [t] SET [r] = 1e-40 WHERE [r] = '1e-40';");
        assert_eq!(sql(1e300, DatabaseKind::Mssql), "UPDATE [t] SET [r] = 1e300 WHERE [r] = 1e300;");
        assert_eq!(sql(1e300, DatabaseKind::Mysql), "UPDATE `t` SET `r` = 1e300 WHERE `r` = 1e300;");
        assert_eq!(sql(1e300, DatabaseKind::Oracle), "UPDATE \"t\" SET \"r\" = 1e300d WHERE \"r\" = 1e300d;");
        assert_eq!(sql(1e300, DatabaseKind::Postgres), "UPDATE \"t\" SET \"r\" = 1e300 WHERE \"r\" = '1e300';");
        assert_eq!(sql(-0.0, DatabaseKind::Postgres), "UPDATE \"t\" SET \"r\" = '-0' WHERE \"r\" = '-0';");
        assert_eq!(bound(0.1, DatabaseKind::Oracle)[1], DataValue::Float(0.1));
    }

    #[test]
    fn unsigned_integers_are_written_without_quotes() {
        let v: DataValue = serde_json::from_str(r#"{"type":"UInt","value":18446744073709551615}"#).unwrap();
        assert_eq!(v, DataValue::UInt(u64::MAX));
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&v, DatabaseKind::Mysql), "18446744073709551615");
    }

    #[test]
    fn dialect_specific_literals() {
        let b = DataValue::Bool(true);
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&b, DatabaseKind::Oracle), "1");
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&b, DatabaseKind::Mssql), "1");
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&b, DatabaseKind::Postgres), "TRUE");
        let bytes = DataValue::Bytes(vec![0xDE, 0xAD]);
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&bytes, DatabaseKind::Oracle), "HEXTORAW('DEAD')");
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&bytes, DatabaseKind::Mssql), "0xDEAD");

        // MySQL: 백슬래시는 리터럴 밖으로 뺀다 (기본 설정에서 `\'` 가 문자열을 끝내지 못하게). 다른 DB 는 그대로
        let text = DataValue::Text(r"a\'b".to_string());
        assert_eq!(
            SqlReverseGenerator::value_to_sql_literal(&text, DatabaseKind::Mysql),
            "CONCAT('a', CHAR(92 USING utf8mb4), '''b')"
        );
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&text, DatabaseKind::Postgres), r"'a\''b'");
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&text, DatabaseKind::Mssql), r"N'a\''b'");
        let json = DataValue::Json(serde_json::json!({ "p": r"C:\d" }));
        assert_eq!(
            SqlReverseGenerator::value_to_sql_literal(&json, DatabaseKind::Mysql),
            r#"CONCAT('{"p":"C:', CHAR(92, 92 USING utf8mb4), 'd"}')"#
        );
        assert_eq!(SqlReverseGenerator::value_to_sql_literal(&json, DatabaseKind::Postgres), r#"'{"p":"C:\\d"}'"#);

        let dt = DataValue::DateTime("2024-05-06 07:08:09".to_string());
        assert_eq!(
            SqlReverseGenerator::value_to_sql_literal(&dt, DatabaseKind::Oracle),
            "TO_TIMESTAMP('2024-05-06 07:08:09', 'YYYY-MM-DD HH24:MI:SS')"
        );
        let dt = DataValue::DateTime("2024-05-06 07:08:09.123456 +09:00".to_string());
        assert_eq!(
            SqlReverseGenerator::value_to_sql_literal(&dt, DatabaseKind::Oracle),
            "TO_TIMESTAMP_TZ('2024-05-06 07:08:09.123456 +09:00', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM')"
        );
    }
}
