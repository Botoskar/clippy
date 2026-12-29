//! Sonidos cortos generados por código (no dependen del esquema de sonidos de Windows).

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

/// Sonido de clip guardado: el WAV aprobado, 0,18 s.
static SAVED_WAV: &[u8] = include_bytes!("../../assets/clip-guardado.wav");
/// Duración del sonido de guardado (100 ns), para silenciarlo en el audio grabado.
pub const SAVED_LEN: i64 = 1_800_000;
/// Clip extendido (reach-back): tres notas ascendentes (Do6 -> Mi6 -> Sol6).
const EXTENDED_NOTES: [(f32, f32); 3] = [(1046.5, 0.065), (1318.5, 0.065), (1568.0, 0.130)];
/// Duración del sonido de clip extendido (100 ns), para silenciarlo en el audio grabado.
pub const EXTENDED_LEN: i64 = ((EXTENDED_NOTES[0].1 + EXTENDED_NOTES[1].1 + EXTENDED_NOTES[2].1) * 1e7) as i64;

static EXTENDED: OnceLock<Vec<u8>> = OnceLock::new();
static PAUSED: OnceLock<Vec<u8>> = OnceLock::new();
static RESUMED: OnceLock<Vec<u8>> = OnceLock::new();
/// Fanfarria de activación del easter egg de Xaste (Do–Mi–Sol–Si–Do, 1,8 s).
static UNLOCK_WAV: &[u8] = include_bytes!("../../assets/easter_egg_unlock.wav");
/// Campanilla descendente al desactivar el easter egg (2,0 s).
static DEACTIVATE_WAV: &[u8] = include_bytes!("../../assets/easter_egg_deactivate.wav");
/// Tecla suave de la secuencia "xaste8" (180 ms); se sube de tono por cada acierto (hasta 7 semitonos).
static KEY_WAV: &[u8] = include_bytes!("../../assets/easter_egg_key_smooth.wav");
/// Audio del video de la animación de Xaste (10 s, estéreo 48 kHz).
static VIDEO_AUDIO_WAV: &[u8] = include_bytes!("../../assets/xaste-anim.wav");
static KEY_NOTES: OnceLock<Vec<Vec<u8>>> = OnceLock::new();

fn play(w: &'static [u8]) {
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr() as *const u16), HMODULE::default(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

pub fn play_saved() {
    play(SAVED_WAV);
}

pub fn play_extended() {
    play(EXTENDED.get_or_init(|| make(&EXTENDED_NOTES)));
}

/// Grabación en pausa: dos notas descendentes graves (Sol5 -> Do5).
pub fn play_paused() {
    play(PAUSED.get_or_init(|| make(&[(784.0, 0.08), (523.25, 0.16)])));
}

/// Grabación reanudada: dos notas ascendentes graves (Do5 -> Sol5).
pub fn play_resumed() {
    play(RESUMED.get_or_init(|| make(&[(523.25, 0.08), (784.0, 0.16)])));
}

/// Fanfarria ascendente de activación del easter egg de Xaste.
pub fn play_unlock() {
    play(UNLOCK_WAV);
}

/// Campanilla descendente al desactivar el easter egg de Xaste.
pub fn play_deactivate() {
    play(DEACTIVATE_WAV);
}

/// Audio del video de la animación de Xaste.
pub fn play_video_audio() {
    play(VIDEO_AUDIO_WAV);
}

/// Tecla suave de la secuencia: `step` 0..6 sube de tono un semitono por acierto (tope 7).
pub fn play_key(step: u8) {
    let shift = (step as usize).min(7);
    let notes = KEY_NOTES.get_or_init(build_key_notes);
    play(&notes[shift]);
}

/// Arma las 8 variantes (0 a 7 semitonos) de la tecla suave a partir del WAV base.
fn build_key_notes() -> Vec<Vec<u8>> {
    let base: Vec<i16> = wav_pcm(KEY_WAV).as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect();
    (0..=7u8)
        .map(|semi| {
            let factor = 2f32.powf(semi as f32 / 12.0);
            let n = ((base.len() as f32) / factor).round().max(1.0) as usize;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let pos = i as f32 * factor;
                let i0 = pos as usize;
                let frac = pos - i0 as f32;
                let a = base.get(i0).copied().unwrap_or(0);
                let b = base.get(i0 + 1).copied().unwrap_or(a);
                out.push((a as f32 + (b as f32 - a as f32) * frac).round() as i16);
            }
            wav(&out)
        })
        .collect()
}

/// Bytes PCM del chunk `data` de un WAV.
fn wav_pcm(w: &[u8]) -> &[u8] {
    let Some(pos) = w.windows(4).position(|x| x == b"data") else { return &[] };
    let Some(len_b) = w.get(pos + 4..pos + 8) else { return &[] };
    let len = u32::from_le_bytes([len_b[0], len_b[1], len_b[2], len_b[3]]) as usize;
    let start = pos + 8;
    let end = start.saturating_add(len).min(w.len());
    w.get(start..end).unwrap_or(&[])
}

fn make(notes: &[(f32, f32)]) -> Vec<u8> {
    const RATE: u32 = 44_100;
    let mut pcm: Vec<i16> = Vec::new();
    for &(freq, dur) in notes {
        let n = (RATE as f32 * dur) as usize;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let attack = (t / 0.004).min(1.0);
            let decay = (-t * 22.0).exp();
            let s = (2.0 * std::f32::consts::PI * freq * t).sin() * 0.85
                + (2.0 * std::f32::consts::PI * freq * 2.0 * t).sin() * 0.15;
            pcm.push((s * attack * decay * 0.30 * i16::MAX as f32) as i16);
        }
    }
    wav(&pcm)
}

fn wav(pcm: &[i16]) -> Vec<u8> {
    const RATE: u32 = 44_100;
    let data_len = (pcm.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_notes_build_eight_pitch_variants() {
        let notes = build_key_notes();
        assert_eq!(notes.len(), 8);
        assert!(notes.iter().all(|w| w.starts_with(b"RIFF") && w.len() > 44));
        // A más semitonos, más corta (se reproduce más rápido) y con la misma cabecera.
        assert!(notes[0].len() > notes[7].len());
        assert_eq!(&notes[0][..4], b"RIFF");
    }

    #[test]
    fn wav_assets_are_valid_riff_wave() {
        for w in [UNLOCK_WAV, DEACTIVATE_WAV, KEY_WAV, VIDEO_AUDIO_WAV] {
            assert!(w.starts_with(b"RIFF") && &w[8..12] == b"WAVE");
        }
    }
}
