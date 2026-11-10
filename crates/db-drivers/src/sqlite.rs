use async_trait::async_trait;
use db_core::{
    BoundValue, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RowData, SchemaProvider, TableMeta,
};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::task;
use tokio_util::sync::CancellationToken;

pub struct SqliteDriver;

#[async_trait]
impl DbDriver for SqliteDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Sqlite
    }

    fn display_name(&self) -> &'static str {
        "SQLite (Embedded Native)"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        let path = parse_sqlite_path(connection_url);
        let conn = task::spawn_blocking(move || {
            if path == ":memory:" {
                Connection::open_in_memory()
            } else {
                if let Some(parent) = Path::new(&path).parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                Connection::open(&path)
            }
        })
        .await
        .map_err(|e| DbError::ConnectionError(e.to_string()))?
        .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        Ok(Box::new(SqliteConnection {
            conn: Arc::new(Mutex::new(conn)),
        }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        let path = parse_sqlite_path(connection_url);
        let conn = task::spawn_blocking(move || {
            if path == ":memory:" {
                Connection::open_in_memory()
            } else {
                Connection::open(&path)
            }
        })
        .await
        .map_err(|e| DbError::ConnectionError(e.to_string()))?
        .map_err(|e| DbError::ConnectionError(e.to_string()))?;

        Ok(Box::new(SqliteSchemaProvider {
            conn: Arc::new(Mutex::new(conn)),
        }))
    }
}

fn parse_sqlite_path(url: &str) -> String {
    let clean = url.trim();
    if clean.starts_with("sqlite://") {
        clean.trim_start_matches("sqlite://").to_string()
    } else if clean.starts_with("sqlite:") {
        clean.trim_start_matches("sqlite:").to_string()
    } else {
        clean.to_string()
    }
}

pub struct SqliteConnection {
    conn: Arc<Mutex<Connection>>,
}

#[async_trait]
impl DbConnection for SqliteConnection {
    async fn execute_query(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        let sql = sql.to_string();
        let conn_arc = Arc::clone(&self.conn);

        task::spawn_blocking(move || {
            let start = Instant::now();
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let mut stmt = conn.prepare(&sql).map_err(|e| DbError::QueryError(e.to_string()))?;

            let column_names: Vec<String> = stmt
                .column_names()
                .into_iter()
                .map(|s| s.to_string())
                .collect();

            let mut rows_data = Vec::new();
            let mut rows = stmt
                .query([])
                .map_err(|e| DbError::QueryError(e.to_string()))?;

            while let Some(row) = rows.next().map_err(|e| DbError::QueryError(e.to_string()))? {
                let mut values = Vec::new();
                for i in 0..column_names.len() {
                    let val_ref = row.get_ref(i).map_err(|e| DbError::QueryError(e.to_string()))?;
                    let data_val = match val_ref {
                        ValueRef::Null => DataValue::Null,
                        ValueRef::Integer(v) => DataValue::Int(v),
                        ValueRef::Real(v) => DataValue::Float(v),
                        ValueRef::Text(v) => {
                            let text = String::from_utf8_lossy(v).to_string();
                            // JSON 포맷 여부 확인
                            if (text.starts_with('{') && text.ends_with('}'))
                                || (text.starts_with('[') && text.ends_with(']'))
                            {
                                if let Ok(json_obj) = serde_json::from_str(&text) {
                                    DataValue::Json(json_obj)
                                } else {
                                    DataValue::Text(text)
                                }
                            } else {
                                DataValue::Text(text)
                            }
                        }
                        ValueRef::Blob(v) => DataValue::Bytes(v.to_vec()),
                    };
                    values.push(data_val);
                }
                rows_data.push(RowData { values });
            }

            let elapsed = start.elapsed().as_millis() as u64;

            let columns: Vec<ColumnMeta> = column_names
                .into_iter()
                .map(|name| ColumnMeta {
                    name,
                    data_type: ColumnType::Text,
                    raw_type_name: "TEXT".to_string(),
                    is_nullable: true,
                    is_primary_key: false,
                    comment: None,
                })
                .collect();

            let total_rows = rows_data.len();
            Ok(QueryResult {
                columns,
                rows: rows_data,
                total_rows,
                affected_rows: 0,
                execution_time_ms: elapsed,
            })
        })
        .await
        .map_err(|e| DbError::QueryError(e.to_string()))?
    }

