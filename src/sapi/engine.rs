//! The engine object SAPI talks to: `ISpTTSEngine` and `ISpObjectWithToken`.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{implement, Ref, Result, GUID};
use windows::Win32::Foundation::{E_FAIL, E_OUTOFMEMORY, E_POINTER, LPARAM, WPARAM};
use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVE_FORMAT_PCM};
use windows::Win32::Media::Speech::{ISpObjectToken, ISpObjectWithToken, ISpObjectWithToken_Impl, ISpTTSEngine, ISpTTSEngineSite, ISpTTSEngine_Impl, SPEI_WORD_BOUNDARY, SPEVENT, SPVA_Pronounce, SPVA_Silence, SPVA_SpellOut, SPVA_Speak, SPVTEXTFRAG};
use windows::Win32::System::Com::CoTaskMemAlloc;

use crate::pipe;

/// Samples per second of the voice.
const RATE: u32 = 24_000;
/// `SPDFID_WaveFormatEx` of `sapi.h`.
const WAVE_FORMAT: GUID = GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
/// Flags of `ISpTTSEngineSite::GetActions`.
const ABORT: u32 = 1;
const SKIP: u32 = 2;
/// Bytes per `Write`: a tenth of a second, so a stop is seen soon.
const PIECE: usize = (RATE as usize / 10) * 2;
/// The most text in one ask, in bytes: the app drops a longer one (`pipe.rs` `MOST`).
const ASK: usize = 900_000;
/// The most sound ahead of what is heard. Pause only holds `Write`, so what is already written plays on.
const LEAD: Duration = Duration::from_millis(250);

#[implement(ISpTTSEngine, ISpObjectWithToken)]
#[derive(Default)]
pub struct Engine {
    token: Mutex<Option<ISpObjectToken>>,
}

impl ISpObjectWithToken_Impl for Engine_Impl {
    fn SetObjectToken(&self, token: Ref<ISpObjectToken>) -> Result<()> {
        *self.token.lock().unwrap_or_else(|e| e.into_inner()) = Some(token.ok()?.clone());
        Ok(())
    }

    fn GetObjectToken(&self) -> Result<ISpObjectToken> {
        self.token.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| E_FAIL.into())
    }
}

impl ISpTTSEngine_Impl for Engine_Impl {
    fn Speak(&self, _flags: u32, _format_id: *const GUID, _format: *const WAVEFORMATEX, fragments: *const SPVTEXTFRAG, site: Ref<ISpTTSEngineSite>) -> Result<()> {
        let site = site.ok()?.clone();
        // a panic must not cross into the program that loaded the DLL
        catch_unwind(AssertUnwindSafe(|| speak(fragments, &site))).unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetOutputFormat(&self, _target_id: *const GUID, _target: *const WAVEFORMATEX, format_id: *mut GUID, format: *mut *mut WAVEFORMATEX) -> Result<()> {
        if format_id.is_null() || format.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: SAPI frees this with `CoTaskMemFree`; the two out pointers are not null
        unsafe {
            let wave = CoTaskMemAlloc(std::mem::size_of::<WAVEFORMATEX>()).cast::<WAVEFORMATEX>();
            if wave.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            wave.write_unaligned(WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 1, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 });
            format_id.write(WAVE_FORMAT);
            format.write(wave);
        }
        Ok(())
    }
}

/// What has gone to the site so far.
struct Out<'a> {
    site: &'a ISpTTSEngineSite,
    bytes: u64,
    /// When the sound began, moved on by every hold.
    start: Option<Instant>,
}

