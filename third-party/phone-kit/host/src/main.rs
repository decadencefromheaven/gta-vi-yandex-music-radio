//! phone-kit web host.
//!
//! Started by the phone-kit VISE plugin. Talks JSON lines: commands on stdin, messages on
//! stdout, its own log on stderr (the plugin sends that to phone_kit_host.log).
//!
//! One hidden WebView2 renders the open app at 690 x 1206 (a 345 x 603 CSS viewport at 2x).
//! While an app is open the page is captured as a JPEG up to 30 times a second; a capture that
//! differs from the last one is written to `scripts/phone_kit/frames/` and announced with
//! `{"t":"frame",...}`, so a still page costs the game nothing. WebView2 itself is only created
//! when the first app opens; until then the host is a few megabytes.
//!
//! `--render <app> --frames <n>` renders an app without the game (for tests) and exits.
#![windows_subsystem = "windows"]

mod apps;
mod capture;
mod yandex;

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, WebMessageReceivedEventHandler,
};
use windows::core::{w, Interface, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The phone screen's render target size (Palmshift and vise-trailer use the same).
pub const W: i32 = 690;
pub const H: i32 = 1206;
const ZOOM: f64 = 2.0;
const FRAME_SLOTS: u64 = 8;
const CAPTURE_EVERY: Duration = Duration::from_millis(33);
const HOST_NAME: &str = "app.phone-kit";

/// Prints one message line on stdout (the plugin turns it into a Luau event).
pub fn send(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

pub fn log(m: impl AsRef<str>) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{}", m.as_ref());
    let _ = err.flush();
}

struct Args {
    vise: PathBuf,
    pid: Option<u32>,
    render: Option<String>,
    frames: u32,
    debug: bool,
    demo: bool,
    pad: Vec<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args { vise: PathBuf::new(), pid: None, render: None, frames: 1, debug: false, demo: false, pad: Vec::new() };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--vise" => a.vise = it.next().map(PathBuf::from).ok_or("--vise needs a folder")?,
            "--pid" => a.pid = it.next().and_then(|p| p.parse().ok()),
            "--render" => a.render = it.next(),
            "--frames" => a.frames = it.next().and_then(|n| n.parse().ok()).unwrap_or(1),
            "--debug" => a.debug = true,
            "--demo" => a.demo = true,
            "--pad" => {
                a.pad = it.next().unwrap_or_default().split(',').map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect()
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if !a.vise.join("scripts").is_dir() {
        return Err(format!("{} has no scripts folder (--vise must be VISE's folder)", a.vise.display()));
    }
    Ok(a)
}

/// Everything the window's timer works on. Lives on the UI thread only.
struct Host {
    hwnd: HWND,
    root: PathBuf,   // scripts\phone_kit
    frames: PathBuf, // scripts\phone_kit\frames
    debug: bool,
    rx: mpsc::Receiver<String>,
    game: Option<HANDLE>,
    view: Option<View>,
    app: Option<String>,
    files: std::collections::HashMap<String, (Vec<PathBuf>, apps::Access)>,
    seq: u64,
    last_hash: u64,
    last_capture: Instant,
    capturing: bool,
    capture_on_demand: bool,
    dirty: bool,
    dirty_since: Instant,
    native_player: Option<yandex::Player>,
    render: Option<(u32, u32)>, // (frames wanted, frames written) in --render mode
    pad: std::collections::VecDeque<String>, // --pad: buttons pressed one by one in --render mode
    next_pad: Instant,
    quit: bool,
}

struct View {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    /// Set while WebView2 starts: its waits pump messages, and the timer must not run then.
    static STARTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// --demo: built-in game calls get sample answers, for previews without the game.
    static DEMO: RefCell<Option<(i64, i64)>> = const { RefCell::new(None) };
}

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.borrow_mut().as_mut().map(f))
}

fn main() {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            log(format!("phone-kit-host: {e}"));
            std::process::exit(2);
        }
    };
    if let Err(e) = run(a) {
        log(format!("phone-kit-host: {e}"));
        std::process::exit(3);
    }
}

