use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::Media::MediaFoundation::*;

use super::model::{Clip, Edit};
use super::{reader, seek, ANY, AUDIO, EOS};
use crate::clipcache::{Wave, WaveBuilder};
use crate::editor::stretch::Stretch;
use crate::mf::{frames_at, pcm_sample, pcm_type, sample_bytes, time_of, FRAME_BYTES};
/// Audio de un archivo decodificado en orden (PCM 48 kHz estéreo), a la velocidad de su pieza.
pub(super) struct Pcm {
    r: IMFSourceReader,
    stretch: Stretch,
    /// Cuadro del archivo donde tocaría seguir en el próximo `mix`.
    next: f64,
    eos: bool,
}

impl Pcm {
    /// Para sonar desde el cuadro `from` del archivo.
    unsafe fn open(path: &Path, from: i64) -> Result<Pcm> {
        let r = reader(path, false, None, false)?;
        r.SetStreamSelection(ANY, false)?;
        r.SetStreamSelection(AUDIO, true)?;
        r.SetCurrentMediaType(AUDIO, None, &pcm_type()?)?;
        seek(&r, time_of(from))?;
        Ok(Pcm { r, stretch: Stretch::new(from), next: from as f64, eos: false })
    }

    /// Suma a `out` (estéreo) el audio del archivo desde el cuadro `from`, avanzando `speed` cuadros del archivo
    /// por cada uno de la salida sin cambiar el tono (ver `stretch`), con el volumen `gain(k)` en el cuadro `k` de
    /// la salida. Donde el archivo no tiene audio queda silencio. `from` nunca retrocede; si salta para adelante
    /// (piezas que no quedan pegadas justo), el sonido salta con él.
    unsafe fn mix(&mut self, from: f64, speed: f64, out: &mut [f32], gain: impl Fn(i64) -> f32) -> Result<()> {
        let n = out.len() / 2;
        self.stretch.skip(from - self.next);
        self.next = from + n as f64 * speed;
        while !self.eos && self.stretch.missing(n, speed) > 0 {
            let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
            if self.r.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s)).is_err() {
                self.eos = true;
                break;
            }
            if let Some(s) = s {
                self.stretch.push(frames_at(ts), &sample_bytes(&s)?);
            }
            if flags & EOS != 0 {
                self.eos = true;
            }
        }
        if self.eos {
            self.stretch.end();
        }
        let mut sound = vec![[0f32; 2]; n];
        let got = self.stretch.pull(speed, &mut sound);
        for (k, (o, s)) in out.as_chunks_mut::<2>().0.iter_mut().zip(&sound[..got]).enumerate() {
            let g = gain(k as i64);
            o[0] += s[0] * g;
            o[1] += s[1] * g;
        }
        Ok(())
    }
}

/// Mezcla de todo lo que suena, con el volumen y los fundidos de cada pieza.
pub(super) struct Mixer {
    items: Vec<(Clip, Option<Pcm>)>,
}

impl Mixer {
    /// None si no suena nada (la salida no lleva audio).
    pub(super) fn new(edit: &Edit) -> Option<Mixer> {
        let items: Vec<_> = edit.audio.iter().flatten().map(|c| (c.clone(), None)).collect();
        (!items.is_empty()).then_some(Mixer { items })
    }

    /// Mezcla `[from, to)` de la línea de tiempo y lo escribe en `stream` a partir de `at` (tiempo de la salida).
    pub(super) unsafe fn write(&mut self, w: &IMFSinkWriter, stream: u32, from: i64, to: i64, at: i64) -> Result<()> {
        let (f0, f1, out0) = (frames_at(from), frames_at(to), frames_at(at));
        let mut f = f0;
        while f < f1 {
            let n = (f1 - f).min(4800);
            let mut acc = vec![0f32; n as usize * 2];
            for (c, pcm) in &mut self.items {
                let (a, b) = (frames_at(c.start), frames_at(c.end()));
                if b <= f {
                    *pcm = None;
                    continue;
                }
                if a >= f + n || c.gain <= 0.0 {
                    continue;
                }
                let (lo, hi) = (f.max(a), (f + n).min(b));
                let from = frames_at(c.src_in) as f64 + (lo - a) as f64 * c.speed;
                if pcm.is_none() {
                    match Pcm::open(&c.path, from as i64) {
                        Ok(p) => *pcm = Some(p),
                        Err(e) => {
                            crate::log::log(&format!("exportar: sin audio de {} ({e:?})", c.name()));
                            c.gain = 0.0;
                            continue;
                        }
                    }
                }
                let c = &*c;
                let gain = |k: i64| c.gain_at(c.start + time_of(lo + k - a));
                if let Some(p) = pcm {
                    p.mix(from, c.speed, &mut acc[((lo - f) * 2) as usize..((hi - f) * 2) as usize], gain)?;
                }
            }
            let bytes: Vec<u8> = acc.iter().flat_map(|v| (v.round() as i16).to_le_bytes()).collect();
            w.WriteSample(stream, &pcm_sample(&bytes, time_of(out0 + f - f0))?)?;
            f += n;
        }
        Ok(())
    }
}

/// Forma de onda del audio del archivo (decodifica solo el audio, una vez; después va a la caché).
#[cfg(feature = "devtools")]
pub fn waveform(path: &Path) -> Result<Wave> {
    waveform_progressive(path, Duration::MAX, |_| {})
}

/// Igual que `waveform`, pero entrega avances parciales cada `interval` mientras decodifica.
pub fn waveform_progressive(path: &Path, interval: Duration, mut on_partial: impl FnMut(Wave)) -> Result<Wave> {
    unsafe {
        let r = reader(path, false, None, false)?;
        r.SetStreamSelection(ANY, false)?;
        r.SetStreamSelection(AUDIO, true)?;
        r.SetCurrentMediaType(AUDIO, None, &pcm_type()?)?;
        let mut w = WaveBuilder::new();
        let mut last_emit = Instant::now();
        let mut last_len = 0usize;
        loop {
            // Ceder el disco mientras la vista previa busca o abre un video.
            crate::editor::library::yield_to_playback();
            // Mientras se reproduce, esperar acá (sin bloqueos) y seguir desde donde estaba: el lector y
            // los bloques ya armados quedan como estaban.
            crate::editor::library::wait_while_playing();
            let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
            r.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
            if let Some(s) = s {
                // Rellenar huecos (por ejemplo si el audio empieza más tarde).
                w.pad_to_time(ts);
                for c in sample_bytes(&s)?.as_chunks::<FRAME_BYTES>().0 {
                    w.push(i16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]]));
                }
            }
            if flags & EOS != 0 {
                break;
            }
            if w.len() > last_len && last_emit.elapsed() >= interval {
                last_len = w.len();
                last_emit = Instant::now();
                on_partial(w.snapshot());
            }
        }
        Ok(w.finish())
    }
}
