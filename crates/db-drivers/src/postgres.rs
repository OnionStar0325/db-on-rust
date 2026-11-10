use async_trait::async_trait;
use db_core::{
    BoundValue, ColumnMeta, ColumnType, DataValue, DatabaseKind, DbConnection, DbDriver, DbError,
    QueryResult, RowData, SchemaProvider, TableMeta,
};
use tokio_util::sync::CancellationToken;

pub struct PostgresDriver;

#[async_trait]
impl DbDriver for PostgresDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Postgres
    }

    fn display_name(&self) -> &'static str {
        "PostgreSQL"
    }

    async fn connect(&self, connection_url: &str) -> Result<Box<dyn DbConnection>, DbError> {
        Ok(Box::new(PostgresConnection {
            _url: connection_url.to_string(),
        }))
    }

    async fn schema_provider(&self, connection_url: &str) -> Result<Box<dyn SchemaProvider>, DbError> {
        Ok(Box::new(PostgresSchemaProvider {
            _url: connection_url.to_string(),
        }))
    }
}

pub struct PostgresConnection {
    _url: String,
}

#[async_trait]
impl DbConnection for PostgresConnection {
    async fn execute_query(
        &mut self,
        _sql: &str,
        _params: &[BoundValue],
        _cancel_token: CancellationToken,
    ) -> Result<QueryResult, DbError> {
        Ok(QueryResult {
            columns: vec![
                ColumnMeta {
                    name: "version".to_string(),
                    data_type: ColumnType::Text,
                    raw_type_name: "VARCHAR".to_string(),
                    is_nullable: false,
                    is_primary_key: false,
                    comment: None,
                },
            ],
            rows: vec![RowData {
                values: vec![DataValue::Text("PostgreSQL 16.0 on x86_64".to_string())],
            }],
            total_rows: 1,
            affected_rows: 0,
            execution_time_ms: 2,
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

    async fn begin_transaction(&mut self) -> Result<(), DbError> { Ok(()) }
    async fn commit(&mut self) -> Result<(), DbError> { Ok(()) }
    async fn rollback(&mut self) -> Result<(), DbError> { Ok(()) }
    async fn ping(&mut self) -> Result<(), DbError> { Ok(()) }
}

pub struct PostgresSchemaProvider {
    _url: String,
}

#[async_trait]
impl SchemaProvider for PostgresSchemaProvider {
    async fn get_databases(&mut self) -> Result<Vec<String>, DbError> {
        Ok(vec!["postgres".to_string()])
    }

    async fn get_schemas(&mut self, _database: &str) -> Result<Vec<String>, DbError> {
        Ok(vec!["public".to_string(), "information_schema".to_string()])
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
