//! 앱을 끝내는 순서. 창 닫기와 메뉴의 종료(macOS ⌘Q)가 함께 쓴다 (플랫폼과 무관한 판단만 둔다).

/// 종료 요청이 온 곳
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseSource {
    /// 창의 닫기 버튼, Alt+F4
    Window,
    /// 메뉴의 종료 (macOS ⌘Q)
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Menu,
}

/// 종료 요청에 할 일
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStep {
    /// 창을 숨기고 화면 상태를 저장한 뒤 끝낸다
    SaveThenExit,
    /// 저장을 기다리지 않고 끝낸다
    ExitNow,
    /// 이미 저장 중이다: 저장이 끝나거나 시간이 다 되기를 기다린다
    KeepWaiting,
}

/// `closing`: 이미 종료 중(화면 상태 저장 중)인지.
/// ⌘Q 를 누르고 있으면 키 반복으로 종료가 여러 번 온다: 그때 바로 끝내면 저장이 끊기므로 기다린다.
pub fn close_step(closing: bool, source: CloseSource) -> CloseStep {
    match (closing, source) {
        (false, _) => CloseStep::SaveThenExit,
        (true, CloseSource::Window) => CloseStep::ExitNow,
        (true, CloseSource::Menu) => CloseStep::KeepWaiting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_and_window_close_both_save_first() {
        for source in [CloseSource::Window, CloseSource::Menu] {
            assert_eq!(close_step(false, source), CloseStep::SaveThenExit, "{source:?}");
        }
    }

    #[test]
    fn a_repeated_quit_key_does_not_cut_the_save_short() {
        assert_eq!(close_step(true, CloseSource::Menu), CloseStep::KeepWaiting);
        // 창 닫기를 다시 요청하면 전처럼 바로 끝낸다
        assert_eq!(close_step(true, CloseSource::Window), CloseStep::ExitNow);
    }
}
