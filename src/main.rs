//! rsb2d: read aloud app. On top the reading bar and the buttons for other apps; under it the pronunciation list, or the
//! text box, or the settings.
#![windows_subsystem = "windows"]

mod abbr;
mod answers;
mod british;
mod signs;
mod skip;
mod boxinput;
mod breaks;
mod buttons;
mod chunks;
mod clauses;
mod clipboard;
mod db;
mod dialog;
mod draw;
mod editor;
mod field;
mod floatbar;
mod g2p;
mod glide;
mod gpu;
mod hook;
mod install;
mod inview;
mod icons;
mod lexicon;
mod maker;
mod mouse;
mod names;
mod numbers;
mod nvim;
mod other;
mod pagemark;
mod panel;
mod phonemize;
mod pipe;
mod press;
// copied whole: rules of one book, not there yet, use the rest
#[allow(dead_code)]
mod pron;
mod pronbox;
mod pronfile;
mod proninput;
mod pronmerge;
mod pronpaste;
mod pronscan;
mod prons;
mod settings;
mod sound;
mod split;
mod stress;
mod strip;
mod tagger;
mod tell;
mod terminal;
mod textbox;
mod tip;
mod tokens;
mod views;
mod win;
mod winproc;
// copied whole: parts of `rsb` not there yet use the rest
#[allow(dead_code)]
mod voice;
mod voiceset;
mod words;
mod wordweb;
mod years;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

use draw::Gfx;
use panel::{Hit, Panel, View};
use pronbox::PronBox;
use settings::Settings;
use textbox::TextBox;
use voice::Voice;
use win::{client_px, in_points, outer_size, point_of, redraw, scale_of};
use winproc::wndproc;

/// Client size at the start and at the least, in points. Anything that does not fit is scrolled to.
const START: (f32, f32) = (660.0, 720.0);
const LEAST: (f32, f32) = (620.0, 460.0);
/// The timer of the caret blink.
const BLINK: usize = 1;

struct App {
    gfx: Gfx,
    panel: Panel,
    settings: Settings,
    voice: Voice,
    /// Says the word of a row of the pronunciation list.
    preview: Voice,
    pron: PronBox,
    text: TextBox,
    /// Where each paragraph of the text being read starts, in bytes.
    lines: Vec<usize>,
    /// The sentence being read, in bytes of the text.
    read_at: Option<(usize, usize)>,
    /// Where the pointer is over the window, in points.
    pointer: Option<(f32, f32)>,
    /// What the left button went down on.
    pressed: Option<Hit>,
    /// The text being read came from another app: the marks go on its page.
    other: bool,
    /// What of that app's text waits below its view.
    more: Option<inview::More>,
    /// The place in nvim while its text is read.
    nvim: Option<nvim::Place>,
    /// Point-to-read is on.
    hover: bool,
    /// The paragraph last read from a point.
    last_para: String,
    strip: Option<HWND>,
    strip_gfx: Gfx,
    bar: Option<HWND>,
    bar_gfx: Gfx,
    /// The button of the floating bar under the pointer.
    bar_hover: Option<usize>,
}