    async fn execute_statement(
        &mut self,
        sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        let sql = sql.to_string();
        let conn_arc = Arc::clone(&self.conn);

        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let affected = conn
                .execute(&sql, [])
                .map_err(|e| DbError::QueryError(e.to_string()))?;
            Ok(affected as u64)
        })
        .await
        .map_err(|e| DbError::QueryError(e.to_string()))?
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.execute("BEGIN TRANSACTION;", [])
                .map_err(|e| DbError::TransactionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.execute("COMMIT;", [])
                .map_err(|e| DbError::TransactionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.execute("ROLLBACK;", [])
                .map_err(|e| DbError::TransactionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::TransactionError(e.to_string()))?
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            conn.execute("SELECT 1;", [])
                .map_err(|e| DbError::ConnectionError(e.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|e| DbError::ConnectionError(e.to_string()))?
    }
}

pub struct SqliteSchemaProvider {
    conn: Arc<Mutex<Connection>>,
}

#[async_trait]
impl SchemaProvider for SqliteSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        Ok(vec!["main".to_string()])
    }

    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        Ok(vec!["default".to_string()])
    }

    async fn get_tables(&mut self, _schema: &str) -> Result<Vec<TableMeta>, DbError> {
        let conn_arc = Arc::clone(&self.conn);
        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let mut stmt = conn
                .prepare("SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%';")
                .map_err(|e| DbError::SchemaError(e.to_string()))?;

            let mut tables = Vec::new();
            let mut rows = stmt.query([]).map_err(|e| DbError::SchemaError(e.to_string()))?;

            while let Some(row) = rows.next().map_err(|e| DbError::SchemaError(e.to_string()))? {
                let name: String = row.get(0).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let kind: String = row.get(1).map_err(|e| DbError::SchemaError(e.to_string()))?;
                tables.push(TableMeta {
                    schema: "main".to_string(),
                    name,
                    is_view: kind == "view",
                    comment: None,
                    columns: Vec::new(),
                });
            }

            Ok(tables)
        })
        .await
        .map_err(|e| DbError::SchemaError(e.to_string()))?
    }

    async fn get_columns(&mut self, _schema: &str, table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        let table = table.to_string();
        let conn_arc = Arc::clone(&self.conn);

        task::spawn_blocking(move || {
            let conn = conn_arc.lock().map_err(|e| DbError::Other(e.to_string()))?;
            let pragma_sql = format!("PRAGMA table_info(\"{}\");", table.replace('"', "\"\""));
            let mut stmt = conn
                .prepare(&pragma_sql)
                .map_err(|e| DbError::SchemaError(e.to_string()))?;

            let mut cols = Vec::new();
            let mut rows = stmt.query([]).map_err(|e| DbError::SchemaError(e.to_string()))?;

            // PRAGMA table_info cols: cid, name, type, notnull, dflt_value, pk
            while let Some(row) = rows.next().map_err(|e| DbError::SchemaError(e.to_string()))? {
                let name: String = row.get(1).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let raw_type: String = row.get(2).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let notnull: i32 = row.get(3).map_err(|e| DbError::SchemaError(e.to_string()))?;
                let pk: i32 = row.get(5).map_err(|e| DbError::SchemaError(e.to_string()))?;

                let col_type = match raw_type.to_uppercase().as_str() {
                    t if t.contains("INT") => ColumnType::Integer,
                    t if t.contains("CHAR") || t.contains("TEXT") => ColumnType::Text,
                    t if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") => ColumnType::Float,
                    t if t.contains("BLOB") => ColumnType::Blob,
                    t if t.contains("JSON") => ColumnType::Json,
                    _ => ColumnType::Text,
                };

                cols.push(ColumnMeta {
                    name,
                    data_type: col_type,
                    raw_type_name: raw_type,
                    is_nullable: notnull == 0,
                    is_primary_key: pk > 0,
                    comment: None,
                });
            }

            Ok(cols)
        })
        .await
        .map_err(|e| DbError::SchemaError(e.to_string()))?
    }

    async fn get_primary_keys(&mut self, schema: &str, table: &str) -> Result<Vec<String>, DbError> {
        let cols = self.get_columns(schema, table).await?;
        Ok(cols
            .into_iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name)
            .collect())
    }
}
