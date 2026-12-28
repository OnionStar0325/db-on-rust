//! Oracle 의 q 따옴표 문자열 (`q'[It's]'`). 검사, 변수 찾기, 포맷터, 읽기 전용 판정이 함께 쓴다.
//! 편집기의 `qQuoteEnd`(frontend/src/utils/sqlStatements.ts)와 같게 유지한다

/// `q'[It's]'`, `nq'{...}'` 를 같은 길이의 보통 문자열로 바꾼다 (안의 따옴표는 `_`, 줄바꿈은 그대로). 없으면 None.
/// 닫는 짝이 없으면 바꾸지 않는다
pub fn plain_q_quotes(sql: &str) -> Option<String> {
    let c: Vec<char> = sql.chars().collect();
    if !c.windows(2).any(|w| matches!(w[0], 'q' | 'Q') && w[1] == '\'') {
        return None;
    }
    let is_word = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '#' | '@');
    let mut out = c.clone();
    let mut changed = false;
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '-' if c.get(i + 1) == Some(&'-') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            quote @ ('\'' | '"') => {
                i += 1;
                while i < c.len() && c[i] != quote {
                    i += 1;
                }
                i += 1;
            }
            ch if is_word(ch) => {
                let start = i;
                while i < c.len() && is_word(c[i]) {
                    i += 1;
                }
                let q = matches!(&c[start..i], ['q' | 'Q'] | ['n' | 'N', 'q' | 'Q']);
                if !q || c.get(i) != Some(&'\'') {
                    continue;
                }
                let Some(&open) = c.get(i + 1).filter(|ch| !ch.is_whitespace()) else { continue };
                let close = match open {
                    '[' => ']',
                    '{' => '}',
                    '(' => ')',
                    '<' => '>',
                    other => other,
                };
                let Some(end) = (i + 2..c.len().saturating_sub(1)).find(|&k| c[k] == close && c[k + 1] == '\'') else { continue };
                out[start] = '\'';
                for ch in &mut out[start + 1..=end] {
                    if *ch == '\'' {
                        *ch = '_';
                    }
                }
                changed = true;
                i = end + 2;
            }
            _ => i += 1,
        }
    }
    changed.then(|| out.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_length_and_hides_quotes() {
        for (sql, plain) in [
            ("q'[It's; x]'", "'_[It_s; x]'"),
            ("a || Nq'!x!' || Q'<y'>'", "a || 'q_!x!' || '_<y_>'"),
            ("q'{한'글\n}'", "'_{한_글\n}'"),
        ] {
            assert_eq!(plain_q_quotes(sql).as_deref(), Some(plain));
            assert_eq!(plain.len(), sql.len());
        }
    }

    #[test]
    fn leaves_other_text_alone() {
        for sql in ["'q''[x]'", "-- q'[x]'\n1", "/* q'[x]' */ 1", "\"q'[x]'\"", "seq'[x]'", "q' x '", "q'[x)'", "SELECT q FROM t"] {
            assert_eq!(plain_q_quotes(sql), None, "{sql}");
        }
    }
}