/// Work that sends messages back into `wndproc`: done outside the borrow of the app.
enum Action {
    None,
    ChooseFolder(std::path::PathBuf),
    /// The selection of the app used last: it gets the keys first.
    ReadSelection,
    /// The two file dialogs of the pronunciation list.
    Import,
    Export(String),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app; None while the app is not there yet or already borrowed.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// True = a window of ours is open already: it is brought to the front. The mutex lives until the program ends.
fn already_open() -> bool {
    // SAFETY: a constant name; `GetLastError` right after tells whether the mutex was there
    unsafe {
        if CreateMutexW(None, false, w!("rsb2d-window")).is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        // none yet = the first one is still starting: it shows itself
        if let Ok(first) = FindWindowW(w!("rsb2d"), PCWSTR::null()) {
            if IsIconic(first).as_bool() {
                let _ = ShowWindow(first, SW_RESTORE);
            }
            let _ = SetForegroundWindow(first);
        }
        true
    }
}

fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None)?;
        let class = w!("rsb2d");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // icon 1 of `assets/icon.res`; without it the window has the plain one
            hIcon: LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let settings = Settings::load();
        let mut panel = Panel::default();
        panel.missing = settings.missing();
        let app = App { gfx: Gfx::new()?, panel, settings, voice: Voice::default(), preview: Voice::default(), pron: PronBox::default(), text: TextBox::default(), lines: Vec::new(), read_at: None, pointer: None, pressed: None, other: false, more: None, nvim: None, hover: false, last_para: String::new(), strip: None, strip_gfx: Gfx::new()?, bar: None, bar_gfx: Gfx::new()?, bar_hover: None };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| a.show_view(View::Pron));
        // before our window takes the foreground
        other::watch_foreground();
        pipe::serve();
        install::remember();
        // no GDI surface under the composition picture
        let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, class, w!("rsb2d"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, None, None, Some(inst.into()), None)?;
        let dark = windows::core::BOOL(1);
        // an older Windows keeps its light title bar
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const windows::core::BOOL).cast(), 4);
        // the start size, never past the desktop's free area
        let mut area = RECT::default();
        let (mut w, mut h) = outer_size(hwnd, START);
        let (mut x, mut y) = (0, 0);
        let mut flags = SWP_NOZORDER | SWP_NOMOVE;
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() {
            w = w.min(area.right - area.left);
            h = h.min(area.bottom - area.top);
            x = area.left + (area.right - area.left - w) / 2;
            y = area.top + (area.bottom - area.top - h) / 2;
            flags = SWP_NOZORDER;
        }
        SetWindowPos(hwnd, None, x, y, w, h, flags)?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        with_app(|a| maker::preload(a.settings.chosen.clone().unwrap_or_else(|| db::Db::folder().join("tts"))));
        pagemark::start(hwnd);
        tell::start(hwnd);
        with_app(|a| tell::set(a.settings.speak));
        // without the strip the reading still works
        let caption = strip::create(hwnd).ok();
        with_app(|a| a.strip = caption);
        // without the bar the window's own buttons still work
        let bar = floatbar::create(hwnd).ok();
        with_app(|a| a.bar = bar);
        floatbar::sync();
        if !other::register(hwnd) {
            with_app(|a| a.panel.failed = Some("Ctrl+Alt+R or Ctrl+Alt+H is taken by another program.".to_owned()));
        }
        if !hook::install(hwnd) {
            with_app(|a| a.panel.failed = Some("Ctrl+Alt+click and the Click to read key cannot be watched.".to_owned()));
        } else {
            // `Click to read` is on at every start
            hook::arm(true);
            floatbar::sync();
        }
        let blink = GetCaretBlinkTime();
        // 0 = the system call failed, the maximum = blinking is switched off
        if blink != 0 && blink != u32::MAX {
            SetTimer(Some(hwnd), BLINK, blink, None);
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        end_now();
    }
    Ok(())
}

/// Ends the process without unloading its DLLs: ONNX Runtime can hang there, and the closed app then stays, its model
/// still in memory. All that is to be kept has been saved by now.
fn end_now() {
    // SAFETY: the handle for this process needs no closing; nothing runs after the call
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

/// A panic ends the window without a word (`windows_subsystem`): it is noted in `crash.txt` in the data folder, and one that
/// ends the program (the window's thread, the hooks' thread) is also shown. Panics of other threads are caught where they run, or end only their own work.
fn note_panics() {
    std::panic::set_hook(Box::new(|info| {
        static SHOWN: AtomicBool = AtomicBool::new(false);
        let file = db::Db::folder().join("crash.txt");
        // old notes go before the file grows large
        let old = std::fs::read_to_string(&file).ok().filter(|t| t.len() < 100_000).unwrap_or_default();
        // no data folder = no note
        let _ = std::fs::create_dir_all(db::Db::folder());
        let _ = std::fs::write(&file, format!("{old}v{} {info}\n", env!("CARGO_PKG_VERSION")));
        if matches!(std::thread::current().name(), Some("main" | "hooks")) && !SHOWN.swap(true, Ordering::Relaxed) {
            let text: Vec<u16> = format!("rsb2d has stopped.\n\nDetails: {}", file.display()).encode_utf16().chain(Some(0)).collect();
            // SAFETY: a terminated string that outlives the call
            unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("rsb2d"), MB_ICONERROR) };
        }
    }));
}

fn main() {
    note_panics();
    // started again as administrator by `install::ask`: no window
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next().and_then(|a| a.into_string().ok()).filter(|a| a == install::INSTALL || a == install::REMOVE) {
        let folder = std::path::PathBuf::from(args.next().unwrap_or_default());
        std::process::exit(i32::from(!install::elevated(&arg, &folder)));
    }
    // started by the Windows voice DLL: the sound for other programs only, no window
    if std::env::args().any(|a| a == "--voice") {
        pipe::alone();
        end_now();
        return;
    }
    if already_open() {
        return;
    }
    if let Err(e) = run() {
        let text: Vec<u16> = format!("The window cannot be opened.\n\n{e}").encode_utf16().chain(Some(0)).collect();
        unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("rsb2d"), MB_ICONERROR) };
    }
}
