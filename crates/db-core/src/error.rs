use thiserror::Error;

#[derive(Error, Debug)]
pub enum DbError {
    #[error("Database connection error: {0}")]
    ConnectionError(String),

    #[error("Query execution error: {0}")]
    QueryError(String),

    #[error("Cancelled by user")]
    Cancelled,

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
