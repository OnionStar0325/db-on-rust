use async_trait::async_trait;
use db_core::{
    BoundValue, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RowData, SchemaProvider, TableMeta,
};
use tokio_util::sync::CancellationToken;

pub struct SqliteDriver;

#[async_trait]
impl DbDriver for SqliteDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Sqlite
    }

    fn display_name(&self) -> &'static str {
        "SQLite (Embedded)"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        Ok(Box::new(SqliteConnection {
            _url: connection_url.to_string(),
        }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        Ok(Box::new(SqliteSchemaProvider {
            _url: connection_url.to_string(),
        }))
    }
}

pub struct SqliteConnection {
    _url: String,
}

#[async_trait]
impl DbConnection for SqliteConnection {
    async fn execute_query(
        &mut self,
        _sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        // 프로토타입 / 스텁 구현: 실제 sqlite 연결 로직
        Ok(QueryResult {
            columns: vec![
                ColumnMeta {
                    name: "id".to_string(),
                    data_type: ColumnType::Integer,
                    raw_type_name: "INTEGER".to_string(),
                    is_nullable: false,
                    is_primary_key: true,
                    comment: None,
                },
                ColumnMeta {
                    name: "name".to_string(),
                    data_type: ColumnType::Text,
                    raw_type_name: "TEXT".to_string(),
                    is_nullable: true,
                    is_primary_key: false,
                    comment: None,
                },
            ],
            rows: vec![RowData {
                values: vec![DataValue::Int(1), DataValue::Text("SQLite Sample".to_string())],
            }],
            total_rows: 1,
            affected_rows: 0,
            execution_time_ms: 1,
        })
    }

    async fn execute_statement(
        &mut self,
        _sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<u64, DbError> {
        Ok(1)
    }

    async fn begin_transaction(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    async fn commit(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    async fn rollback(&mut self) -> Result<(), DbError> {
        Ok(())
    }

    async fn ping(&mut self) -> Result<(), DbError> {
        Ok(())
    }
}

pub struct SqliteSchemaProvider {
    _url: String,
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
        Ok(vec![])
    }

    async fn get_columns(&mut self, _schema: &str, _table: &str) -> Result<Vec<ColumnMeta>, DbError> {
        Ok(vec![])
    }

    async fn get_primary_keys(&mut self, _schema: &str, _table: &str) -> Result<Vec<String>, DbError> {
        Ok(vec![])
    }
}
