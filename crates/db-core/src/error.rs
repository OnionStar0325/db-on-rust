use thiserror::Error;

#[derive(Error, Debug)]
pub enum DbError {
    #[error("Database connection error: {0}")]
    ConnectionError(String),

    #[error("Query execution error: {0}")]
    QueryError(String),

    #[error("Cancelled by user")]
    Cancelled,

    /// 취소했지만 "취소됨"만으로는 사실과 다를 수 있는 경우 (스스로 커밋하는 문장 등)
    #[error("Cancelled by user. {0}")]
    CancelledWithNote(String),

    /// 커밋을 보냈지만 결과를 확인하지 못했다: 반영됐을 수도, 안 됐을 수도 있다
    #[error("The commit could not be confirmed: {0}. Check the data before running this again")]
    CommitUnknown(String),

    /// 커밋하려 했지만 서버가 트랜잭션을 모두 롤백했다 (앞선 문장의 오류로 중단된 트랜잭션, 커밋할 때 걸린 제약 조건 등)
    #[error("Nothing was committed: {0}. All uncommitted changes were rolled back")]
    RolledBack(String),

    /// 문장이 실패하거나 취소되면서 DB 가 트랜잭션까지 끝냈다: 원래 오류와 앞선 변경이 어떻게 됐는지에 대한 안내
    #[error("{0}. {1}")]
    TransactionLost(Box<DbError>, &'static str),

    #[error("Driver not supported or not implemented: {0}")]
    UnsupportedDriver(String),

    #[error("Parameter binding error: {0}")]
    BindingError(String),

    #[error("Schema metadata retrieval error: {0}")]
    SchemaError(String),

    #[error("Serialization error: {0}")]
    SerializationError(#[from] serde_json::Error),

    #[error("Regular expression error: {0}")]
    RegexError(#[from] regex::Error),

    #[error("Transaction error: {0}")]
    TransactionError(String),

    #[error("Unknown error: {0}")]
    Other(String),
}
