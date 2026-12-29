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
        return json_value(s);
    }
    DataValue::Text(s)
}

/// DB 고유 JSON 타입의 값. JSON 으로 읽히지 않거나, 읽으면 자릿수를 잃는 숫자가 있으면 원문 그대로 텍스트
/// (DECIMAL 의 긴 값을 텍스트로 두는 것과 같은 규칙. 화면이 컬럼 형식을 보고 JSON 으로 다룬다)
pub(crate) fn json_value(s: String) -> DataValue {
    match serde_json::from_str(&s) {
        Ok(j) if json_numbers_fit(&s) => DataValue::Json(j),
        _ => DataValue::Text(s),
    }
}

/// 32비트 실수. f64 로 그대로 넓히면 저장한 값에 없던 자릿수가 보이므로 (0.1 → 0.10000000149011612),
/// 저장한 값을 가리키는 가장 짧은 표기를 옮긴다
pub(crate) fn single_value(v: f32) -> DataValue {
    double_value(v.to_string().parse().unwrap_or(v as f64))
}

/// 배정밀도 실수. NaN 과 무한대는 JSON 숫자로 옮길 수 없어(null 이 된다) NULL 처럼 보이므로, PostgreSQL 이 보내는 표기의 글자로 둔다.
/// Oracle 과 PostgreSQL 은 이 글자를 컬럼 형식의 값으로 읽는다
pub(crate) fn double_value(v: f64) -> DataValue {
    match v {
        _ if v.is_nan() => DataValue::Text("NaN".into()),
        _ if v.is_infinite() => DataValue::Text(if v > 0.0 { "Infinity" } else { "-Infinity" }.into()),
        _ => DataValue::Float(v),
    }
}

/// Oracle NUMBER 의 글자 표기 → 자릿수를 잃지 않는 값 (i64 범위 정수 → Int, 짧은 소수 → Float, 그 외 문자열)
#[cfg_attr(not(feature = "oracle"), allow(dead_code))]
pub(crate) fn oracle_number(s: String) -> DataValue {
    match s.parse::<i64>() {
        Ok(i) => DataValue::Int(i),
        Err(_) => match s.parse::<f64>() {
            Ok(f) if s.len() <= 15 => DataValue::Float(f),
            _ => DataValue::Text(s),
        },
    }
}

/// JSON 의 모든 숫자가 `serde_json::Value`(i64, u64, f64)에 값 그대로 담기는지
fn json_numbers_fit(json: &str) -> bool {
    let bytes = json.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && matches!(bytes[i], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
                    i += 1;
                }
                // 유효 숫자 15자리까지는 f64 로 옮겨도 값이 바뀌지 않는다
                if i - start > 15 && !number_fits(&json[start..i]) {
                    return false;
                }
            }
            _ => i += 1,
        }
    }
    true
}

fn number_fits(token: &str) -> bool {
    /// 유효 숫자만 (부호, 소수점, 지수, 앞뒤의 0 을 뺀다)
    fn digits(number: &str) -> String {
        let mantissa = number.split(['e', 'E']).next().unwrap_or_default();
        mantissa.chars().filter(char::is_ascii_digit).collect::<String>().trim_matches('0').to_string()
    }
    token.parse::<i64>().is_ok()
        || token.parse::<u64>().is_ok()
        || token.parse::<f64>().is_ok_and(|f| digits(&format!("{f:e}")) == digits(token))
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

    #[test]
    fn single_precision_values_use_their_shortest_text() {
        for (v, want) in [(0.1f32, "0.1"), (1.2345678, "1.2345678"), (16777216.0, "16777216"), (-0.3, "-0.3"), (f32::MIN_POSITIVE, "1.1754944e-38"), (f32::MAX, "3.4028235e38")] {
            let DataValue::Float(got) = single_value(v) else { panic!() };
            assert_eq!(got, want.parse::<f64>().unwrap(), "{v}");
            assert_eq!(got as f32, v, "the text identifies the stored value");
        }
    }

    #[test]
    fn nan_and_infinity_are_values_not_null() {
        for (v, want) in [(f64::NAN, "NaN"), (f64::INFINITY, "Infinity"), (f64::NEG_INFINITY, "-Infinity")] {
            assert_eq!(double_value(v), DataValue::Text(want.into()));
            assert_eq!(single_value(v as f32), DataValue::Text(want.into()));
        }
        assert_eq!(double_value(5e-324), DataValue::Float(5e-324));
    }

    #[test]
    fn oracle_numbers_keep_every_digit() {
        assert_eq!(oracle_number("42".into()), DataValue::Int(42));
        assert_eq!(oracle_number("1234.5".into()), DataValue::Float(1234.5));
        for s in ["1234567890.1234567890123456789", "0.3333333333333333333333333333333333333333", "18446744073709551615"] {
            assert_eq!(oracle_number(s.into()), DataValue::Text(s.into()));
        }
    }

    #[test]
    fn json_keeps_every_digit_of_its_numbers() {
        // 값 그대로 담기는 숫자는 JSON 으로
        for s in [
            r#"{"a":9007199254740993,"b":-9223372036854775808,"c":18446744073709551615}"#,
            r#"{"a":0.30000000000000004,"b":1.7976931348623157e+308,"c":100000000000000000000000}"#,
            r#"{"text \"":"123456789012345678901234567890","b":1.5}"#,
        ] {
            assert!(matches!(json_value(s.into()), DataValue::Json(_)), "{s}");
        }
        // 담기지 않는 숫자가 하나라도 있으면 원문 그대로
        for s in [
            r#"{"a": 18446744073709551616}"#,
            r#"[-9223372036854775809]"#,
            r#"{"a":{"b":[0.12345678901234567890123]}}"#,
            r#"12345678901234567890.5"#,
            "{not json}",
        ] {
            assert_eq!(json_value(s.into()), DataValue::Text(s.into()));
        }
    }
}
