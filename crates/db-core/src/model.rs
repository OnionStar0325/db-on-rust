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
    /// i64 보다 큰 부호 없는 정수. 화면이 MySQL BIT 컬럼의 값을 보낼 때만 쓴다: BIT 는 따옴표로 감싼 숫자를 글자로 읽는다.
    /// 결과에는 쓰지 않는다 (드라이버는 i64 보다 큰 정수를 Text 로 돌려준다)
    UInt(u64),
    /// NaN 과 무한대는 JSON 숫자로 옮길 수 없어 (null 이 된다) 글자로 주고받는다: `{"type":"Float","value":"Infinity"}`
    Float(#[serde(with = "float_json")] f64),
    Text(String),
    Json(serde_json::Value),
    DateTime(String),
    Bytes(Vec<u8>),
}

/// NaN 과 무한대의 글자 표기 (PostgreSQL, JavaScript 와 같다). 유한한 값이면 None
pub fn special_float(f: f64) -> Option<&'static str> {
    match f {
        _ if f.is_nan() => Some("NaN"),
        _ if f.is_infinite() => Some(if f > 0.0 { "Infinity" } else { "-Infinity" }),
        _ => None,
    }
}

mod float_json {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(f: &f64, s: S) -> Result<S::Ok, S::Error> {
        match super::special_float(*f) {
            Some(text) => s.serialize_str(text),
            None => s.serialize_f64(*f),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Number(f64),
            Special(String),
        }
        match Wire::deserialize(d)? {
            Wire::Number(f) => Ok(f),
            Wire::Special(s) => match s.as_str() {
                "NaN" => Ok(f64::NAN),
                "Infinity" => Ok(f64::INFINITY),
                "-Infinity" => Ok(f64::NEG_INFINITY),
                _ => Err(serde::de::Error::custom("invalid number")),
            },
        }
    }
}

impl DataValue {
    pub fn to_display_string(&self) -> String {
        match self {
            DataValue::Null => "NULL".to_string(),
            DataValue::Bool(b) => b.to_string(),
            DataValue::Int(i) => i.to_string(),
            DataValue::UInt(u) => u.to_string(),
            DataValue::Float(f) => special_float(*f).map_or_else(|| f.to_string(), str::to_string),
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
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<RowData>,
    pub total_rows: usize,
    pub affected_rows: u64,
    /// 전체 실행 시간: 연결 확보 + 선행 문장 + 쿼리 실행 + 첫 결과 가져오기
    pub execution_time_ms: u64,
    /// 순수 쿼리 수행 시간 (DB 동작 시간): 본 문장 실행 + 결과(첫 청크) 가져오기. 연결 확보 시간은 빠진다
    #[serde(default)]
    pub db_time_ms: u64,
    /// 연결을 얻는 데 걸린 시간 (풀에서 재사용하면 거의 0, 새로 연결하면 접속 시간)
    #[serde(default)]
    pub connect_time_ms: u64,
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

/// 저장 프로시저/함수 메타데이터 (패키지 밖의 독립 오브젝트)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineMeta {
    pub schema: String,
    pub name: String,
    /// true 면 FUNCTION, false 면 PROCEDURE
    pub is_function: bool,
    /// 컴파일 상태가 유효한지 (Oracle ALL_OBJECTS.STATUS = 'VALID')
    pub valid: bool,
    /// 파라미터 (함수의 반환값은 mode = "RETURN"). None 이면 드라이버가 알려 주지 않음
    #[serde(default)]
    pub params: Option<Vec<RoutineParam>>,
    /// 정의가 바뀌었는지 판단하는 값 (같으면 캐시된 정의를 그대로 쓴다).
    /// Oracle ALL_OBJECTS.LAST_DDL_TIME / MSSQL modify_date (`YYYY-MM-DDTHH24:MI:SS`),
    /// MySQL LAST_ALTERED + 정의 해시, PostgreSQL 은 수정 시각이 없어 정의 해시(`md5:...`)
    #[serde(default)]
    pub last_ddl: Option<String>,
}

/// 프로시저/함수 파라미터
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineParam {
    /// 반환값은 빈 문자열
    pub name: String,
    pub data_type: String,
    /// IN / OUT / IN/OUT / RETURN
    pub mode: String,
    /// 기본값이 있어 생략할 수 있는지
    pub has_default: bool,
}

/// 시노님 (Oracle). owner 가 PUBLIC 이면 공용 시노님
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SynonymMeta {
    pub owner: String,
    pub name: String,
    pub target_owner: String,
    pub target_name: String,
}

/// 패키지 (Oracle)와 그 안의 서브프로그램 이름. SQL 에서 `pkg.f` / `schema.pkg.f` 로 부를 수 있다
/// (패키지 상수·변수는 SQL 에서 쓸 수 없다: ORA-06553 PLS-221)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageMeta {
    pub schema: String,
    pub name: String,
    /// 서브프로그램(함수·프로시저) 이름
    pub members: Vec<String>,
}

/// 시퀀스 (Oracle / PostgreSQL / SQL Server). 숫자는 DB 의 NUMBER(28) 범위를 잃지 않도록 문자열로 둔다
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceMeta {
    pub schema: String,
    pub name: String,
    pub increment_by: String,
    pub min_value: Option<String>,
    pub max_value: Option<String>,
    /// 마지막으로 발급했거나 다음에 발급할 값 (Oracle LAST_NUMBER, PostgreSQL last_value, SQL Server current_value).
    /// 아직 쓰지 않았거나 권한이 없어 볼 수 없으면 None
    pub last_value: Option<String>,
    pub cycle: bool,
    /// 미리 할당해 두는 개수 (0 이면 캐시 없음)
    pub cache_size: Option<String>,
}

/// 바인딩 변수 값
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundValue {
    pub name: String,
    pub value: DataValue,
}
