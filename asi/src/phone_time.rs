//! Read the Yandex Music desktop player's public accessibility labels when SMTC has no timeline.
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;

type Sample = (String, i64, i64, Instant);

pub struct Timeline {
    requests: Option<SyncSender<String>>,
    results: Receiver<Option<Sample>>,
    worker: Option<JoinHandle<()>>,
    sample: Option<Sample>,
    requested: Option<Instant>,
    busy: bool,
    last_position: Option<(String, i64, i64)>,
}

impl Timeline {
    pub fn new() -> Self {
        let (send, receive) = mpsc::sync_channel::<String>(1);
        let (result_send, results) = mpsc::channel();
        let worker = thread::spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            if let Ok(uia) =
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            {
                if let Ok(settings) = uia.cast::<IUIAutomation2>() {
                    let _ = settings.SetConnectionTimeout(500);
                    let _ = settings.SetTransactionTimeout(500);
                }
                while let Ok(title) = receive.recv() {
                    let sample = read(&uia, &title)
                        .map(|(position, duration)| (title, position, duration, Instant::now()));
                    if result_send.send(sample).is_err() {
                        break;
                    }
                }
            }
            CoUninitialize();
        });
        Self {
            requests: Some(send),
            results,
            worker: Some(worker),
            sample: None,
            requested: None,
            busy: false,
            last_position: None,
        }
    }

    pub fn get(&mut self, title: &str, playing: bool) -> Option<(i64, i64)> {
        if let Ok(sample) = self.results.try_recv() {
            if sample.is_some() { self.sample = sample; }
            self.busy = false;
        }
        if !self.busy
            && !title.is_empty()
            && self
                .requested
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.requested = Some(Instant::now());
            self.busy = self.requests.as_ref()?.try_send(title.to_owned()).is_ok();
        }
        let (sample_title, position, duration, at) = self.sample.as_ref()?;
        if sample_title != title || at.elapsed() > Duration::from_secs(4) {
            return None;
        }
        let elapsed = if playing {
            at.elapsed().as_millis() as i64
        } else {
            0
        };
        let duration = *duration;
        let mut current = (position + elapsed).min(duration);
        // The desktop labels are rounded to whole seconds. A new measurement can
        // be slightly behind our interpolated value without a real seek.
        if playing {
            if let Some((last_title, last_position, last_duration)) = &self.last_position {
                if last_title == title && *last_duration == duration && *last_position > current && *last_position - current <= 1500 {
                    current = *last_position;
                }
            }
        }
        self.last_position = Some((title.to_owned(), current, duration));
        Some((current, duration))
    }
}

impl Drop for Timeline {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn parse_time(value: &str) -> Option<i64> {
    let fields = value
        .trim()
        .split(':')
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if !(2..=3).contains(&fields.len())
        || fields.iter().any(|&v| v < 0)
        || fields[fields.len() - 1] >= 60
    {
        return None;
    }
    fields
        .into_iter()
        .try_fold(0i64, |sum, n| sum.checked_mul(60)?.checked_add(n))?
        .checked_mul(1000)
}

unsafe fn read(uia: &IUIAutomation, title: &str) -> Option<(i64, i64)> {
    let condition = |id: &str| {
        uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
            .ok()
    };
    let title_condition = condition("TitleButton")?;
    let time_condition = condition("Time")?;
    let walker = uia.ControlViewWalker().ok()?;
    for hwnd in crate::artists::spotify_windows() {
        let Ok(root) = uia.ElementFromHandle(HWND(hwnd as _)) else {
            continue;
        };
        let Ok(label) = root.FindFirst(TreeScope_Descendants, &title_condition) else {
            continue;
        };
        if label
            .CurrentName()
            .ok()
            .is_none_or(|name| name.to_string() != title)
        {
            continue;
        }
        let Ok(time) = root.FindFirst(TreeScope_Descendants, &time_condition) else {
            continue;
        };
        let Some(position) = time
            .CurrentName()
            .ok()
            .and_then(|v| parse_time(&v.to_string()))
        else {
            continue;
        };
        let Ok(end) = walker.GetNextSiblingElement(&time) else {
            continue;
        };
        if end.CurrentControlType().ok() != Some(UIA_TextControlTypeId) {
            continue;
        }
        let Some(duration) = end
            .CurrentName()
            .ok()
            .and_then(|v| parse_time(&v.to_string()))
        else {
            continue;
        };
        if duration > 0
            && position <= duration
            && label
                .CurrentName()
                .ok()
                .is_some_and(|name| name.to_string() == title)
        {
            return Some((position, duration));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_player_labels() {
        assert_eq!(parse_time("3:42"), Some(222000));
        assert_eq!(parse_time("1:02:03"), Some(3723000));
        assert_eq!(parse_time("—"), None);
    }

    #[test]
    #[ignore = "requires the Yandex Music desktop player and a current media session"]
    fn live_timeline() {
        use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let manager = Manager::RequestAsync().unwrap().join().unwrap();
            let sessions = manager.GetSessions().unwrap();
            let session = (0..sessions.Size().unwrap())
                .filter_map(|i| sessions.GetAt(i).ok())
                .find(|s| {
                    s.SourceAppUserModelId()
                        .is_ok_and(|id| crate::media_source::is_session(&id.to_string()))
                })
                .expect("Yandex Music session");
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
            let mut sample = None;
            for _ in 0..3 {
                let title = session
                    .TryGetMediaPropertiesAsync()
                    .unwrap()
                    .join()
                    .unwrap()
                    .Title()
                    .unwrap()
                    .to_string();
                sample = read(&uia, &title);
                if sample.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            let (position, duration) =
                sample.expect("timeline from the media application's accessible window");
            assert!(duration > 0 && position >= 0 && position <= duration);
            println!("timeline: {} / {} ms", position, duration);
            drop(uia);
            drop(session);
            drop(sessions);
            drop(manager);
            CoUninitialize();
        }
    }
}
