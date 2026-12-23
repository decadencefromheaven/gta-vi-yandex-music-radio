//! Bitmap player for the bundled Yandex Music app. Rendering directly avoids the
//! one-second compositor throttling of an offscreen WebView2 window.
use crate::{apps::Access, capture, write_atomic};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;

const WIDTH: i32 = 460;
const HEIGHT: i32 = 804;
const ARGB: i32 = 0x26200a;
const JPEG: GUID = GUID::from_u128(0x557cf401_1a04_11d3_9a73_0000f81ef32e);
const WHITE: u32 = 0xfff7f5f0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Display {
    online: bool,
    available: bool,
    tuned: bool,
    playing: bool,
    title: String,
    artist: String,
    position: i64,
    duration: i64,
    activation: String,
    control: String,
    want_play: bool,
    cover: String,
}

struct Pending {
    id: String,
    name: &'static str,
    session: String,
    since: Instant,
}

impl Display {
    fn play_intent(&self) -> bool {
        self.playing
            || self.want_play && matches!(self.control.as_str(), "switching" | "playing_pending")
    }
}

pub struct Player {
    token: usize,
    state_path: PathBuf,
    cover_path: PathBuf,
    command_path: PathBuf,
    icon_path: PathBuf,
    state: Value,
    display: Display,
    pending: Option<Pending>,
    focus: usize,
    pixels: Vec<u8>,
    cover_id: String,
    palette: Palette,
    last_poll: Instant,
    dirty: bool,
    serial: u32,
    russian: bool,
}

impl Player {
    pub fn new(files: &HashMap<String, (Vec<PathBuf>, Access)>, icon: PathBuf) -> Option<Self> {
        let path = |name, expected| {
            let (paths, access) = files.get(name)?;
            if *access != expected {
                return None;
            }
            paths
                .iter()
                .find(|p| p.is_file())
                .or_else(|| paths.iter().find(|p| p.parent().is_some_and(Path::is_dir)))
                .cloned()
        };
        let (state_path, cover_path, command_path) = (
            path("state", Access::Read)?,
            path("cover", Access::Read)?,
            path("command", Access::Write)?,
        );
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        if unsafe { GdiplusStartup(&mut token, &input, null_mut()) } != Ok {
            return None;
        }
        Some(Self {
            token,
            state_path,
            cover_path,
            command_path,
            icon_path: icon,
            state: Value::Null,
            display: Display::default(),
            pending: None,
            focus: 1,
            pixels: Vec::new(),
            cover_id: String::new(),
            palette: Palette::default(),
            last_poll: Instant::now() - Duration::from_secs(1),
            dirty: true,
            serial: 0,
            russian: unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x19,
        })
    }

