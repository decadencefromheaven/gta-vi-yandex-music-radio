//! Optional local phone-kit bridge. It accepts commands only from the current
//! game session and leaves the existing radio audio and media-session ownership intact.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Media::Control::GlobalSystemMediaTransportControlsSession as Session;

static CAPTURING_INPUT: AtomicBool = AtomicBool::new(false);

#[no_mangle]
pub extern "system" fn ym_phone_capture(active: i32) {
    CAPTURING_INPUT.store(active != 0, Ordering::Release);
}

pub fn capturing_input() -> bool {
    CAPTURING_INPUT.load(Ordering::Acquire)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    Resume,
    Pause,
    Next,
    Previous,
    Activate,
}

pub struct Phone {
    dir: PathBuf,
    session_id: String,
    last_command: String,
    last_state: Instant,
    pub paused: bool,
    cover_id: String,
    timeline: crate::phone_time::Timeline,
    activation_at: Option<Instant>,
    resume_check: bool,
    command_write: Option<SystemTime>,
    reported_command: String,
    reported_activation: &'static str,
    control: &'static str,
    reported_control: &'static str,
}

impl Phone {
    pub fn new() -> std::io::Result<Self> {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or_else(|| std::io::Error::other("runner folder missing"))?
            .join("plugins")
            .join("ym-phone");
        std::fs::create_dir_all(&dir)?;
        let session_id = format!("{}-{}", std::process::id(), timestamp());
        let mut phone = Self {
            dir,
            session_id,
            last_command: String::new(),
            last_state: Instant::now() - Duration::from_secs(2),
            paused: false,
            cover_id: String::new(),
            timeline: crate::phone_time::Timeline::new(),
            activation_at: None,
            resume_check: false,
            command_write: None,
            reported_command: String::new(),
            reported_activation: "idle",
            control: "idle",
            reported_control: "idle",
        };
        phone.publish(None, false, false, "", "", "");
        Ok(phone)
    }

    pub fn command(&mut self, tuned: bool, can_activate: bool) -> Option<Command> {
        if !tuned {
            self.paused = false;
        }
        let path = self.dir.join("command.json");
        let metadata = std::fs::metadata(&path).ok()?;
        if metadata.len() > 4096 {
            return None;
        }
        let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        self.command_write = metadata.modified().ok();
        if value["session"].as_str()? != self.session_id {
            return None;
        }
        let id = value["id"].as_str()?;
        if id.is_empty() || id == self.last_command {
            return None;
        }
        self.last_command = id.to_owned();
        if !tuned {
            if can_activate && value["command"].as_str() == Some("play") {
                self.activation_at = Some(Instant::now());
                self.resume_check = false;
                return Some(Command::Activate);
            }
            return None;
        }
        match value["command"].as_str()? {
            "play" => {
                self.paused = true;
                self.activation_at = Some(Instant::now());
                self.resume_check = true;
                Some(Command::Resume)
            }
            "pause" => {
                self.paused = true;
                crate::phone_tune::cancel();
                Some(Command::Pause)
            }
            "next" => {
                crate::phone_tune::cancel();
                Some(Command::Next)
            }
            "previous" => {
                crate::phone_tune::cancel();
                Some(Command::Previous)
            }
            _ => None,
        }
    }

    /// The link loop checks this inexpensive file timestamp between regular media polls.
    pub fn command_waiting(&self) -> bool {
        self.reported_activation != crate::phone_tune::status()
            || std::fs::metadata(self.dir.join("command.json"))
                .and_then(|m| m.modified())
                .ok()
                .is_some_and(|modified| self.command_write != Some(modified))
    }

    pub fn approve_resume(&mut self, tuned: bool) -> bool {
        if !self.resume_check || !crate::phone_tune::take_authorized() {
            return false;
        }
        self.resume_check = false;
        self.activation_at = None;
        if tuned {
            self.paused = false;
        }
        tuned
    }

    pub fn set_control(&mut self, control: &'static str) {
        self.control = control;
    }