impl Out<'_> {
    /// True = stop speaking.
    fn stopped(&self) -> bool {
        // SAFETY: the site lives for the whole `Speak`
        let actions = unsafe { self.site.GetActions() };
        if actions & SKIP != 0 {
            // skipping by sentences is not offered: say none was skipped
            let _ = unsafe { self.site.CompleteSkip(0) };
        }
        actions & ABORT != 0
    }

    /// False = stop speaking.
    fn write(&mut self, sound: &[u8]) -> bool {
        for piece in sound.chunks(PIECE) {
            let start = *self.start.get_or_insert_with(Instant::now);
            let at = Duration::from_secs_f64(self.bytes as f64 / f64::from(RATE * 2));
            loop {
                if self.stopped() {
                    return false;
                }
                let gone = start.elapsed();
                if at <= gone + LEAD {
                    break;
                }
                std::thread::sleep((at - gone - LEAD).min(Duration::from_millis(50)));
            }
            let before = Instant::now();
            // SAFETY: the slice and its length
            if unsafe { self.site.Write(piece.as_ptr().cast::<c_void>(), piece.len() as u32) }.is_err() {
                return false;
            }
            let held = before.elapsed();
            if held > LEAD {
                self.start = self.start.map(|s| s + held);
            }
            self.bytes += piece.len() as u64;
        }
        true
    }

    /// Word marks of a sentence about to be written; `offset` is where the fragment starts in the program's text.
    fn marks(&self, text: &str, offset: u32, words: &[pipe::Word]) {
        let units = |s: &str| s.encode_utf16().count();
        let events: Vec<SPEVENT> = words
            .iter()
            .filter_map(|w| {
                let before = units(text.get(..w.from)?);
                let length = units(text.get(w.from..w.to)?);
                Some(SPEVENT {
                    // event id in the low half; the parameter type (high half) is "undefined" = 0
                    _bitfield: SPEI_WORD_BOUNDARY.0,
                    ulStreamNum: 0,
                    ullAudioStreamOffset: self.bytes + w.sample as u64 * 2,
                    wParam: WPARAM(length),
                    lParam: LPARAM((offset as usize + before) as isize),
                })
            })
            .collect();
        if !events.is_empty() {
            // without marks the sound is still right
            // SAFETY: the slice and its length
            let _ = unsafe { self.site.AddEvents(events.as_ptr(), events.len() as u32) };
        }
    }
}

/// The bytes of `text` for the next ask: all of it, else up to the last white space that fits.
fn first_ask(text: &str) -> usize {
    if text.len() <= ASK {
        return text.len();
    }
    let mut end = ASK;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(end, |(k, c)| k + c.len_utf8())
}

fn speak(mut next: *const SPVTEXTFRAG, site: &ISpTTSEngineSite) -> Result<()> {
    let mut out = Out { site, bytes: 0, start: None };
    while !next.is_null() {
        // SAFETY: SAPI's list, alive for the whole `Speak`
        let fragment = unsafe { &*next };
        next = fragment.pNext;
        let action = fragment.State.eAction;
        if action == SPVA_Silence {
            let bytes = (fragment.State.SilenceMSecs.min(60_000) * (RATE / 1000)) as usize * 2;
            if !out.write(&vec![0; bytes]) {
                break;
            }
            continue;
        }
        let spoken = action == SPVA_Speak || action == SPVA_Pronounce || action == SPVA_SpellOut;
        if !spoken || fragment.pTextStart.is_null() || fragment.ulTextLen == 0 {
            continue;
        }
        // SAFETY: the fragment names its length
        let wide = unsafe { std::slice::from_raw_parts(fragment.pTextStart.0, fragment.ulTextLen as usize) };
        // a lone surrogate becomes U+FFFD, one unit like itself: the offsets hold
        let mut text = String::from_utf16_lossy(wide);
        if !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        // asked to spell: each letter on its own, by its name
        let spell = action == SPVA_SpellOut;
        if spell {
            let letters: Vec<String> = text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_uppercase().to_string()).collect();
            text = letters.join(", ");
        }
        // SAFETY: the site lives for the whole `Speak`
        let (rate, volume) = unsafe { (site.GetRate().unwrap_or(0), site.GetVolume().unwrap_or(100)) };
        // SAPI's rate is -10 to 10; the app reads at 1x to 1.5x: 0 and below is 1x, 10 is 1.5x
        let speed = 1.0 + rate.saturating_add(fragment.State.RateAdj).clamp(0, 10) as f32 / 20.0;
        let gain = f32::from(volume.min(100)) / 100.0 * fragment.State.Volume.min(100) as f32 / 100.0;
        // a very long text goes in pieces; `units`: where the piece begins in it, in UTF-16 units
        let (mut rest, mut units) = (text.as_str(), 0u32);
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(first_ask(rest));
            let mut voice = match pipe::ask(speed, piece, &|| out.stopped()) {
                Ok(voice) => voice,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Ok(()),
                Err(_) => return Err(E_FAIL.into()),
            };
            loop {
                // the app may be loading the model or making the sentence: a stop is still seen
                loop {
                    if out.stopped() {
                        return Ok(());
                    }
                    if pipe::ready(&voice) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                let Some((words, mut sound)) = pipe::sentence(&mut voice).map_err(|_| windows::core::Error::from(E_FAIL))? else { break };
                for sample in sound.chunks_exact_mut(2) {
                    let value = (f32::from(i16::from_le_bytes([sample[0], sample[1]])) * gain) as i16;
                    sample.copy_from_slice(&value.to_le_bytes());
                }
                // spelled letters have no places in the asked text
                if !spell {
                    out.marks(piece, fragment.ulTextSrcOffset + units, &words);
                }
                if !out.write(&sound) {
                    return Ok(());
                }
            }
            units += piece.encode_utf16().count() as u32;
            rest = after;
        }
    }
    Ok(())
}
