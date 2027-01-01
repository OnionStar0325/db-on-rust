//! 앱을 끝내는 순서. 창 닫기, 메뉴의 종료(macOS ⌘Q), Dock 의 종료가 함께 쓴다 (플랫폼과 무관한 판단만 둔다).
//!
//! 1. 닫기 요청이 오면 페이지에 묻는다. 잃을 것이 없으면 페이지가 바로 `Go` 를 보내고, 있으면 확인 창을 띄우고 `Asking` 을 보낸다.
//! 2. 사용자가 닫기로 하면(`Go`) 창을 숨기고 화면 상태를 저장한 뒤 끝낸다.
//! 3. 페이지가 [`ANSWER_WAIT`] 안에 답하지 않으면(멈춤) 창 제목으로 알리고, 그 뒤의 닫기 요청은 묻지 않고 바로 끝낸다.
//!    확인 창이 떠 있을 때 다시 닫으면 페이지에 다시 물으므로, 확인 창을 띄운 채 멈춰도 같은 방법으로 닫는다.
//! 4. 화면이 아직 뜨지 않았으면(`Ready` 전) 잃을 것이 없으므로 묻지 않는다.

use std::time::{Duration, Instant};

/// 페이지의 답을 기다리는 시간. 큰 결과를 그리느라 잠깐 멈춘 화면을 응답 없음으로 보지 않을 만큼 둔다
pub const ANSWER_WAIT: Duration = Duration::from_secs(3);
/// 화면 상태 저장을 기다리는 시간. 수십 MB 탭 본문도 저장할 수 있게 넉넉히 둔다 (보통은 바로 끝난다)
pub const SAVE_WAIT: Duration = Duration::from_secs(5);

/// 종료 요청이 온 곳
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseSource {
    /// 창의 닫기 버튼, Alt+F4
    Window,
    /// 메뉴의 종료 (macOS ⌘Q), Dock 의 종료
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Menu,
}

/// 페이지가 보내는 알림 (`window.ipc.postMessage`, frontend/src/app/closeGuard.ts 와 맞춘다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageMessage {
    /// 닫기 전에 물을 수 있다. 응답이 없을 때 창 제목에 붙일 안내 문구(화면 언어)를 함께 보낸다
    Ready(String),
    /// 화면을 새로 고치거나 내렸다
    Unready,
    /// 확인 창을 띄웠다
    Asking,
    /// 닫지 않기로 했다
    Stay,
    /// 닫는다 (잃을 것이 없거나 사용자가 닫기를 골랐다)
    Go,
    /// 화면 상태 저장이 끝났다
    Flushed,
}

impl PageMessage {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "flushed" => Self::Flushed,
            "close:unready" => Self::Unready,
            "close:asking" => Self::Asking,
            "close:stay" => Self::Stay,
            "close:go" => Self::Go,
            _ => Self::Ready(text.strip_prefix("close:ready:")?.to_string()),
        })
    }
}

/// 이벤트 루프가 할 일
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStep {
    Nothing,
    /// 페이지에 닫아도 되는지 묻는다
    Ask,
    /// 확인 창이 보이도록 창을 앞으로 가져온다 (최소화된 창을 작업 표시줄에서 닫은 경우 등)
    ShowWindow,
    /// 응답이 없다고 창 제목으로 알린다
    WarnStuck,
    /// 창을 숨기고 화면 상태를 저장한다
    Save,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Open,
    /// 페이지의 답을 기다린다
    Waiting(Instant),
    /// 페이지가 확인 창을 띄웠다
    Confirming,
    /// 페이지가 제때 답하지 않았다
    Stuck,
    /// 화면 상태를 저장하고 있다
    Saving(Instant),
}

#[derive(Debug)]
pub struct Closing {
    phase: Phase,
    ready: bool,
}

impl Closing {
    pub fn new() -> Self {
        Self { phase: Phase::Open, ready: false }
    }

