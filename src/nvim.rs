//! nvim in a terminal: the screen text there has line numbers and the status bar in it, so the words are asked of
//! nvim itself, over its pipe: the buffer's lines from the cursor on. The cursor is moved along while they are read,
//! and nvim is asked to underline the word being said.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetClassNameW, WindowFromPoint, GA_ROOT};

use crate::editor::tidy;
use crate::terminal;

/// The largest text or list taken from an answer.
const LIMIT: usize = 4_000_000;

/// The lines on screen, and the buffer from the word at the cursor to its end.
const LOOK: &str = r#"
local buf = vim.api.nvim_get_current_buf()
local seen = table.concat(vim.api.nvim_buf_get_lines(buf, vim.fn.line('w0') - 1, vim.fn.line('w$'), false), '\n')
local cur = vim.api.nvim_win_get_cursor(0)
local row, col = cur[1], cur[2]
local lines, size, skipped = {}, 0, 0
for i = row, vim.api.nvim_buf_line_count(buf) do
  -- a stray line end inside a line would break the count of lines; control bytes become spaces, so that the
  -- columns stay nvim's own (U+0080 to U+009F are two bytes)
  local l = vim.api.nvim_buf_get_lines(buf, i - 1, i, false)[1]:gsub('[%z\1-\31\127]', ' '):gsub('\194[\128-\159]', '  ')
  if i == row then
    local s = math.max(math.min(col + 1, #l), 1)
    while s > 1 and not l:sub(s - 1, s - 1):match('%s') do s = s - 1 end
    l, skipped = l:sub(s), s - 1
  end
  size = size + #l + 1
  if size > 900000 then break end
  lines[#lines + 1] = l
end
return { buf, row, seen, table.concat(lines, '\n'), skipped }
"#;

/// Puts the cursor on the line being read, if the same buffer is still in front and nothing is being typed.
const MOVE: &str = r#"
local buf, row = ...
if vim.api.nvim_get_current_buf() == buf and vim.api.nvim_get_mode().mode == 'n' and row <= vim.api.nvim_buf_line_count(buf) then
  vim.api.nvim_win_set_cursor(0, { row, 0 })
end
"#;

/// Underlines the bytes `from..to` of a line, taking the last underline away; an empty stretch only takes it away.
const MARK: &str = r#"
local buf, row, from, to = ...
if not vim.api.nvim_buf_is_valid(buf) then return end
local ns = vim.api.nvim_create_namespace('rsb2d')
vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
if to <= from then return end
vim.api.nvim_set_hl(0, 'Rsb2dWord', { underline = true, sp = '#ff8c00' })
-- the text may have been changed meanwhile: a place past a line's end is an error
pcall(vim.api.nvim_buf_set_extmark, buf, ns, row - 1, from, { end_col = to, hl_group = 'Rsb2dWord', priority = 10000 })
"#;

/// A MessagePack value, as far as nvim's answers need.
enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
}

enum Arg<'a> {
    Int(i64),
    Str(&'a str),
    List(&'a [Arg<'a>]),
}

fn put(out: &mut Vec<u8>, arg: &Arg) {
    match arg {
        Arg::Int(n) => {
            out.push(0xd3);
            out.extend(n.to_be_bytes());
        }
        Arg::Str(s) => {
            out.push(0xdb);
            out.extend((s.len() as u32).to_be_bytes());
            out.extend(s.as_bytes());
        }
        Arg::List(items) => {
            out.push(0xdd);
            out.extend((items.len() as u32).to_be_bytes());
            for item in *items {
                put(out, item);
            }
        }
    }
}

/// `n` bytes as one big-endian number.
fn number(from: &mut impl Read, n: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    from.read_exact(&mut b[8 - n..]).ok()?;
    Some(u64::from_be_bytes(b))
}

fn bytes(from: &mut impl Read, n: u64) -> Option<Vec<u8>> {
    let n = usize::try_from(n).ok().filter(|&n| n <= LIMIT)?;
    let mut b = vec![0; n];
    from.read_exact(&mut b).ok()?;
    Some(b)
}

fn text(from: &mut impl Read, n: u64) -> Option<Value> {
    bytes(from, n).map(|b| Value::Str(String::from_utf8_lossy(&b).into_owned()))
}

fn list<R: Read>(from: &mut R, n: u64, depth: u8) -> Option<Value> {
    if n > LIMIT as u64 {
        return None;
    }
    let mut items = Vec::new();
    for _ in 0..n {
        items.push(get(from, depth)?);
    }
    Some(Value::List(items))
}

fn map<R: Read>(from: &mut R, n: u64, depth: u8) -> Option<Value> {
    if n > LIMIT as u64 {
        return None;
    }
    let mut pairs = Vec::new();
    for _ in 0..n {
        pairs.push((get(from, depth)?, get(from, depth)?));
    }
    Some(Value::Map(pairs))
}

fn get<R: Read>(from: &mut R, depth: u8) -> Option<Value> {
    let depth = depth.checked_sub(1)?;
    let head = number(from, 1)? as u8;
    match head {
        0x00..=0x7f => Some(Value::Int(i64::from(head))),
        0xe0..=0xff => Some(Value::Int(i64::from(head as i8))),
        0x80..=0x8f => map(from, u64::from(head & 0x0f), depth),
        0x90..=0x9f => list(from, u64::from(head & 0x0f), depth),
        0xa0..=0xbf => text(from, u64::from(head & 0x1f)),
        0xc0 => Some(Value::Nil),
        0xc2 | 0xc3 => Some(Value::Bool(head == 0xc3)),
        0xc4..=0xc6 => {
            let n = number(from, 1 << (head - 0xc4))?;
            text(from, n)
        }
        0xca => number(from, 4).map(|_| Value::Nil),
        0xcb => number(from, 8).map(|_| Value::Nil),
        0xcc..=0xcf => number(from, 1 << (head - 0xcc)).map(|n| Value::Int(n as i64)),
        0xd0..=0xd3 => {
            let size = 1usize << (head - 0xd0);
            let shift = 64 - 8 * size as u32;
            number(from, size).map(|n| Value::Int(((n << shift) as i64) >> shift))
        }
        // handles (buffer, window): a type byte, then the data
        0xd4..=0xd8 => bytes(from, 1 + (1 << (head - 0xd4))).map(|_| Value::Nil),
        0xc7..=0xc9 => {
            let n = number(from, 1 << (head - 0xc7))?;
            bytes(from, n + 1).map(|_| Value::Nil)
        }
        0xd9..=0xdb => {
            let n = number(from, 1 << (head - 0xd9))?;
            text(from, n)
        }
        0xdc | 0xdd => {
            let n = number(from, if head == 0xdc { 2 } else { 4 })?;
            list(from, n, depth)
        }
        0xde | 0xdf => {
            let n = number(from, if head == 0xde { 2 } else { 4 })?;
            map(from, n, depth)
        }
        _ => None,
    }
}

/// One request and its answer. None: the pipe failed or nvim told an error.
fn call(pipe: &mut File, id: i64, method: &str, params: &[Arg]) -> Option<Value> {
    let mut out = Vec::new();
    put(&mut out, &Arg::List(&[Arg::Int(0), Arg::Int(id), Arg::Str(method), Arg::List(params)]));
    pipe.write_all(&out).ok()?;
    let mut from = std::io::BufReader::new(pipe);
    // notices may come before the answer
    for _ in 0..64 {
        let Value::List(answer) = get(&mut from, 16)? else { return None };
        let mut answer = answer.into_iter();
        if matches!((answer.next(), answer.next()), (Some(Value::Int(1)), Some(Value::Int(n))) if n == id) {
            return matches!(answer.next(), Some(Value::Nil)).then(|| answer.next()).flatten();
        }
    }
    None
}

/// The pipe, if that nvim can answer now: one that waits at a prompt would keep us waiting too.
fn open(name: &str) -> Option<File> {
    let mut pipe = OpenOptions::new().read(true).write(true).open(name).ok()?;
    let Value::Map(mode) = call(&mut pipe, 1, "nvim_get_mode", &[])? else { return None };
    let waits = mode.iter().any(|(key, value)| matches!((key, value), (Value::Str(k), Value::Bool(true)) if k == "blocking"));
    (!waits).then_some(pipe)
}

/// The pipes of the nvims that run, by their default names (`nvim.<pid>.<n>`).
fn pipes() -> Vec<String> {
    let Ok(all) = std::fs::read_dir(r"\\.\pipe\") else { return Vec::new() };
    all.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("nvim.")).map(|n| format!(r"\\.\pipe\{n}")).collect()
}

struct Look {
    pipe: String,
    buf: i64,
    row: i64,
    seen: String,
    text: String,
    /// The bytes of the cursor's line left out before `text`.
    skipped: i64,
}

fn look(name: String) -> Option<Look> {
    let mut pipe = open(&name)?;
    let Value::List(all) = call(&mut pipe, 2, "nvim_exec_lua", &[Arg::Str(LOOK), Arg::List(&[])])? else { return None };
    let mut all = all.into_iter();
    match (all.next()?, all.next()?, all.next()?, all.next()?, all.next()?) {
        (Value::Int(buf), Value::Int(row), Value::Str(seen), Value::Str(text), Value::Int(skipped)) => Some(Look { pipe: name, buf, row, seen, text, skipped }),
        _ => None,
    }
}

/// The nvims being asked, and since when: one that has not answered in `ANSWER` is not asked again.
static ASKING: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
/// The longest the nvims are waited for.
const ANSWER: Duration = Duration::from_secs(2);

fn asking() -> std::sync::MutexGuard<'static, Vec<(String, Instant)>> {
    ASKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the nvims that answer in time show. Each is asked on its own thread: a frozen one never answers.
fn looks() -> Vec<Look> {
    let (told, heard) = mpsc::channel();
    for name in pipes() {
        if asking().iter().any(|(n, since)| *n == name && since.elapsed() >= ANSWER) {
            continue;
        }
        asking().push((name.clone(), Instant::now()));
        let told = told.clone();
        std::thread::spawn(move || {
            let found = look(name.clone());
            asking().retain(|(n, _)| *n != name);
            // nobody may wait any more
            let _ = told.send(found);
        });
    }
    drop(told);
    let end = Instant::now() + ANSWER;
    std::iter::from_fn(|| heard.recv_timeout(end.saturating_duration_since(Instant::now())).ok()).flatten().collect()
}

fn bare(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// How many of the lines nvim shows are on the terminal's screen; 0 when fewer than a third are (some other tab).
fn score(seen: &str, screen: &str) -> usize {
    // the start of a line: a long one is wrapped on screen
    let lines: Vec<String> = seen.lines().map(|l| bare(l).chars().take(24).collect::<String>()).filter(|l| l.chars().count() >= 4).collect();
    let found = lines.iter().filter(|l| screen.contains(l.as_str())).count();
    if found * 3 >= lines.len() {
        found
    } else {
        0
    }
}

/// The text a terminal at `at` shows. None: no terminal there.
fn screen(at: POINT) -> Option<String> {
    let window: HWND = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
    if !terminal::is(window, &String::from_utf16_lossy(&class[..n])) {
        return None;
    }
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let walker = uia.ControlViewWalker().ok()?;
        let mut element = uia.ElementFromPoint(at).ok()?;
        for _ in 0..64 {
            if let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
                let shown = pattern.GetVisibleRanges().ok()?;
                let mut text = String::new();
                for i in 0..shown.Length().ok()? {
                    text.push_str(&shown.GetElement(i).ok()?.GetText(-1).ok()?.to_string());
                }
                return Some(text);
            }
            element = walker.GetParentElement(&element).ok()?;
        }
        None
    }
}