    pub fn press(&mut self, button: &str) -> bool {
        match button {
            "b" => return false,
            "left" if self.display.tuned => self.focus = self.focus.saturating_sub(1),
            "right" if self.display.tuned => self.focus = (self.focus + 1).min(2),
            "a" if self.display.available
                && self.pending.is_none()
                && !matches!(self.display.activation.as_str(), "pending" | "sent") =>
            {
                let name = match self.focus {
                    0 if self.display.tuned => "previous",
                    2 if self.display.tuned => "next",
                    1 if self.display.tuned && self.display.play_intent() => "pause",
                    _ => "play",
                };
                self.serial += 1;
                let id = format!("{}-{}", now(), self.serial);
                let session = self.state["session"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let command = json!({"session":session,"id":id,"command":name});
                if write_atomic(
                    self.command_path.parent().unwrap(),
                    &self.command_path.file_name().unwrap().to_string_lossy(),
                    command.to_string().as_bytes(),
                )
                .is_ok()
                {
                    self.pending = Some(Pending {
                        id,
                        name,
                        session,
                        since: Instant::now(),
                    });
                    self.last_poll = Instant::now() - Duration::from_secs(1);
                }
            }
            _ => return true,
        }
        self.dirty = true;
        true
    }

    pub fn tick(&mut self) -> Option<Vec<u8>> {
        if self.last_poll.elapsed()
            >= Duration::from_millis(if self.pending.is_some() { 50 } else { 100 })
        {
            self.last_poll = Instant::now();
            if let Some(state) = read_json(&self.state_path, 8192) {
                self.state = state;
            }
            let s = &self.state;
            let online = s["updated"]
                .as_u64()
                .is_some_and(|updated| now().saturating_sub(updated) < 3500);
            let available = online && s["available"].as_bool().unwrap_or(false);
            let tuned = available && s["tuned"].as_bool().unwrap_or(false);
            let read = |key: &str| s[key].as_str().unwrap_or_default().to_owned();
            let number = |key: &str| {
                if available {
                    s[key].as_i64().unwrap_or(-1) / 1000
                } else {
                    -1
                }
            };
            let next = Display {
                online,
                available,
                tuned,
                playing: tuned && s["playing"].as_bool().unwrap_or(false),
                title: if available {
                    read("title")
                } else {
                    String::new()
                },
                artist: if available {
                    read("artist")
                } else {
                    String::new()
                },
                position: if s["position_ms"].as_i64().unwrap_or(-1) < 0 {
                    -1
                } else {
                    number("position_ms")
                },
                duration: if s["duration_ms"].as_i64().unwrap_or(-1) < 0 {
                    -1
                } else {
                    number("duration_ms")
                },
                activation: read("activation"),
                control: read("control"),
                want_play: s["want_play"]
                    .as_bool()
                    .unwrap_or(tuned && s["playing"].as_bool().unwrap_or(false)),
                cover: if available {
                    read("cover_id")
                } else {
                    String::new()
                },
            };
            if self.pending.as_ref().is_some_and(|p| {
                s["ack"].as_str() == Some(p.id.as_str())
                    || s["session"].as_str() != Some(p.session.as_str())
                    || p.since.elapsed() > Duration::from_secs(6)
            }) {
                self.pending = None;
                self.dirty = true;
            }
            if next != self.display {
                self.display = next;
                self.dirty = true;
            }
            if !self.display.tuned && self.focus != 1 {
                self.focus = 1;
                self.dirty = true;
            }
            if self.display.cover != self.cover_id {
                if self.display.cover.is_empty() {
                    self.cover_id.clear();
                    self.pixels.clear();
                    self.palette = Palette::default();
                    self.dirty = true;
                } else if let Some(cover) = read_json(&self.cover_path, 600_000) {
                    if cover["id"].as_str() == Some(&self.display.cover) {
                        if let Some(mut pixels) = cover["rgba"].as_str().and_then(decode_hex) {
                            self.palette = Palette::from_cover(&pixels);
                            for p in pixels.chunks_exact_mut(4) {
                                p.swap(0, 2);
                            }
                            self.pixels = pixels;
                            self.cover_id.clone_from(&self.display.cover);
                            self.dirty = true;
                        }
                    }
                }
            }
        }
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        self.draw()
    }

    fn notice(&self) -> (&str, bool) {
        let x = &self.display;
        let lang = |ru, en| if self.russian { ru } else { en };
        if !x.online {
            return (lang("Радиомод недоступен", "Radio mod unavailable"), false);
        }
        if !x.available {
            return (
                lang(
                    "Запустите Яндекс Музыку на ПК",
                    "Open Yandex Music on your PC",
                ),
                false,
            );
        }
        if let Some(p) = &self.pending {
            return (
                match p.name {
                    "play" => lang("Включаем музыку…", "Tuning in…"),
                    "pause" => lang("Ставим на паузу…", "Pausing…"),
                    _ => lang("Переключаем трек…", "Changing track…"),
                },
                false,
            );
        }
        match x.activation.as_str() {
            "pending" | "sent" => (lang("Включаем музыку…", "Tuning in…"), false),
            "no_receiver" => (
                lang(
                    "Сядьте в машину или наденьте наушники",
                    "Enter a car or equip earbuds",
                ),
                true,
            ),
            "receiver_unknown" => (
                lang(
                    "Не удалось проверить экипировку",
                    "Could not check the equipment",
                ),
                true,
            ),
            "timeout" => (
                lang(
                    "Радио не ответило. Попробуйте снова",
                    "Radio did not respond. Try again",
                ),
                true,
            ),
            "unsupported" => (
                lang("Прямое включение недоступно", "Direct tuning unavailable"),
                true,
            ),
            _ if x.control == "switching" => (lang("Переключаем трек…", "Changing track…"), false),
            _ if x.control == "playing_pending" => (
                lang("Запускаем воспроизведение…", "Starting playback…"),
                false,
            ),
            _ if x.control == "pausing" => (lang("Ставим на паузу…", "Pausing…"), false),
            _ if x.control == "unresponsive" => (
                lang(
                    "Яндекс Музыка не ответила. Повторите",
                    "Yandex Music did not respond. Retry",
                ),
                true,
            ),
            _ if x.playing => (
                lang("Воспроизведение через игру", "Playing through the game"),
                false,
            ),
            _ if x.tuned => (lang("На паузе", "Paused"), false),
            _ => (
                lang("Нажмите ▶ для включения музыки", "Press ▶ to play music"),
                false,
            ),
        }
    }

    fn draw(&self) -> Option<Vec<u8>> {
        unsafe {
            let c = Canvas::new()?;
            let p = self.palette;
            c.background(p.top, p.bottom);
            c.file_image(&self.icon_path, 31, 31, 39, 39);
            c.text("Yandex Music", 80, 36, 350, 42, 23., true, WHITE, false);
            c.rect(59, 101, 342, 342, p.bottom);
            if self.pixels.is_empty() {
                c.file_image(&self.icon_path, 59, 101, 342, 342);
            } else {
                c.cover(&self.pixels, 59, 101, 342, 342);
            }
            let title = if self.display.title.is_empty() {
                "Yandex Music"
            } else {
                &self.display.title
            };
            let artist = if self.display.artist.is_empty() {
                "—"
            } else {
                &self.display.artist
            };
            c.text(title, 30, 474, 400, 44, 33., true, WHITE, false);
            c.text(artist, 30, 518, 400, 32, 21., false, p.muted, false);
            c.rect(30, 563, 400, 7, mix(p.bottom, WHITE, 0.22));
            if self.display.duration > 0 && self.display.position >= 0 {
                let width = (400.
                    * (self.display.position as f64 / self.display.duration as f64).clamp(0., 1.))
                    as i32;
                c.rect(30, 563, width, 7, p.accent);
            }
            c.text(
                &time(self.display.position),
                30,
                581,
                180,
                30,
                17.,
                false,
                p.muted,
                false,
            );
            c.text(
                &time(self.display.duration),
                340,
                581,
                90,
                30,
                17.,
                false,
                p.muted,
                true,
            );
            let playing = match self.pending.as_ref().map(|p| p.name) {
                Some("pause") => false,
                Some("play") if self.display.tuned => true,
                _ => self.display.play_intent(),
            };
            for (index, center, size) in [(0, 118, 76), (1, 230, 92), (2, 342, 76)] {
                let enabled =
                    index == 1 && self.display.available || index != 1 && self.display.tuned;
                let button = if index == 1 {
                    p.accent
                } else {
                    mix(p.bottom, WHITE, 0.09)
                };
                let color = if enabled {
                    button
                } else {
                    mix(button, p.bottom, 0.65)
                };
                let x = center - size / 2;
                let y = 670 - size / 2;
                c.ellipse(x, y, size, size, color);
                if self.focus == index {
                    c.ring(x - 7, y - 7, size + 14, size + 14, WHITE, 3.);
                }
                let ink = if index == 1 {
                    0xff171411
                } else {
                    if enabled {
                        WHITE
                    } else {
                        p.muted
                    }
                };
                if index == 1 && playing {
                    c.rect(center - 11, 658, 8, 24, ink);
                    c.rect(center + 3, 658, 8, 24, ink);
                } else if index == 0 {
                    c.rect(center - 13, 658, 5, 24, ink);
                    c.triangle(
                        [(center + 13, 657), (center + 13, 683), (center - 6, 670)],
                        ink,
                    );
                } else if index == 2 {
                    c.rect(center + 8, 658, 5, 24, ink);
                    c.triangle(
                        [(center - 13, 657), (center - 13, 683), (center + 6, 670)],
                        ink,
                    );
                } else {
                    c.triangle(
                        [(center - 9, 655), (center - 9, 685), (center + 15, 670)],
                        ink,
                    );
                }
            }
            let (notice, error) = self.notice();
            c.center_text(
                notice,
                20,
                740,
                420,
                48,
                if notice.chars().count() > 36 {
                    16.
                } else {
                    18.
                },
                if error { 0xffffb5a9 } else { p.muted },
            );
            c.jpeg()
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            GdiplusShutdown(self.token);
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn time(seconds: i64) -> String {
    if seconds < 0 {
        "—:—".into()
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}
fn read_json(path: &Path, max: u64) -> Option<Value> {
    if std::fs::metadata(path).ok()?.len() > max {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() != 256 * 256 * 8 {
        return None;
    }
    let nibble = |b| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks_exact(2)
        .map(|p| Some(nibble(p[0])? * 16 + nibble(p[1])?))
        .collect()
}

fn rgb(r: u32, g: u32, b: u32) -> u32 {
    0xff000000 | r << 16 | g << 8 | b
}
fn mix(a: u32, b: u32, t: f64) -> u32 {
    let channel = |shift: u32| {
        (((a >> shift) & 255) as f64 * (1. - t) + ((b >> shift) & 255) as f64 * t).round() as u32
    };
    rgb(channel(16), channel(8), channel(0))
}
#[derive(Clone, Copy)]
struct Palette {
    accent: u32,
    top: u32,
    bottom: u32,
    muted: u32,
}
impl Default for Palette {
    fn default() -> Self {
        Self {
            accent: 0xffffc324,
            top: 0xff302615,
            bottom: 0xff141313,
            muted: 0xffc0b9b3,
        }
    }
}
impl Palette {
    fn from_cover(pixels: &[u8]) -> Self {
        let mut bins = [(0f64, 0f64, 0f64, 0f64); 24];
        for y in (2..256).step_by(6) {
            for x in (2..256).step_by(6) {
                let i = (y * 256 + x) * 4;
                if pixels[i + 3] < 128 {
                    continue;
                }
                let (r, g, b) = (pixels[i] as f64, pixels[i + 1] as f64, pixels[i + 2] as f64);
                let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
                let d = hi - lo;
                if d < 12. || hi < 25. || lo > 235. {
                    continue;
                }
                let hue = 60.
                    * if hi == r {
                        (g - b) / d
                    } else if hi == g {
                        (b - r) / d + 2.
                    } else {
                        (r - g) / d + 4.
                    };
                let weight = d / 255.;
                let bin = &mut bins[(hue.rem_euclid(360.) / 15.) as usize];
                bin.0 += weight;
                bin.1 += r * weight;
                bin.2 += g * weight;
                bin.3 += b * weight;
            }
        }
        let best = bins.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let base = if best.0 > 1. {
            rgb(
                (best.1 / best.0) as u32,
                (best.2 / best.0) as u32,
                (best.3 / best.0) as u32,
            )
        } else {
            0xff888888
        };
        Self {
            accent: mix(base, WHITE, 0.52),
            top: mix(base, 0xff121212, 0.70),
            bottom: mix(base, 0xff111111, 0.93),
            muted: mix(base, WHITE, 0.75),
        }
    }
}

struct Canvas {
    image: *mut GpBitmap,
    graphics: *mut GpGraphics,
    font: *mut GpFontFamily,
}
impl Canvas {
    unsafe fn new() -> Option<Self> {
        let mut c = Self {
            image: null_mut(),
            graphics: null_mut(),
            font: null_mut(),
        };
        if GdipCreateBitmapFromScan0(WIDTH, HEIGHT, 0, ARGB, None, &mut c.image) != Ok
            || GdipGetImageGraphicsContext(c.image.cast(), &mut c.graphics) != Ok
            || GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), &mut c.font) != Ok
        {
            return None;
        }
        GdipSetSmoothingMode(c.graphics, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(c.graphics, TextRenderingHintAntiAliasGridFit);
        GdipSetInterpolationMode(c.graphics, InterpolationModeHighQualityBicubic);
        Some(c)
    }
    unsafe fn solid(&self, color: u32, draw: impl FnOnce(*mut GpBrush)) {
        let mut b = null_mut();
        if GdipCreateSolidFill(color, &mut b) == Ok {
            draw(b.cast());
            GdipDeleteBrush(b.cast());
        }
    }
    unsafe fn background(&self, top: u32, bottom: u32) {
        let mut b = null_mut();
        let area = Rect {
            X: 0,
            Y: 0,
            Width: WIDTH,
            Height: HEIGHT,
        };
        GdipGraphicsClear(self.graphics, bottom);
        if GdipCreateLineBrushFromRectI(
            &area,
            top,
            bottom,
            LinearGradientModeVertical,
            WrapModeTileFlipXY,
            &mut b,
        ) == Ok
        {
            GdipFillRectangleI(self.graphics, b.cast(), 0, 0, WIDTH, HEIGHT);
            GdipDeleteBrush(b.cast());
        }
    }
    unsafe fn rect(&self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w > 0 {
            self.solid(color, |b| {
                GdipFillRectangleI(self.graphics, b, x, y, w, h);
            });
        }
    }
    unsafe fn ellipse(&self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        self.solid(color, |b| {
            GdipFillEllipseI(self.graphics, b, x, y, w, h);
        });
    }
    unsafe fn ring(&self, x: i32, y: i32, w: i32, h: i32, color: u32, width: f32) {
        let mut p = null_mut();
        if GdipCreatePen1(color, width, UnitPixel, &mut p) == Ok {
            GdipDrawEllipseI(self.graphics, p, x, y, w, h);
            GdipDeletePen(p);
        }
    }
    unsafe fn triangle(&self, points: [(i32, i32); 3], color: u32) {
        let p = points.map(|(x, y)| Point { X: x, Y: y });
        self.solid(color, |b| {
            GdipFillPolygonI(self.graphics, b, p.as_ptr(), 3, FillModeAlternate);
        });
    }
    unsafe fn text(
        &self,
        value: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: f32,
        bold: bool,
        color: u32,
        right: bool,
    ) {
        self.text_aligned(
            value,
            x,
            y,
            w,
            h,
            size,
            bold,
            color,
            if right {
                StringAlignmentFar
            } else {
                StringAlignmentNear
            },
        );
    }
    unsafe fn center_text(
        &self,
        value: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: f32,
        color: u32,
    ) {
        self.text_aligned(value, x, y, w, h, size, false, color, StringAlignmentCenter);
    }
    unsafe fn text_aligned(
        &self,
        value: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: f32,
        bold: bool,
        color: u32,
        align: StringAlignment,
    ) {
        let mut font = null_mut();
        let mut format = null_mut();
        if GdipCreateFont(
            self.font,
            size,
            if bold {
                FontStyleBold.0
            } else {
                FontStyleRegular.0
            },
            UnitPixel,
            &mut font,
        ) != Ok
        {
            return;
        }
        if GdipCreateStringFormat(StringFormatFlagsNoWrap.0, 0, &mut format) == Ok {
            GdipSetStringFormatAlign(format, align);
            GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
            let text: Vec<u16> = value.encode_utf16().collect();
            let area = RectF {
                X: x as f32,
                Y: y as f32,
                Width: w as f32,
                Height: h as f32,
            };
            self.solid(color, |brush| {
                GdipDrawString(
                    self.graphics,
                    PCWSTR(text.as_ptr()),
                    text.len() as i32,
                    font,
                    &area,
                    format,
                    brush,
                );
            });
            GdipDeleteStringFormat(format);
        }
        GdipDeleteFont(font);
    }
    unsafe fn file_image(&self, path: &Path, x: i32, y: i32, w: i32, h: i32) {
        let path: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut im = null_mut();
        if GdipLoadImageFromFile(PCWSTR(path.as_ptr()), &mut im) == Ok {
            GdipDrawImageRectI(self.graphics, im, x, y, w, h);
            GdipDisposeImage(im);
        }
    }
    unsafe fn cover(&self, pixels: &[u8], x: i32, y: i32, w: i32, h: i32) {
        let mut im = null_mut();
        if GdipCreateBitmapFromScan0(256, 256, 1024, ARGB, Some(pixels.as_ptr()), &mut im) == Ok {
            GdipDrawImageRectI(self.graphics, im.cast(), x, y, w, h);
            GdipDisposeImage(im.cast());
        }
    }
    unsafe fn jpeg(&self) -> Option<Vec<u8>> {
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
        if GdipSaveImageToStream(self.image.cast(), &stream, &JPEG, null()) != Ok {
            return None;
        }
        capture::read_all(&stream)
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_null() {
                GdipDeleteFontFamily(self.font);
            }
            if !self.graphics.is_null() {
                GdipDeleteGraphics(self.graphics);
            }
            if !self.image.is_null() {
                GdipDisposeImage(self.image.cast());
            }
        }
    }
}
