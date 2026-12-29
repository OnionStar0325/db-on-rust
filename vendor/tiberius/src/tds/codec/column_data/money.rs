use crate::{error::Error, sql_read_bytes::SqlReadBytes, tds::Numeric, ColumnData};

// db-on-rust: MONEY and SMALLMONEY are integers counting 1/10000. The published crate divides them as f64, which
// loses the last digits of large amounts; return the exact decimal instead (see PATCHED.md).
pub(crate) async fn decode<R>(src: &mut R, len: u8) -> crate::Result<ColumnData<'static>>
where
    R: SqlReadBytes + Unpin,
{
    let value = match len {
        0 => return Ok(ColumnData::Numeric(None)),
        4 => src.read_i32_le().await? as i64,
        8 => {
            let high = src.read_i32_le().await? as i64;
            let low = src.read_u32_le().await? as i64;

            (high << 32) | low
        }
        _ => {
            return Err(Error::Protocol(
                format!("money: length of {} is invalid", len).into(),
            ))
        }
    };

    Ok(ColumnData::Numeric(Some(Numeric::new_with_scale(
        value as i128,
        4,
    ))))
}
