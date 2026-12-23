//! One JPEG of the page, by WebView2's CapturePreview into an in-memory stream.

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::CapturePreviewCompletedHandler;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

pub type Done = Box<dyn FnOnce(Option<Vec<u8>>)>;

pub fn jpeg(webview: &ICoreWebView2, done: Done) -> windows::core::Result<()> {
    let stream: IStream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true)? };
    let kept = stream.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
        let bytes = result.ok().and_then(|_| read_all(&kept));
        done(bytes);
        Ok(())
    }));
    unsafe { webview.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, &stream, &handler) }
}

pub(super) fn read_all(stream: &IStream) -> Option<Vec<u8>> {
    unsafe {
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let len = stat.cbSize as usize;
        if len == 0 {
            return None;
        }
        let global = GetHGlobalFromStream(stream).ok()?;
        let ptr = GlobalLock(global) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}
