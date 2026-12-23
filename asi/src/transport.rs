//! Serialize Windows media commands and wait for acknowledgements without
//! blocking the radio link. A changing track must be allowed to finish loading.
use crate::log;
use std::time::{Duration, Instant};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows_future::IAsyncOperation;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const AUTO_RETRY: Duration = Duration::from_secs(4);
const SKIP_SPACING: Duration = Duration::from_millis(650);
const SKIP_SETTLE: Duration = Duration::from_secs(3);
const STABLE: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Play,
    Pause,
    Next,
    Previous,
}

impl Action {
    fn is_skip(self) -> bool {
        matches!(self, Self::Next | Self::Previous)
    }
    fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Next => "next",
            Self::Previous => "previous",
        }
    }
}

struct Request {
    action: Action,
    source: &'static str,
    at: Instant,
}
struct InFlight {
    request: Request,
    op: IAsyncOperation<bool>,
    at: Instant,
}

pub struct Transport {
    in_flight: Option<InFlight>,
    queued: Option<Request>,
    status: Option<Status>,
    stable_since: Instant,
    auto_after: Instant,
    skip_after: Instant,
    skip_settle: Instant,
    error_until: Option<Instant>,
}

impl Transport {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            in_flight: None,
            queued: None,
            status: None,
            stable_since: now,
            auto_after: now,
            skip_after: now,
            skip_settle: now,
            error_until: None,
        }
    }

    pub fn reset(&mut self) {
        if let Some(active) = self.in_flight.take() {
            let _ = active.op.Cancel();
        }
        *self = Self::new();
    }

    pub fn observe(&mut self, status: Status) {
        if self.status != Some(status) {
            self.status = Some(status);
            self.stable_since = Instant::now();
        }
    }

    pub fn request(&mut self, action: Action, source: &'static str) {
        // Keep the latest intent, not an unbounded line of stale gamepad presses.
        self.queued = Some(Request {
            action,
            source,
            at: Instant::now(),
        });
        self.error_until = None;
    }

    pub fn pending(&self) -> bool {
        self.in_flight.is_some() || self.queued.is_some()
    }

    pub fn notice(&self) -> &'static str {
        let action = self
            .queued
            .as_ref()
            .map(|r| r.action)
            .or_else(|| self.in_flight.as_ref().map(|r| r.request.action));
        match action {
            Some(Action::Next | Action::Previous) => "switching",
            Some(Action::Pause) => "pausing",
            Some(Action::Play) => "playing_pending",
            None if self.error_until.is_some_and(|until| Instant::now() < until) => "unresponsive",
            None if self.status == Some(Status::Changing)
                || (Instant::now() < self.skip_settle && self.status != Some(Status::Playing)) =>
            {
                "switching"
            }
            None => "idle",
        }
    }

    pub fn poll(&mut self) {
        let Some(active) = self.in_flight.as_ref() else {
            return;
        };
        let result = match active.op.Status() {
            Ok(status) if status.0 == 0 && active.at.elapsed() < CONTROL_TIMEOUT => return,
            Ok(status) if status.0 == 0 => {
                let _ = active.op.Cancel();
                Err("Windows media request timed out".to_owned())
            }
            Ok(_) => active
                .op
                .GetResults()
                .map_err(|e| e.to_string())
                .and_then(|accepted| {
                    if accepted {
                        Ok(())
                    } else {
                        Err("Yandex Music refused the command".into())
                    }
                }),
            Err(e) => Err(e.to_string()),
        };
        let active = self.in_flight.take().unwrap();
        match result {
            Ok(()) => log(&format!(
                "link: {} ({}) acknowledged in {} ms",
                active.request.action.name(),
                active.request.source,
                active.at.elapsed().as_millis()
            )),
            Err(error) => {
                log(&format!(
                    "link: {} ({}): {error}",
                    active.request.action.name(),
                    active.request.source
                ));
                self.error_until = Some(Instant::now() + Duration::from_secs(4));
                // Give a late or refused request time to settle before automatic replay.
                self.auto_after = Instant::now() + AUTO_RETRY;
            }
        }
    }

    pub fn dispatch(&mut self, session: &Session, wanted: bool) -> Option<Action> {
        if !wanted {
            self.queued = None;
            return None;
        }
        if self.in_flight.is_some() {
            return None;
        }
        let request = self.queued.as_ref()?;
        if request.at.elapsed() > Duration::from_secs(5) {
            self.queued = None;
            self.error_until = Some(Instant::now() + Duration::from_secs(4));
            return None;
        }
        let now = Instant::now();
        if request.action.is_skip() && now < self.skip_after {
            return None;
        }
        // During loading, allow an intentional new skip after a short grace, but
        // never interrupt the same transition with many requests in one tick.
        if request.action.is_skip()
            && self.status == Some(Status::Changing)
            && now < self.skip_settle
        {
            return None;
        }
        if request.action == Action::Play && self.status == Some(Status::Changing) {
            return None;
        }
        let request = self.queued.take().unwrap();
        let action = request.action;
        self.start(session, request).then_some(action)
    }

    fn start(&mut self, session: &Session, request: Request) -> bool {
        let now = Instant::now();
        self.auto_after = now + AUTO_RETRY;
        if request.action.is_skip() {
            self.skip_after = now + SKIP_SPACING;
            self.skip_settle = now + SKIP_SETTLE;
        }
        let operation = match request.action {
            Action::Play => session.TryPlayAsync(),
            Action::Pause => session.TryPauseAsync(),
            Action::Next => session.TrySkipNextAsync(),
            Action::Previous => session.TrySkipPreviousAsync(),
        };
        match operation {
            Ok(op) => {
                self.in_flight = Some(InFlight {
                    request,
                    op,
                    at: now,
                });
                true
            }
            Err(e) => {
                log(&format!(
                    "link: {} ({}): {e}",
                    request.action.name(),
                    request.source
                ));
                self.error_until = Some(now + Duration::from_secs(4));
                false
            }
        }
    }

    pub fn auto(&mut self, session: &Session, action: Action) -> bool {
        let now = Instant::now();
        if self.pending() || now < self.auto_after {
            return false;
        }
        if action == Action::Play && !self.can_auto_play(now) {
            return false;
        }
        self.start(
            session,
            Request {
                action,
                source: "automatic",
                at: now,
            },
        )
    }

    fn can_auto_play(&self, now: Instant) -> bool {
        now >= self.auto_after
            && now >= self.skip_settle
            && now.duration_since(self.stable_since) >= STABLE
            && matches!(
                self.status,
                Some(Status::Paused | Status::Stopped | Status::Opened)
            )
    }
}

/// Bound the few WinRT reads that still use a synchronous result. In particular,
/// a hung thumbnail provider must not prevent the next media control from running.
pub fn wait_until<T: windows_core::RuntimeType>(
    op: IAsyncOperation<T>,
    deadline: Instant,
) -> windows::core::Result<T> {
    loop {
        if op.Status()?.0 != 0 {
            return op.GetResults();
        }
        if Instant::now() >= deadline {
            let _ = op.Cancel();
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x800705b4u32 as i32),
                "Windows media operation timed out",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loading_and_recent_controls_do_not_trigger_auto_play() {
        let mut transport = Transport::new();
        transport.observe(Status::Changing);
        let now = Instant::now();
        assert!(!transport.can_auto_play(now + Duration::from_secs(10)));
        transport.observe(Status::Paused);
        assert!(!transport.can_auto_play(now));
        transport.auto_after = now + AUTO_RETRY;
        transport.skip_settle = now + SKIP_SETTLE;
        assert!(!transport.can_auto_play(now + Duration::from_secs(2)));
        assert!(transport.can_auto_play(now + Duration::from_secs(5)));
    }
}