    /// 닫기 요청
    pub fn request(&mut self, source: CloseSource, now: Instant) -> CloseStep {
        match self.phase {
            Phase::Open if !self.ready => self.save(now),
            Phase::Open | Phase::Confirming => {
                self.phase = Phase::Waiting(now + ANSWER_WAIT);
                CloseStep::Ask
            }
            Phase::Waiting(_) => CloseStep::Nothing,
            Phase::Stuck => CloseStep::Exit,
            // ⌘Q 를 누르고 있으면 키 반복으로 요청이 여러 번 온다: 그때 바로 끝내면 저장이 끊기므로 기다린다
            Phase::Saving(_) if source == CloseSource::Menu => CloseStep::Nothing,
            Phase::Saving(_) => CloseStep::Exit,
        }
    }

    /// 페이지의 알림
    pub fn page(&mut self, message: &PageMessage, now: Instant) -> CloseStep {
        if let Phase::Saving(_) = self.phase {
            return if *message == PageMessage::Flushed { CloseStep::Exit } else { CloseStep::Nothing };
        }
        match message {
            PageMessage::Ready(_) => self.ready = true,
            PageMessage::Unready => {
                self.ready = false;
                self.phase = Phase::Open;
            }
            // 늦게 온 답도 받는다
            PageMessage::Asking => {
                self.phase = Phase::Confirming;
                return CloseStep::ShowWindow;
            }
            PageMessage::Stay => self.phase = Phase::Open,
            // 닫기를 요청하지 않았는데 온 것은 무시한다
            PageMessage::Go if self.phase != Phase::Open => return self.save(now),
            PageMessage::Go | PageMessage::Flushed => {}
        }
        CloseStep::Nothing
    }

    /// 기다리는 시간이 지났는지 본다
    pub fn tick(&mut self, now: Instant) -> CloseStep {
        match self.phase {
            Phase::Waiting(until) if now >= until => {
                self.phase = Phase::Stuck;
                CloseStep::WarnStuck
            }
            Phase::Saving(until) if now >= until => CloseStep::Exit,
            _ => CloseStep::Nothing,
        }
    }

