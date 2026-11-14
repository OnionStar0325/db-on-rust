use crate::error::DbError;
use crate::model::{ColumnMeta, RowData};
use async_trait::async_trait;

/// 서버 측 커서: 쿼리 결과를 한꺼번에 읽지 않고 청크 단위로 가져온다.
#[async_trait]
pub trait RowCursor: Send {
    /// 결과 컬럼 메타데이터
    fn columns(&self) -> &[ColumnMeta];

    /// 최대 `n`(>=1)행을 가져온다. 두 번째 값이 `true` 이면 더 가져올 행이 없다(커서 소진).
    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError>;

    /// 결과 집합이 없는 문장(DML 등)이 반영한 행 수. 조회문이거나 드라이버가 알 수 없으면 None
    fn affected_rows(&self) -> Option<u64> {
        None
    }
}

/// 이미 메모리에 있는 결과를 커서처럼 내보내는 어댑터.
/// 청크 페칭을 네이티브로 지원하지 않는 드라이버의 기본 구현에 쓰인다.
pub struct BufferedCursor {
    columns: Vec<ColumnMeta>,
    rows: Vec<RowData>,
    pos: usize,
    affected: Option<u64>,
}

impl BufferedCursor {
    pub fn new(columns: Vec<ColumnMeta>, rows: Vec<RowData>) -> Self {
        Self { columns, rows, pos: 0, affected: None }
    }

    /// 실행 결과를 그대로 커서로: 결과 집합이 없으면 반영 행 수도 함께 넘긴다
    pub fn from_result(result: crate::model::QueryResult) -> Self {
        let affected = result.columns.is_empty().then_some(result.affected_rows);
        Self { columns: result.columns, rows: result.rows, pos: 0, affected }
    }
}

#[async_trait]
impl RowCursor for BufferedCursor {
    fn columns(&self) -> &[ColumnMeta] {
        &self.columns
    }

    fn affected_rows(&self) -> Option<u64> {
        self.affected
    }

    async fn fetch(&mut self, n: usize) -> Result<(Vec<RowData>, bool), DbError> {
        let end = (self.pos + n.max(1)).min(self.rows.len());
        let chunk = self.rows[self.pos..end].to_vec();
        self.pos = end;
        Ok((chunk, self.pos >= self.rows.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DataValue;

    fn rows(n: usize) -> Vec<RowData> {
        (0..n).map(|i| RowData { values: vec![DataValue::Int(i as i64)] }).collect()
    }

    #[tokio::test]
    async fn buffered_cursor_chunks() {
        let mut c = BufferedCursor::new(vec![], rows(5));
        let (a, done) = c.fetch(2).await.unwrap();
        assert_eq!((a.len(), done), (2, false));
        let (b, done) = c.fetch(2).await.unwrap();
        assert_eq!((b.len(), done), (2, false));
        let (d, done) = c.fetch(2).await.unwrap();
        assert_eq!((d.len(), done), (1, true));
        let (e, done) = c.fetch(2).await.unwrap();
        assert_eq!((e.len(), done), (0, true));
    }
}