    pub fn publish(
        &mut self,
        session: Option<&Session>,
        tuned: bool,
        playing: bool,
        title: &str,
        artist: &str,
        album: &str,
    ) {
        if self.last_state.elapsed() < Duration::from_millis(250)
            && self.reported_command == self.last_command
            && self.reported_activation == crate::phone_tune::status()
            && self.reported_control == self.control
        {
            return;
        }
        self.last_state = Instant::now();
        let native = session
            .and_then(|s| s.GetTimelineProperties().ok())
            .map(|t| {
                let position = t.Position().map(|p| p.Duration / 10_000).unwrap_or(0);
                let duration = t.EndTime().map(|p| p.Duration / 10_000).unwrap_or(0).max(0);
                let last_update = t
                    .LastUpdatedTime()
                    .map(|p| p.UniversalTime / 10_000)
                    .unwrap_or(0);
                let now = timestamp() as i64 + 11_644_473_600_000;
                let elapsed = if playing && last_update > 0 {
                    (now - last_update).max(0)
                } else {
                    0
                };
                ((position + elapsed).clamp(0, duration), duration)
            })
            .filter(|&(_, duration)| duration > 0);
        let (position, duration) = native
            .or_else(|| session.and_then(|_| self.timeline.get(title, playing)))
            .unwrap_or((-1, -1));
        if session.is_none()
            || (tuned && !self.resume_check && crate::phone_tune::status() == "sent")
        {
            self.activation_at = None;
            self.resume_check = false;
            crate::phone_tune::cancel();
        }
        let mut activation = crate::phone_tune::status();
        if self
            .activation_at
            .is_some_and(|at| at.elapsed() > Duration::from_secs(5))
            && matches!(activation, "pending" | "sent")
        {
            crate::phone_tune::timeout();
            self.activation_at = None;
            activation = "timeout";
        }
        self.reported_command.clone_from(&self.last_command);
        self.reported_activation = activation;
        self.reported_control = self.control;
        let data = json!({"session":self.session_id,"updated":timestamp(),"available":session.is_some(),
            "tuned":tuned,"playing":playing,"title":title,"artist":artist,"album":album,
            "position_ms":position,"duration_ms":duration,"cover_id":self.cover_id,"activation":activation,"control":self.control,"want_play":tuned && !self.paused,
            "ack": self.last_command});
        let _ = write_atomic(
            &self.dir,
            "state.json",
            serde_json::to_string(&data).unwrap().as_bytes(),
        );
    }

    // The existing radio artwork decoder returns a small square RGBA buffer.
    // Keep it separate from the frequent playback-state messages.
    pub fn has_cover(&self, hash: u64) -> bool {
        self.cover_id == format!("{hash:016x}")
    }

    pub fn cover(&mut self, cover: Option<(u64, &[u8])>) {
        let (id, pixels) = match cover {
            Some((hash, pixels)) => (format!("{hash:016x}"), pixels),
            None => (String::new(), &[][..]),
        };
        if id == self.cover_id {
            return;
        }
        const HEX: &[u8] = b"0123456789abcdef";
        let encoded: String = pixels
            .iter()
            .flat_map(|b| {
                [
                    HEX[(b >> 4) as usize] as char,
                    HEX[(b & 15) as usize] as char,
                ]
            })
            .collect();
        let value = json!({"id":id,"rgba":encoded});
        if write_atomic(
            &self.dir,
            "cover.json",
            serde_json::to_string(&value).unwrap().as_bytes(),
        )
        .is_ok()
        {
            self.cover_id = id;
        }
    }
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn write_atomic(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_only_run_once_for_the_current_tuned_session() {
        let dir = std::env::temp_dir().join(format!(
            "ym-phone-test-{}-{}",
            std::process::id(),
            timestamp()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut phone = Phone {
            dir: dir.clone(),
            session_id: "current".into(),
            last_command: String::new(),
            last_state: Instant::now(),
            paused: false,
            cover_id: String::new(),
            timeline: crate::phone_time::Timeline::new(),
            activation_at: None,
            resume_check: false,
            command_write: None,
            reported_command: String::new(),
            reported_activation: "idle",
            control: "idle",
            reported_control: "idle",
        };
        let command = |session: &str, id: &str, action: &str| {
            write_atomic(
                &dir,
                "command.json",
                json!({"session":session,"id":id,"command":action})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        };
        command("previous-run", "1", "pause");
        assert_eq!(phone.command(true, true), None);
        command("current", "2", "pause");
        assert_eq!(phone.command(true, true), Some(Command::Pause));
        assert!(phone.paused);
        assert_eq!(phone.command(true, true), None);
        assert_eq!(phone.command(false, true), None);
        assert!(!phone.paused);
        command("current", "3", "next");
        assert_eq!(phone.command(false, true), None);
        assert_eq!(phone.command(true, true), None);
        command("current", "4", "previous");
        assert_eq!(phone.command(true, true), Some(Command::Previous));
        command("current", "5", "play");
        assert_eq!(phone.command(false, true), Some(Command::Activate));
        assert_eq!(phone.command(false, true), None);
        std::fs::remove_file(dir.join("command.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