/// A line of the buffer, and the bytes of it to underline (`0, 0`: none).
type Step = (i64, i64, i64);

/// Where the reading is in nvim. Dropped = the underline goes and the cursor is left alone.
pub struct Place {
    steps: Sender<Step>,
    /// The first line of the text, and the bytes of it left out before the text.
    row: i64,
    skipped: i64,
    /// What was asked last.
    last: Step,
}

impl Place {
    /// The text from byte `from` is being read; `to` is the end of the word there, when one is to be underlined.
    pub fn follow(&mut self, text: &str, from: usize, to: Option<usize>) {
        let Some(before) = text.get(..from) else { return };
        let down = before.matches('\n').count();
        let start = before.rfind('\n').map_or(0, |n| n + 1);
        let skipped = if down == 0 { self.skipped } else { 0 };
        let column = |at: usize| at.saturating_sub(start) as i64 + skipped;
        let (a, b) = to.map_or((0, 0), |to| (column(from), column(to)));
        let step = (self.row + down as i64, a, b);
        if step != self.last {
            self.last = step;
            // without its thread the cursor stays; the reading goes on
            let _ = self.steps.send(step);
        }
    }
}

/// For a click at `at` on a terminal that shows nvim: the text from the cursor on, and the place to follow it.
pub fn at(at: POINT) -> Option<(String, Place)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let shown = screen(at).map(|s| bare(&s));
    unsafe { CoUninitialize() };
    let shown = shown?;
    // the click has gone to nvim too: it takes a moment to have moved its cursor there
    std::thread::sleep(Duration::from_millis(200));
    let (_, found) = looks().into_iter().map(|l| (score(&l.seen, &shown), l)).filter(|(n, _)| *n > 0).max_by_key(|(n, _)| *n)?;
    let text = tidy(&found.text);
    if text.trim().is_empty() {
        return None;
    }
    let (steps, asked) = mpsc::channel::<Step>();
    let (name, buf, row) = (found.pipe, found.buf, found.row);
    // its own thread: nvim may be slow to answer
    std::thread::spawn(move || {
        let mark = |pipe: &mut File, row: i64, from: i64, to: i64| {
            let _ = call(pipe, 4, "nvim_exec_lua", &[Arg::Str(MARK), Arg::List(&[Arg::Int(buf), Arg::Int(row), Arg::Int(from), Arg::Int(to)])]);
        };
        let mut on = row;
        while let Ok(mut step) = asked.recv() {
            while let Ok(newer) = asked.try_recv() {
                step = newer;
            }
            let (line, from, to) = step;
            if let Some(mut pipe) = open(&name) {
                // the cursor is moved only on a new line
                if line != on {
                    on = line;
                    let _ = call(&mut pipe, 3, "nvim_exec_lua", &[Arg::Str(MOVE), Arg::List(&[Arg::Int(buf), Arg::Int(line)])]);
                }
                mark(&mut pipe, line, from, to);
            }
        }
        // the reading is over
        if let Some(mut pipe) = open(&name) {
            mark(&mut pipe, row, 0, 0);
        }
    });
    Some((text, Place { steps, row, skipped: found.skipped, last: (row, 0, 0) }))
}