fn run(a: Args) -> Result<(), String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(|e| e.to_string())?;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let root = a.vise.join("scripts").join("phone_kit");
    let frames = root.join("frames");
    std::fs::create_dir_all(&frames).map_err(|e| format!("cannot create {}: {e}", frames.display()))?;
    for e in std::fs::read_dir(&frames).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(e.path());
    }

    // stdin lines go to the UI thread through a channel; the timer drains it.
    let (tx, rx) = mpsc::channel::<String>();
    if a.render.is_none() {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
            let _ = tx.send(r#"{"t":"quit"}"#.into());
        });
    }

    let game = a.pid.and_then(|pid| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok() });
    let hwnd = create_window()?;
    let host = Host {
        hwnd,
        root: root.clone(),
        frames,
        debug: a.debug,
        rx,
        game,
        view: None,
        app: None,
        files: Default::default(),
        seq: 0,
        last_hash: 0,
        last_capture: Instant::now(),
        capturing: false,
        capture_on_demand: false,
        dirty: true,
        dirty_since: Instant::now(),
        native_player: None,
        render: a.render.as_ref().map(|_| (a.frames, 0)),
        pad: a.pad.into_iter().collect(),
        next_pad: Instant::now() + Duration::from_millis(1500),
        quit: false,
    };
    HOST.with(|h| *h.borrow_mut() = Some(host));
    if a.demo {
        DEMO.with(|d| *d.borrow_mut() = Some((2_450, 18_320)));
    }

    send(json!({"t": "apps", "list": apps::scan(&root)}));
    if let Some(app) = a.render {
        open(&app);
    }
    log("phone-kit-host ready");

    unsafe {
        SetTimer(Some(hwnd), 1, 16, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if with_host(|h| h.quit).unwrap_or(true) {
                break;
            }
        }
    }
    with_host(|h| {
        if let Some(v) = h.view.take() {
            unsafe {
                let _ = v.controller.Close();
            }
        }
    });
    Ok(())
}

