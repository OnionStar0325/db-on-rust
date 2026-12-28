//! Linux: polkit 에 현재 사용자의 암호 확인(`auth_self`)을 맡긴다. 암호는 데스크톱의 polkit 인증 창이 받고 앱은 보지 않는다.
//!
//! polkit 은 정책 파일에 등록된 동작만 확인해 준다. 정책 파일은 관리자만 설치할 수 있으므로 (README 의 설치 방법)
//! 없으면 통과시키지 않고 `no_policy` 로 알린다.

use crate::{Denied, CANCELED, FAILED, NO_AGENT, NO_POLICY, TIMEOUT, UNAVAILABLE};
use dbus::arg::{RefArg, Variant};
use dbus::blocking::Connection;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const ACTION: &str = "io.github.onionstar0325.db-on-rust.show-passwords";
const SERVICE: &str = "org.freedesktop.PolicyKit1";
const PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
/// 창을 띄우지 않는 호출의 응답 대기 시간
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// CheckAuthorization 플래그: 필요하면 사용자에게 묻는다
const ALLOW_USER_INTERACTION: u32 = 1;
/// PolkitImplicitAuthorization 의 AUTHENTICATION_REQUIRED (= 정책 파일의 `auth_self`)
const AUTH_SELF: u32 = 1;

/// EnumerateActions 의 한 항목: id, 설명, 문구, 공급자, 공급자 URL, 아이콘, any/inactive/active 기본값, 주석
type Action = (String, String, String, String, String, String, u32, u32, u32, HashMap<String, String>);
/// CheckAuthorization 결과: 허용됨, 사용자 확인이 필요함, 세부 정보
type Authorization = (bool, bool, HashMap<String, String>);

fn bus_error(e: dbus::Error) -> Denied {
    match e.name() {
        Some("org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Timeout") => Denied::new(TIMEOUT),
        Some("org.freedesktop.PolicyKit1.Error.Cancelled") => Denied::new(CANCELED),
        name => Denied::with(UNAVAILABLE, format!("polkit: {}", name.unwrap_or("error"))),
    }
}

/// 설치된 정책이 현재 사용자의 암호를 매번 묻는 설정인지
fn check_policy(actions: &[Action]) -> Result<(), Denied> {
    match actions.iter().find(|a| a.0 == ACTION) {
        None => Err(Denied::new(NO_POLICY)),
        Some(a) if a.8 == AUTH_SELF => Ok(()),
        Some(_) => Err(Denied::with(UNAVAILABLE, "polkit: the installed policy does not use auth_self")),
    }
}

/// 묻지 않고 미리 확인한 결과: "사용자 확인이 필요함"이어야만 창을 띄운다.
/// 묻지도 않고 허용되면(root, 관리자가 만든 규칙) 본인 확인이 되지 않으므로 거절한다
fn check_needs_challenge((authorized, challenge, _): &Authorization) -> Result<(), Denied> {
    match (authorized, challenge) {
        (false, true) => Ok(()),
        (true, _) => Err(Denied::with(UNAVAILABLE, "polkit: allowed without asking (root or a local rule)")),
        (false, false) => Err(Denied::with(UNAVAILABLE, "polkit: not allowed in this session")),
    }
}

/// 사용자에게 물은 결과
fn check_answer((authorized, challenge, details): &Authorization) -> Result<(), Denied> {
    if *authorized {
        Ok(())
    } else if details.contains_key("polkit.dismissed") {
        Err(Denied::new(CANCELED))
    } else if *challenge {
        // 확인이 필요한데 물어볼 인증 에이전트가 없다
        Err(Denied::new(NO_AGENT))
    } else {
        Err(Denied::new(FAILED))
    }
}

pub fn verify(_parent: Option<isize>, _message: &str, timeout: Duration) -> Result<(), Denied> {
    let deadline = Instant::now() + timeout;
    let bus = Connection::new_system().map_err(bus_error)?;
    let polkit = bus.with_proxy(SERVICE, PATH, CALL_TIMEOUT);
    let (actions,): (Vec<Action>,) = polkit.method_call(INTERFACE, "EnumerateActions", ("",)).map_err(bus_error)?;
    check_policy(&actions)?;

    // 확인 대상은 이 D-Bus 연결의 주인(= 이 프로세스의 사용자). 프로세스 번호와 달리 다른 프로세스로 바뀔 수 없다
    let name = bus.unique_name().to_string();
    let cancel_id = format!("db-on-rust-{}", name.trim_start_matches(':'));
    let check = |flags: u32, wait: Duration| -> Result<Authorization, Denied> {
        let subject_details: HashMap<&str, Variant<Box<dyn RefArg>>> = HashMap::from([("name", Variant(Box::new(name.clone()) as Box<dyn RefArg>))]);
        let details: HashMap<&str, &str> = HashMap::new();
        let id = if flags == 0 { "" } else { cancel_id.as_str() };
        let (result,): (Authorization,) = bus
            .with_proxy(SERVICE, PATH, wait)
            .method_call(INTERFACE, "CheckAuthorization", (("system-bus-name", subject_details), ACTION, details, flags, id))
            .map_err(bus_error)?;
        Ok(result)
    };
    check_needs_challenge(&check(0, CALL_TIMEOUT)?)?;
    let answer = check(ALLOW_USER_INTERACTION, deadline.saturating_duration_since(Instant::now()));
    if matches!(&answer, Err(d) if d.code == TIMEOUT) {
        // 떠 있는 인증 창을 닫는다
        let _: Result<(), dbus::Error> = polkit.method_call(INTERFACE, "CancelCheckAuthorization", (cancel_id.as_str(),));
    }
    check_answer(&answer?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(id: &str, active: u32) -> Action {
        let s = String::new;
        (id.into(), s(), s(), s(), s(), s(), 0, 0, active, HashMap::new())
    }

    fn auth(authorized: bool, challenge: bool, dismissed: bool) -> Authorization {
        let details = if dismissed { HashMap::from([("polkit.dismissed".to_string(), "true".to_string())]) } else { HashMap::new() };
        (authorized, challenge, details)
    }

    fn code(r: Result<(), Denied>) -> &'static str {
        r.map_or_else(|d| d.code, |_| "ok")
    }

    #[test]
    fn only_the_auth_self_policy_is_accepted() {
        assert_eq!(code(check_policy(&[action("other", 1)])), NO_POLICY);
        assert_eq!(code(check_policy(&[action("other", 1), action(ACTION, 1)])), "ok");
        // 관리자 암호(2), 기억하는 확인(3, 4), 묻지 않음(5), 금지(0)
        for active in [0, 2, 3, 4, 5] {
            assert_eq!(code(check_policy(&[action(ACTION, active)])), UNAVAILABLE, "{active}");
        }
    }

    #[test]
    fn being_allowed_without_a_prompt_is_not_a_confirmation() {
        assert_eq!(code(check_needs_challenge(&auth(false, true, false))), "ok");
        assert_eq!(code(check_needs_challenge(&auth(true, false, false))), UNAVAILABLE);
        assert_eq!(code(check_needs_challenge(&auth(false, false, false))), UNAVAILABLE);
    }

    #[test]
    fn answers_map_to_reasons() {
        assert_eq!(code(check_answer(&auth(true, false, false))), "ok");
        assert_eq!(code(check_answer(&auth(false, false, true))), CANCELED);
        assert_eq!(code(check_answer(&auth(false, true, false))), NO_AGENT);
        assert_eq!(code(check_answer(&auth(false, false, false))), FAILED);
    }
}