    /// 다음에 `tick` 을 불러야 하는 시각
    pub fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Waiting(until) | Phase::Saving(until) => Some(until),
            _ => None,
        }
    }

    /// 응답 없음 안내를 보여 줄 때인지
    pub fn stuck(&self) -> bool {
        self.phase == Phase::Stuck
    }

    /// 확인 창이 떠 있는지
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn confirming(&self) -> bool {
        self.phase == Phase::Confirming
    }

    pub fn saving(&self) -> bool {
        matches!(self.phase, Phase::Saving(_))
    }

    fn save(&mut self, now: Instant) -> CloseStep {
        self.phase = Phase::Saving(now + SAVE_WAIT);
        CloseStep::Save
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCES: [CloseSource; 2] = [CloseSource::Window, CloseSource::Menu];

    fn ready() -> (Closing, Instant) {
        let now = Instant::now();
        let mut c = Closing::new();
        assert_eq!(c.page(&PageMessage::Ready("hint".into()), now), CloseStep::Nothing);
        (c, now)
    }

    #[test]
    fn every_way_of_closing_asks_the_page_first() {
        for source in SOURCES {
            let (mut c, now) = ready();
            assert_eq!(c.request(source, now), CloseStep::Ask, "{source:?}");
            assert_eq!(c.page(&PageMessage::Go, now), CloseStep::Save);
            assert_eq!(c.page(&PageMessage::Flushed, now), CloseStep::Exit);
        }
    }

    #[test]
    fn closing_again_never_skips_the_question() {
        for source in SOURCES {
            let (mut c, now) = ready();
            assert_eq!(c.request(source, now), CloseStep::Ask);
            // 답이 오기 전의 키 반복
            for _ in 0..50 {
                assert_eq!(c.request(source, now), CloseStep::Nothing);
            }
            assert!(!c.confirming());
            assert_eq!(c.page(&PageMessage::Asking, now), CloseStep::ShowWindow);
            assert!(c.confirming());
            // 확인 창이 떠 있을 때의 키 반복: 페이지에 다시 물을 뿐 끝내지 않는다
            for i in 1..200u64 {
                let at = now + Duration::from_millis(30 * i);
                assert_eq!(c.tick(at), CloseStep::Nothing);
                assert_eq!(c.request(source, at), CloseStep::Ask);
                assert_eq!(c.request(source, at), CloseStep::Nothing);
                assert_eq!(c.page(&PageMessage::Asking, at), CloseStep::ShowWindow);
            }
            // 확인 창을 오래 두어도 시간 제한이 없다
            assert_eq!(c.deadline(), None);
            assert_eq!(c.page(&PageMessage::Stay, now), CloseStep::Nothing);
            assert!(!c.confirming());
            assert_eq!(c.request(source, now), CloseStep::Ask, "asks again after staying");
        }
    }

    #[test]
    fn an_unresponsive_page_closes_on_the_next_request() {
        for source in SOURCES {
            let (mut c, now) = ready();
            c.request(source, now);
            assert_eq!(c.tick(now + ANSWER_WAIT / 2), CloseStep::Nothing);
            assert_eq!(c.deadline(), Some(now + ANSWER_WAIT));
            assert_eq!(c.tick(now + ANSWER_WAIT), CloseStep::WarnStuck);
            assert!(c.stuck());
            assert_eq!(c.request(source, now + ANSWER_WAIT), CloseStep::Exit);
        }
    }

    #[test]
    fn a_page_that_hangs_behind_its_question_can_still_be_closed() {
        let (mut c, now) = ready();
        c.request(CloseSource::Window, now);
        c.page(&PageMessage::Asking, now);
        let later = now + Duration::from_secs(60);
        assert_eq!(c.request(CloseSource::Window, later), CloseStep::Ask);
        assert_eq!(c.tick(later + ANSWER_WAIT), CloseStep::WarnStuck);
        assert_eq!(c.request(CloseSource::Window, later + ANSWER_WAIT), CloseStep::Exit);
    }

    #[test]
    fn a_late_answer_is_still_used() {
        for (answer, step) in [
            (PageMessage::Asking, CloseStep::ShowWindow),
            (PageMessage::Stay, CloseStep::Nothing),
            (PageMessage::Go, CloseStep::Save),
        ] {
            let (mut c, now) = ready();
            c.request(CloseSource::Window, now);
            let late = now + ANSWER_WAIT * 2;
            c.tick(late);
            assert_eq!(c.page(&answer, late), step, "{answer:?}");
            assert!(!c.stuck());
        }
    }

    #[test]
    fn a_page_that_never_loaded_is_not_asked() {
        let now = Instant::now();
        let mut c = Closing::new();
        assert_eq!(c.request(CloseSource::Window, now), CloseStep::Save);
        assert_eq!(c.tick(now + SAVE_WAIT), CloseStep::Exit);

        // 새로 고치는 중
        let (mut c, now) = ready();
        c.request(CloseSource::Window, now);
        c.page(&PageMessage::Asking, now);
        c.page(&PageMessage::Unready, now);
        assert_eq!(c.request(CloseSource::Window, now), CloseStep::Save);
    }

    #[test]
    fn a_repeated_quit_key_does_not_cut_the_save_short() {
        let (mut c, now) = ready();
        c.request(CloseSource::Menu, now);
        c.page(&PageMessage::Go, now);
        assert!(c.saving());
        assert_eq!(c.request(CloseSource::Menu, now), CloseStep::Nothing);
        assert_eq!(c.page(&PageMessage::Asking, now), CloseStep::Nothing);
        // 창 닫기를 다시 요청하면 전처럼 바로 끝낸다
        assert_eq!(c.request(CloseSource::Window, now), CloseStep::Exit);
    }

    #[test]
    fn the_page_cannot_close_the_app_on_its_own() {
        let (mut c, now) = ready();
        assert_eq!(c.page(&PageMessage::Go, now), CloseStep::Nothing);
        assert_eq!(c.page(&PageMessage::Flushed, now), CloseStep::Nothing);
    }

    #[test]
    fn page_messages_are_parsed() {
        assert_eq!(PageMessage::parse("flushed"), Some(PageMessage::Flushed));
        assert_eq!(PageMessage::parse("close:asking"), Some(PageMessage::Asking));
        assert_eq!(PageMessage::parse("close:ready:다시 닫기: 종료"), Some(PageMessage::Ready("다시 닫기: 종료".into())));
        assert_eq!(PageMessage::parse("other"), None);
    }
}
