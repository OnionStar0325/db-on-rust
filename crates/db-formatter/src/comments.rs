//! 블록 주석(`/* … */`) 재배치.
//!
//! 구조 분석 전에 블록 주석을 토큰 흐름에서 빼서 이웃 토큰에 붙인다.
//! - 앞 토큰과 같은 줄에 있으면 앞 토큰 뒤(`trail`)
//! - 그 밖에는 다음 토큰 앞(`lead`)
//!
//! 포맷터는 토큰을 출력할 때 붙은 주석을 함께 쓰므로, 줄 배치가 바뀌어도 주석은 원래 이웃 옆에 남는다.
//! 주석을 붙일 수 있는 토큰은 출력 때 원문 그대로 쓰이는 단어·인용 식별자·리터럴·바인드 변수이고,
//! 닫는 괄호는 뒤에만 붙일 수 있다. 붙일 곳이 없는 주석(문장 맨 앞, 빈 괄호 안 등)은 독립 토큰으로 남긴다.

use crate::lexer::{Kind, Token};

/// 앞에 주석을 붙일 수 있는 토큰.
pub(crate) fn can_lead(kind: Kind) -> bool {
    matches!(kind, Kind::Word | Kind::Quoted | Kind::Str | Kind::Num | Kind::Bind)
}

/// 뒤에 주석을 붙일 수 있는 토큰.
pub(crate) fn can_trail(kind: Kind) -> bool {
    can_lead(kind) || kind == Kind::RParen
}

pub(crate) fn has_comments(t: &Token) -> bool {
    !t.lead.is_empty() || !t.trail.is_empty()
}

pub(crate) fn attach(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut pending: Vec<Token> = Vec::new();

    for mut t in tokens {
        // 바로 앞 출력 토큰이 주석을 받을 수 있는지 (사이에 다른 주석이 끼면 순서가 바뀌므로 안 됨)
        let prev_holds = out.last().map_or(false, |p| can_trail(p.kind));

        if t.kind == Kind::BlockComment {
            let in_statement = out
                .iter()
                .rev()
                .find(|x| !matches!(x.kind, Kind::LineComment | Kind::BlockComment))
                .map_or(false, |x| x.kind != Kind::Semi);
            if !in_statement {
                out.push(t);
            } else if pending.is_empty() && prev_holds && !t.ws.contains('\n') {
                out.last_mut().unwrap().trail.push((t.ws, t.text));
            } else {
                pending.push(t);
            }
            continue;
        }

        if !pending.is_empty() {
            if can_lead(t.kind) {
                t.own_line = pending[0].ws.contains('\n') && t.ws.contains('\n');
                t.lead = pending.drain(..).map(|c| (c.ws, c.text)).collect();
            } else {
                flush(&mut out, &mut pending, prev_holds);
            }
        }
        out.push(t);
    }
    let prev_holds = out.last().map_or(false, |p| can_trail(p.kind));
    flush(&mut out, &mut pending, prev_holds);
    out
}

/// 다음 토큰에 붙이지 못한 주석: 앞 토큰 뒤에 붙이거나 독립 토큰으로 남긴다.
fn flush(out: &mut Vec<Token>, pending: &mut Vec<Token>, prev_holds: bool) {
    if prev_holds {
        let last = out.last_mut().unwrap();
        last.trail.extend(pending.drain(..).map(|c| (c.ws, c.text)));
    } else {
        out.append(pending);
    }
}

/// AST 로 다시 출력한 토큰(`printed`)에 원문 토큰(`orig`)의 주석을 옮긴다.
/// 두 토큰열을 최장 공통 부분열로 맞춰, 짝이 있는 토큰에는 그대로, 없으면 가장 가까운 앞(뒤) 토큰에 붙인다.
/// 옮길 곳이 없거나 문장이 너무 길면 `None`.
pub(crate) fn transfer(orig: &[&Token], printed: &mut [Token]) -> Option<()> {
    if !orig.iter().any(|t| has_comments(t)) {
        return Some(());
    }
    let (n, m) = (orig.len(), printed.len());
    if n.checked_mul(m)? > 4_000_000 {
        return None;
    }
    let key = |t: &Token| if t.kind == Kind::Word { t.text.to_uppercase() } else { t.text.clone() };
    let a: Vec<String> = orig.iter().map(|t| key(t)).collect();
    let b: Vec<String> = printed.iter().map(key).collect();

    // dp[i][j] = a[i..], b[j..] 의 LCS 길이
    let w = m + 1;
    let mut dp = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * w + j] = if a[i] == b[j] { dp[(i + 1) * w + j + 1] + 1 } else { dp[(i + 1) * w + j].max(dp[i * w + j + 1]) };
        }
    }
    let mut matched: Vec<Option<usize>> = vec![None; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            matched[i] = Some(j);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }

    for (i, o) in orig.iter().enumerate() {
        if !has_comments(o) {
            continue;
        }
        let fits = |j: usize| (o.lead.is_empty() || can_lead(printed[j].kind)) && (o.trail.is_empty() || can_trail(printed[j].kind));
        if let Some(j) = matched[i].filter(|&j| fits(j)) {
            printed[j].lead.extend(o.lead.iter().cloned());
            printed[j].own_line |= o.own_line;
            printed[j].trail.extend(o.trail.iter().cloned());
            continue;
        }
        let all: Vec<(String, String)> = o.lead.iter().chain(o.trail.iter()).cloned().collect();
        if let Some(j) = (0..i).rev().filter_map(|k| matched[k]).find(|&j| can_trail(printed[j].kind)) {
            printed[j].trail.extend(all);
        } else if let Some(j) = (i + 1..n).filter_map(|k| matched[k]).find(|&j| can_lead(printed[j].kind)) {
            let mut lead = all;
            lead.append(&mut printed[j].lead);
            printed[j].lead = lead;
        } else {
            return None;
        }
    }
    Some(())
}
