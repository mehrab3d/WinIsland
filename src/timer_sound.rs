//! A short, double-struck glass chime for completed focus timers.
use std::f32::consts::TAU;
use windows::{
    Win32::{
        Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC},
        System::Diagnostics::Debug::MessageBeep,
        UI::WindowsAndMessaging::MB_OK,
    },
    core::PCWSTR,
};

pub fn play() {
    let worker = std::thread::Builder::new().spawn(|| {
        let wav = chime();
        // SND_MEMORY takes the WAV bytes. Synchronous playback on this worker
        // keeps the buffer alive without blocking the island's message loop.
        let played = unsafe {
            PlaySoundW(
                PCWSTR(wav.as_ptr().cast()),
                None,
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            )
        };
        if !played.as_bool() {
            fallback();
        }
    });
    if worker.is_err() {
        fallback();
    }
}

fn fallback() {
    unsafe {
        let _ = MessageBeep(MB_OK);
    }
}

const RATE: u32 = 24_000;
const REPEAT: u32 = RATE * 2 / 5;
const FRAMES: u32 = REPEAT + RATE;

fn strike(t: f32) -> f32 {
    let attack = (t / 0.006).min(1.);
    let decay = (-6.5 * t).exp();
    let phase = TAU * 825.0 * t;
    attack * decay * (0.62 * phase.sin() + 0.16 * decay * (2.57 * phase).sin())
}

fn chime() -> Vec<u8> {
    // RIFF/WAVE, mono 16-bit PCM.
    let bytes = FRAMES * 2;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for i in 0..FRAMES {
        let mut sample = strike(i as f32 / RATE as f32);
        if i >= REPEAT {
            sample += 0.9 * strike((i - REPEAT) as f32 / RATE as f32);
        }
        wav.extend(((sample * i16::MAX as f32) as i16).to_le_bytes());
    }
    wav
}

#[test]
fn chime_has_two_clear_strikes_and_fades_without_clipping() {
    let wav = chime();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(&wav[40..44], &((wav.len() - 44) as u32).to_le_bytes());
    let peak = |start: u32, end: u32| {
        wav[44 + start as usize * 2..44 + end as usize * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| i16::from_le_bytes(b).unsigned_abs())
            .max()
            .unwrap()
    };
    assert!(peak(0, FRAMES) < 30_000);
    assert!(peak(0, RATE / 10) > 16_000);
    assert!(peak(REPEAT - RATE / 20, REPEAT) < 3_000);
    assert!(peak(REPEAT, REPEAT + RATE / 10) > 16_000);
    assert!(peak(FRAMES - RATE / 20, FRAMES) < 64);
}
