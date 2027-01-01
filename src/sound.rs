//! Sound output of read aloud: a WAV in memory, played by Windows on the default output device.

use std::sync::{Mutex, MutexGuard};

use crate::voice::RATE;

/// Bytes before the samples in a WAV made by `wav`.
const HEADER: usize = 44;

/// Where the sound that Windows plays now starts in memory; 0: none. Two voices run at times (the reading, and the sample
/// of the pronunciation list), and the end of one must not silence the other.
static NOW: Mutex<usize> = Mutex::new(0);

fn now() -> MutexGuard<'static, usize> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// The WAV that Windows plays from. If it is the one that plays, it is silenced before the memory goes, on every way out.
pub struct Playing(pub Vec<u8>);

impl Drop for Playing {
    fn drop(&mut self) {
        let mut now = now();
        if *now == self.0.as_ptr() as usize {
            stop();
            *now = 0;
        }
    }
}

/// A 16-bit mono WAV file in memory. `gain`: 1.0 = as the model made it.
pub fn wav(wave: &[f32], gain: f32) -> Vec<u8> {
    let size = (wave.len() * 2) as u32;
    let mut out = Vec::with_capacity(HEADER + wave.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&(RATE as u32).to_le_bytes());
    out.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    for s in wave {
        out.extend_from_slice(&(((s * gain).clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// The Windows wave output (`winmm`). Not `PlaySoundW`: it kept speaking on the old device after an output switch. A
/// stream opened with `waveOut` on the default device (`WAVE_MAPPER`) is moved along by Windows' stream routing.
#[cfg(windows)]
mod out {
    use std::sync::{Mutex, MutexGuard};

    const WAVE_MAPPER: u32 = u32::MAX;
    const CALLBACK_NULL: u32 = 0;

    /// `WAVEFORMATEX`.
    #[repr(C)]
    #[allow(dead_code)] // read by Windows, not here
    struct Format {
        tag: u16,
        channels: u16,
        rate: u32,
        bytes_per_second: u32,
        block: u16,
        bits: u16,
        extra: u16,
    }

    /// `WAVEHDR`.
    #[repr(C)]
    #[allow(dead_code)] // read by Windows, not here
    struct Header {
        data: *const u8,
        length: u32,
        recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut Header,
        reserved: usize,
    }

    #[link(name = "winmm")]
    extern "system" {
        fn waveOutOpen(out: *mut isize, device: u32, format: *const Format, callback: usize, instance: usize, flags: u32) -> u32;
        fn waveOutPrepareHeader(out: isize, header: *mut Header, size: u32) -> u32;
        fn waveOutWrite(out: isize, header: *mut Header, size: u32) -> u32;
        fn waveOutReset(out: isize) -> u32;
        fn waveOutUnprepareHeader(out: isize, header: *mut Header, size: u32) -> u32;
        fn waveOutClose(out: isize) -> u32;
    }

    /// The open output. The header stays at one address while Windows has it.
    struct Open {
        handle: isize,
        header: Box<Header>,
    }

    // SAFETY: a wave handle and its header may be used from any thread; `OPEN` lets one at a time.
    unsafe impl Send for Open {}

    static OPEN: Mutex<Option<Open>> = Mutex::new(None);

    fn open() -> MutexGuard<'static, Option<Open>> {
        OPEN.lock().unwrap_or_else(|e| e.into_inner())
    }

    const SIZE: u32 = std::mem::size_of::<Header>() as u32;

    fn close(mut o: Open) {
        // SAFETY: the handle is open; after the reset Windows is done with the header and the samples.
        unsafe {
            waveOutReset(o.handle);
            waveOutUnprepareHeader(o.handle, &mut *o.header, SIZE);
            waveOutClose(o.handle);
        }
    }

    pub fn stop() {
        if let Some(o) = open().take() {
            close(o);
        }
    }

    /// `samples`: 16-bit mono, alive and unmoved until `stop` or the next `start`.
    pub fn start(samples: &[u8], rate: u32) -> Result<(), String> {
        let failed = || Err("Windows could not play the sound".to_owned());
        let mut now = open();
        if let Some(o) = now.take() {
            close(o);
        }
        if samples.is_empty() {
            return Ok(());
        }
        let format = Format { tag: 1, channels: 1, rate, bytes_per_second: rate * 2, block: 2, bits: 16, extra: 0 };
        let mut handle = 0;
        // SAFETY: both pointers are valid for the call.
        if unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) } != 0 {
            return failed();
        }
        let header = Box::new(Header {
            data: samples.as_ptr(),
            length: samples.len() as u32,
            recorded: 0,
            user: 0,
            flags: 0,
            loops: 0,
            next: std::ptr::null_mut(),
            reserved: 0,
        });
        let mut o = Open { handle, header };
        // SAFETY: the header is boxed and the samples are kept by the caller until the output is closed; Windows only reads them.
        let ok = unsafe { waveOutPrepareHeader(o.handle, &mut *o.header, SIZE) == 0 && waveOutWrite(o.handle, &mut *o.header, SIZE) == 0 };
        if !ok {
            close(o);
            return failed();
        }
        *now = Some(o);
        Ok(())
    }
}

/// Starts a WAV made by `wav`. The caller keeps it alive until it is dropped as `Playing`.
#[cfg(windows)]
fn start(wav: &[u8]) -> Result<(), String> {
    out::start(wav.get(HEADER..).unwrap_or_default(), RATE as u32)
}

#[cfg(windows)]
fn stop() {
    out::stop();
}

#[cfg(not(windows))]
fn start(_wav: &[u8]) -> Result<(), String> {
    Err("sound output is built for Windows only".to_owned())
}

#[cfg(not(windows))]
fn stop() {}

/// Starts a WAV held in memory, in place of the one that plays. The caller keeps it alive until it is dropped as `Playing`.
pub fn play(wav: &[u8]) -> Result<(), String> {
    let mut now = now();
    start(wav)?;
    *now = wav.as_ptr() as usize;
    Ok(())
}
