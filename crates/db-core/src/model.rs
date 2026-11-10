use serde::{Deserialize, Serialize};

/// 지원 DBMS 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseKind {
    Postgres,
    Mysql,
    Mssql,
    Sqlite,
    Oracle,
    Custom,
}

impl DatabaseKind {
    pub fn default_port(&self) -> Option<u16> {
        match self {
            DatabaseKind::Postgres => Some(5432),
            DatabaseKind::Mysql => Some(3306),
            DatabaseKind::Mssql => Some(1433),
            DatabaseKind::Oracle => Some(1521),
            DatabaseKind::Sqlite | DatabaseKind::Custom => None,
        }
    }
}

/// 컬럼 데이터 타입 분류
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnType {
    Text,
    Integer,
    Float,
    Boolean,
    DateTime,
    Date,
    Time,
    Json,
    Blob,
    Uuid,
    Unknown(String),
}

/// 컬럼 메타데이터
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnMeta {
    pub name: String,
    pub data_type: ColumnType,
    pub raw_type_name: String,
    pub is_nullable: bool,
    pub is_primary_key: bool,
    pub comment: Option<String>,
}

/// 단일 셀 값 표현 (JSON 직렬화 및 그리드 인라인 편집을 위함)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum DataValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Json(serde_json::Value),
    DateTime(String),
    Bytes(Vec<u8>),
}

impl DataValue {
    pub fn to_display_string(&self) -> String {
        match self {
            DataValue::Null => "NULL".to_string(),
            DataValue::Bool(b) => b.to_string(),
            DataValue::Int(i) => i.to_string(),
            DataValue::Float(f) => f.to_string(),
            DataValue::Text(s) => s.clone(),
            DataValue::Json(v) => v.to_string(),
            DataValue::DateTime(dt) => dt.clone(),
            DataValue::Bytes(b) => format!("<BLOB {} bytes>", b.len()),
        }
    }

    /// JSON View 지원 여부 검사
    pub fn as_json(&self) -> Option<serde_json::Value> {
        match self {
            DataValue::Json(v) => Some(v.clone()),
            DataValue::Text(s) => serde_json::from_str(s).ok(),
            _ => None,
        }
    }
}

/// 단일 행 데이터
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowData {
    pub values: Vec<DataValue>,
}

/// 쿼리 실행 결과
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<RowData>,
    pub total_rows: usize,
    pub affected_rows: u64,
    pub execution_time_ms: u64,
}

/// 테이블 메타데이터
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableMeta {
    pub schema: String,
    pub name: String,
    pub is_view: bool,
    pub comment: Option<String>,
    pub columns: Vec<ColumnMeta>,
}

/// 바인딩 변수 값
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundValue {
    pub name: String,
    pub value: DataValue,
}