fn create_window() -> Result<HWND, String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("PhoneKitHost"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A real, shown window far off screen: WebView2 keeps rendering it (a hidden one is throttled).
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("PhoneKitHost"),
            w!("phone-kit"),
            WS_POPUP,
            -20000,
            -20000,
            W,
            H,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(hwnd)
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TIMER {
        tick();
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Every 16 ms: commands, the game's health, and a capture when one is due.
fn tick() {
    if STARTING.with(|s| s.get()) {
        return;
    }
    let lines: Vec<String> = with_host(|h| h.rx.try_iter().collect()).unwrap_or_default();
    for line in lines {
        match serde_json::from_str::<Value>(&line) {
            Ok(v) => command(&v),
            Err(e) => log(format!("bad command ({e}): {line}")),
        }
    }
    let game_gone = with_host(|h| {
        h.game.is_some_and(|g| unsafe { WaitForSingleObject(g, 0) } == WAIT_OBJECT_0)
    })
    .unwrap_or(false);
    if game_gone {
        log("the game is gone; quitting");
        with_host(|h| h.quit = true);
        unsafe { PostQuitMessage(0) };
        return;
    }
    let press = with_host(|h| {
        if (h.view.is_none() && h.native_player.is_none()) || h.pad.is_empty() || Instant::now() < h.next_pad {
            return None;
        }
        h.next_pad = Instant::now() + Duration::from_millis(400);
        h.pad.pop_front()
    })
    .flatten();
    if let Some(b) = press {
        log(format!("pad {b}"));
        command(&json!({"t": "pad", "b": b}));
    }
    if let Some(bytes) = with_host(|h| h.native_player.as_mut().and_then(|p| p.tick())).flatten() {
        done_capture(Some(bytes));
    }
    let due = with_host(|h| {
        h.native_player.is_none() && h.view.is_some() && h.app.is_some() && !h.capturing && h.last_capture.elapsed() >= CAPTURE_EVERY
            && (!h.capture_on_demand || (h.dirty && h.dirty_since.elapsed() >= Duration::from_millis(16)))
    })
    .unwrap_or(false);
    if due {
        start_capture();
    }
}

fn command(v: &Value) {
    let t = v["t"].as_str().unwrap_or("");
    match t {
        "hello" | "apps" => {
            let root = with_host(|h| h.root.clone()).unwrap();
            send(json!({"t": "apps", "list": apps::scan(&root)}));
        }
        "open" => {
            if let Some(app) = v["app"].as_str() {
                open(app);
            }
        }
        "close" => close(),
        "quit" => {
            close();
            with_host(|h| h.quit = true);
            unsafe { PostQuitMessage(0) };
        }
        // Everything else is for the page: pad buttons, keys, replies to calls, events.
        "pad" | "key" => {
            let button = if t == "pad" { v["b"].as_str() } else { match v["vk"].as_u64() {Some(37)=>Some("left"),Some(39)=>Some("right"),Some(13)=>Some("a"),Some(27|8)=>Some("b"),_=>None} };
            let handled = with_host(|h| h.native_player.as_mut().map(|p| button.is_none_or(|b| p.press(b)))).flatten();
            match handled { Some(false) => send(json!({"t":"exit", "app": "yandex-music"})), Some(true) => {}, None => post_to_page(v) }
        }
        "reply" | "event" => post_to_page(v),
        "retry" => {}
        other => log(format!("unknown command {other}")),
    }
}

fn post_to_page(v: &Value) {
    with_host(|h| {
        if let Some(view) = &h.view {
            let text = v.to_string();
            let text = CoTaskMemPWSTR::from(text.as_str());
            unsafe {
                if let Err(e) = view.webview.PostWebMessageAsJson(*text.as_ref().as_pcwstr()) {
                    log(format!("could not post to the page: {e}"));
                }
            }
        }
    });
}

fn open(app: &str) {
    let Some(root) = with_host(|h| h.root.clone()) else { return };
    let Some(entry) = apps::entry(&root, app) else {
        log(format!("no app {app}"));
        send(json!({"t": "exit", "app": app, "why": "missing"}));
        return;
    };
    let files = apps::files(&root, app);
    if apps::native_player(&root, app) {
        if let Some(player) = yandex::Player::new(&files, root.join("apps").join(app).join("icon-round.png")) {
            with_host(|h| { h.app = Some(app.to_string()); h.files = files; h.native_player = Some(player); h.last_hash = 0; });
            log(format!("opened {app} (native bitmap)"));
            return;
        }
        log(format!("native bitmap unavailable for {app}; using WebView"));
    }
    if with_host(|h| h.view.is_none()).unwrap_or(false) {
        STARTING.with(|s| s.set(true));
        let made = create_view();
        STARTING.with(|s| s.set(false));
        match made {
            Ok(view) => {
                with_host(|h| h.view = Some(view));
            }
            Err(e) => {
                log(format!("WebView2 could not start: {e}"));
                send(json!({"t": "exit", "app": app, "why": "webview2"}));
                return;
            }
        }
    }
    let (on_demand, scale) = apps::capture_settings(&root, app);
    with_host(|h| {
        h.app = Some(app.to_string());
        h.files = files;
        h.native_player = None;
        h.last_hash = 0;
        h.capture_on_demand = on_demand && h.render.is_none();
        h.dirty = true;
        h.dirty_since = Instant::now();
        let view = h.view.as_ref().unwrap();
        let url = format!("https://{HOST_NAME}/apps/{app}/{entry}");
        let url = CoTaskMemPWSTR::from(url.as_str());
        unsafe {
            let width = (f64::from(W) * scale / ZOOM).round() as i32;
            let height = (f64::from(H) * scale / ZOOM).round() as i32;
            let _ = view.controller.SetBounds(RECT { left: 0, top: 0, right: width, bottom: height });
            let _ = view.controller.SetZoomFactor(scale);
            if let Ok(w8) = view.webview.cast::<ICoreWebView2_8>() {
                let _ = w8.SetIsMuted(false);
            }
            if let Err(e) = view.webview.Navigate(*url.as_ref().as_pcwstr()) {
                log(format!("navigate failed: {e}"));
            }
        }
    });
    log(format!("opened {app}"));
}

fn close() {
    with_host(|h| {
        h.native_player = None;
        if h.app.take().is_some() {
            if let Some(view) = &h.view {
                unsafe {
                    if let Ok(w8) = view.webview.cast::<ICoreWebView2_8>() {
                        let _ = w8.SetIsMuted(true);
                    }
                    let _ = view.webview.Navigate(w!("about:blank"));
                }
            }
            log("closed");
        }
    });
}

fn create_view() -> Result<View, String> {
    let (hwnd, root, debug, render) = with_host(|h| (h.hwnd, h.root.clone(), h.debug, h.render.is_some())).unwrap();
    // --render gets its own profile, so previews never touch the storage of the apps in the game.
    let data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("phone-kit")
        .join(if render { "WebView2-render" } else { "WebView2" });
    let data_w = CoTaskMemPWSTR::from(data.to_string_lossy().as_ref());
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(
            "--disable-background-timer-throttling --disable-renderer-backgrounding \
             --disable-backgrounding-occluded-windows --autoplay-policy=no-user-gesture-required"
                .to_string(),
        );
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();

    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(None, *data_w.as_ref().as_pcwstr(), &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, env| {
            code?;
            tx.send(env.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("channel");
            Ok(())
        }),
    )
    .map_err(|e| format!("{e:?}"))?;
    let env = rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            env.CreateCoreWebView2Controller(hwnd, &handler).map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, c| {
            code?;
            tx.send(c.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("channel");
            Ok(())
        }),
    )
    .map_err(|e| format!("{e:?}"))?;
    let controller = rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;

    unsafe {
        // Exact pixels whatever the monitor's scale: 1.0 raster scale, 2x zoom.
        if let Ok(c3) = controller.cast::<ICoreWebView2Controller3>() {
            let _ = c3.SetShouldDetectMonitorScaleChanges(false);
            let _ = c3.SetRasterizationScale(1.0);
        }
        controller.SetBounds(RECT { left: 0, top: 0, right: W, bottom: H }).map_err(|e| e.to_string())?;
        controller.SetZoomFactor(ZOOM).map_err(|e| e.to_string())?;
        controller.SetIsVisible(true).map_err(|e| e.to_string())?;
        if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
            let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 0, G: 0, B: 0 });
        }
    }
    let webview = unsafe { controller.CoreWebView2() }.map_err(|e| e.to_string())?;

    unsafe {
        let settings = webview.Settings().map_err(|e| e.to_string())?;
        let _ = settings.SetAreDefaultContextMenusEnabled(false);
        let _ = settings.SetAreDevToolsEnabled(debug);
        let _ = settings.SetIsStatusBarEnabled(false);
        let _ = settings.SetIsZoomControlEnabled(false);
        let _ = settings.SetAreDefaultScriptDialogsEnabled(false);
        // Apps and the SDK are served from scripts\phone_kit as https://app.phone-kit/.
        let w3 = webview.cast::<ICoreWebView2_3>().map_err(|e| e.to_string())?;
        let folder = CoTaskMemPWSTR::from(root.to_string_lossy().as_ref());
        w3.SetVirtualHostNameToFolderMapping(
            w!("app.phone-kit"),
            *folder.as_ref().as_pcwstr(),
            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
        )
        .map_err(|e| e.to_string())?;
    }

    // The page SDK, put into every phone-kit page before its own scripts run.
    let sdk = std::fs::read_to_string(root.join("sdk").join("phone-kit.js"))
        .map_err(|e| format!("cannot read sdk/phone-kit.js: {e}"))?;
    let boot = format!("if (location.host === '{HOST_NAME}') {{\n{sdk}\n}}");
    let wv = webview.clone();
    AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            let js = CoTaskMemPWSTR::from(boot.as_str());
            wv.AddScriptToExecuteOnDocumentCreated(*js.as_ref().as_pcwstr(), &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(|code, _id| code),
    )
    .map_err(|e| format!("{e:?}"))?;

    // Messages from the page: calls into the game, closing the app, logs.
    unsafe {
        let mut token = 0i64;
        webview
            .add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(|_wv, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut source = PWSTR::null();
                    if args.Source(&mut source).is_ok() {
                        let source = CoTaskMemPWSTR::from(source).to_string();
                        if !source.starts_with(&format!("https://{HOST_NAME}/")) {
                            return Ok(());
                        }
                    }
                    let mut msg = PWSTR::null();
                    if args.WebMessageAsJson(&mut msg).is_ok() {
                        let msg = CoTaskMemPWSTR::from(msg).to_string();
                        if let Ok(v) = serde_json::from_str::<Value>(&msg) {
                            from_page(v);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| e.to_string())?;
        // Only phone-kit pages: anything else is refused before it loads.
        webview
            .add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_wv, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let uri = CoTaskMemPWSTR::from(uri).to_string();
                    if !(uri.starts_with(&format!("https://{HOST_NAME}/")) || uri == "about:blank") {
                        log(format!("refused navigation to {uri}"));
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| e.to_string())?;
        webview
            .add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_wv, args| {
                    if let Some(args) = args {
                        args.SetHandled(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| e.to_string())?;
    }
    log("WebView2 started");
    Ok(View { controller, webview })
}

fn from_page(v: Value) {
    let app = with_host(|h| h.app.clone()).flatten();
    match v["t"].as_str().unwrap_or("") {
        "call" if v["fn"].as_str().is_some_and(|f| f.starts_with("file.")) => post_to_page(&file_call(&v)),
        "call" if DEMO.with(|d| d.borrow().is_some()) => post_to_page(&demo_reply(&v)),
        "call" => send(json!({
            "t": "call",
            "id": v["id"],
            "app": app,
            "fn": v["fn"],
            "args": v.get("args").cloned().unwrap_or(json!([])),
        })),
        "exit" => send(json!({"t": "exit", "app": app})),
        "emit" if v["name"].as_str() == Some("frame-dirty") => {
            with_host(|h| {
                if h.capture_on_demand && !h.dirty {
                    h.dirty = true;
                    h.dirty_since = Instant::now();
                }
            });
        }
        "emit" => send(json!({"t": "emit", "app": app, "name": v["name"], "v": v["v"]})),
        "log" => log(format!("[{}] {}", app.unwrap_or_default(), v["m"].as_str().unwrap_or(""))),
        other => log(format!("unknown page message {other}")),
    }
}

const FILE_READ_MAX: u64 = 4 << 20;
const FILE_WRITE_MAX: usize = 64 << 10;

/// file.read(name), file.append(name, text), file.write(name, text): only the files the app's app.json
/// names, with the access it gives. Answered here; the game is not involved.
fn file_call(v: &Value) -> Value {
    let id = v["id"].clone();
    let reply = |ok: bool, val: Value| json!({"t": "reply", "id": id, "ok": ok, "v": val});
    let op = v["fn"].as_str().unwrap_or("").trim_start_matches("file.");
    let name = v["args"][0].as_str().unwrap_or("");
    let Some((paths, access)) = with_host(|h| h.files.get(name).cloned()).flatten() else {
        return reply(false, json!(format!("no file {name} in app.json")));
    };
    // The first candidate that exists, else the first whose folder exists.
    let found = paths.iter().find(|p| p.is_file()).or_else(|| paths.iter().find(|p| p.parent().is_some_and(Path::is_dir)));
    let Some(path) = found.cloned() else {
        return reply(false, json!(format!("{name}: its folder does not exist")));
    };
    match op {
        "read" => match std::fs::metadata(&path) {
            Err(_) => reply(true, Value::Null),
            Ok(m) if m.len() > FILE_READ_MAX => reply(false, json!(format!("{name} is too big"))),
            Ok(_) => match std::fs::read(&path) {
                Ok(bytes) => reply(true, json!(String::from_utf8_lossy(&bytes))),
                Err(_) => reply(true, Value::Null), // being replaced right now: like missing, ask again
            },
        },
        "append" | "write" => {
            let wanted = if op == "append" { apps::Access::Append } else { apps::Access::Write };
            if access != wanted {
                return reply(false, json!(format!("{name} is not open for {op}")));
            }
            let text = v["args"][1].as_str().unwrap_or("");
            if text.len() > FILE_WRITE_MAX {
                return reply(false, json!("too much text"));
            }
            let done = if op == "append" {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
            } else {
                write_atomic(path.parent().unwrap(), &path.file_name().unwrap().to_string_lossy(), text.as_bytes())
            };
            match done {
                Ok(()) => reply(true, json!(true)),
                Err(e) => reply(false, json!(e.to_string())),
            }
        }
        _ => reply(false, json!(format!("unknown call file.{op}"))),
    }
}

/// A sample answer to a built-in game call (--demo).
fn demo_reply(v: &Value) -> Value {
    let id = v["id"].clone();
    DEMO.with(|d| {
        let mut d = d.borrow_mut();
        let (wallet, bank) = d.as_mut().expect("demo mode");
        let money = |w: i64, b: i64| json!({"wallet": w, "bank": b});
        match v["fn"].as_str().unwrap_or("") {
            "money.get" => json!({"t": "reply", "id": id, "ok": true, "v": money(*wallet, *bank)}),
            "money.move" => {
                let amount = v["args"][0].as_i64().unwrap_or(0);
                let (from, to) = if amount > 0 { (&mut *wallet, &mut *bank) } else { (&mut *bank, &mut *wallet) };
                if *from < amount.abs() {
                    json!({"t": "reply", "id": id, "ok": false, "v": "not enough money"})
                } else {
                    *from -= amount.abs();
                    *to += amount.abs();
                    json!({"t": "reply", "id": id, "ok": true, "v": money(*wallet, *bank)})
                }
            }
            "clock" => json!({"t": "reply", "id": id, "ok": true, "v": {"hour": 20, "minute": 34}}),
            "phone.version" => json!({"t": "reply", "id": id, "ok": true, "v": env!("CARGO_PKG_VERSION")}),
            _ => json!({"t": "reply", "id": id, "ok": true, "v": null}),
        }
    })
}

fn start_capture() {
    let started = with_host(|h| {
        let view = h.view.as_ref()?;
        h.capturing = true;
        h.dirty = false;
        h.last_capture = Instant::now();
        Some(view.webview.clone())
    })
    .flatten();
    if let Some(webview) = started {
        if let Err(e) = capture::jpeg(&webview, Box::new(done_capture)) {
            log(format!("capture failed: {e}"));
            with_host(|h| { h.capturing = false; h.dirty = true; h.dirty_since = Instant::now(); });
        }
    }
}

fn done_capture(bytes: Option<Vec<u8>>) {
    let next = with_host(|h| {
        h.capturing = false;
        let Some(bytes) = bytes else {
            h.dirty = true;
            h.dirty_since = Instant::now();
            return None;
        };
        h.app.as_ref()?;
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let hash = hasher.finish();
        if hash == h.last_hash && h.render.is_none() {
            return None;
        }
        h.last_hash = hash;
        h.seq += 1;
        let name = format!("f{}.jpg", h.seq % FRAME_SLOTS);
        Some((h.frames.clone(), name, bytes, h.seq))
    })
    .flatten();
    let Some((dir, name, bytes, seq)) = next else { return };
    if let Err(e) = write_atomic(&dir, &name, &bytes) {
        log(format!("cannot write a frame: {e}"));
        return;
    }
    send(json!({"t": "frame", "path": format!("phone_kit/frames/{name}"), "seq": seq, "bytes": bytes.len()}));
    let finished = with_host(|h| {
        if let Some((want, got)) = &mut h.render {
            *got += 1;
            if *got >= *want {
                h.quit = true;
                return true;
            }
        }
        false
    })
    .unwrap_or(false);
    if finished {
        unsafe { PostQuitMessage(0) };
    }
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dir.join(name))
}
