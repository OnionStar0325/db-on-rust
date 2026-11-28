//! 여러 드라이버가 함께 쓰는 작은 도우미.

use db_core::DataValue;

/// URL 의 퍼센트 인코딩(`%21` 등)을 푼다. 잘못된 `%` 는 그대로 둔다.
pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 문자열 값: `{...}` / `[...]` 모양이고 JSON 으로 읽히면 JSON 값, 아니면 텍스트.
/// DB 고유 JSON 타입(Oracle JSON)에만 쓴다. 문자열 컬럼에 쓰면 줄바꿈·키 순서가 사라져 원문과 달라진다
#[cfg_attr(not(feature = "oracle"), allow(dead_code))]
pub(crate) fn text_or_json(s: String) -> DataValue {
    if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
        if let Ok(j) = serde_json::from_str(&s) {
            return DataValue::Json(j);
        }
    }
    DataValue::Text(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_handles_valid_and_broken_escapes() {
        assert_eq!(percent_decode("p%40ss%21"), "p@ss!");
        assert_eq!(percent_decode("plain"), "plain");
        // 잘못된 이스케이프와 끝에 걸린 `%` 는 그대로
        assert_eq!(percent_decode("a%zzb"), "a%zzb");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%ED%95%9C"), "한");
    }

    #[test]
    fn text_or_json_only_converts_json_shaped_text() {
        assert!(matches!(text_or_json("{\"a\":1}".into()), DataValue::Json(_)));
        assert!(matches!(text_or_json("[1,2]".into()), DataValue::Json(_)));
        assert!(matches!(text_or_json("{not json}".into()), DataValue::Text(t) if t == "{not json}"));
        assert!(matches!(text_or_json("plain".into()), DataValue::Text(_)));
        assert!(matches!(text_or_json("123".into()), DataValue::Text(_)));
        assert!(matches!(text_or_json(String::new()), DataValue::Text(_)));
    }
}
