//! Velocidad sin cambiar el tono (WSOLA), como en CapCut o Premiere: el sonido se arma con trozos de 40 ms del
//! archivo que se superponen a la mitad. Más rápido, los trozos se toman más separados; más lento, más juntos.
//! Cada trozo se corre hasta 10 ms de donde tocaría, al lugar que mejor empalma con el anterior, y así no se
//! oyen los cortes. A velocidad normal cada trozo sigue justo al anterior y el sonido sale igual que el del
//! archivo. Lo usan la vista previa y la exportación, así suenan igual.

use std::collections::VecDeque;

use crate::mf::{FRAME_BYTES, RATE};

/// Medio trozo (20 ms): lo que avanza la salida con cada trozo y lo que se superpone con el anterior.
const HOP: usize = RATE as usize / 50;
/// Cuánto se puede correr un trozo, para cada lado, buscando dónde empalma mejor (10 ms).
const SEEK: i64 = RATE / 100;
/// La búsqueda va primero de a 8 cuadros comparando uno de cada 4, y después se afina alrededor del mejor.
const COARSE: i64 = 8;
const COARSE_EVERY: usize = 4;

pub struct Stretch {
    /// Cuadro del archivo donde empieza la salida: lo que llega de antes se descarta.
    start: i64,
    /// Sonido del archivo (izquierda, derecha) que todavía puede hacer falta, desde su cuadro `from`.
    input: Vec<[f32; 2]>,
    from: i64,
    /// Ya no llega más sonido del archivo: lo que falta es silencio.
    ended: bool,
    /// Dónde tocaría tomar el próximo trozo, en cuadros del archivo (puede caer entre dos).
    pos: f64,
    /// Dónde sigue el último trozo tomado: el próximo tiene que parecerse a eso para que no se note el empalme
    /// (None antes del primero).
    cont: Option<i64>,
    /// Segunda mitad del último trozo, ya con su fundido de salida: se suma a la primera mitad del siguiente.
    tail: Vec<[f32; 2]>,
    /// Sonido listo para salir.
    ready: VecDeque<[f32; 2]>,
    /// Fundido de entrada de medio trozo; el de salida es 1 menos este, así juntos suman 1.
    rise: Vec<f32>,
}

impl Stretch {
    /// La salida empieza en el cuadro `start` del archivo.
    pub fn new(start: i64) -> Stretch {
        let rise = (0..HOP).map(|i| (std::f32::consts::FRAC_PI_2 * (i as f32 + 0.5) / HOP as f32).sin().powi(2)).collect();
        Stretch { start, input: Vec::new(), from: start, ended: false, pos: start as f64, cont: None, tail: vec![[0.0; 2]; HOP], ready: VecDeque::new(), rise }
    }

    /// Suma sonido del archivo (PCM de Clippy) que empieza en su cuadro `at`. Lo de antes de `start` se descarta y
    /// un hueco (el audio empieza más tarde o se cortó) queda en silencio.
    pub fn push(&mut self, at: i64, pcm: &[u8]) {
        let end = self.from + self.input.len() as i64;
        if at > end {
            self.input.resize(self.input.len() + (at - end) as usize, [0.0; 2]);
        }
        let skip = (self.start - at).max(0) as usize;
        let frame = |c: &[u8; FRAME_BYTES]| [i16::from_le_bytes([c[0], c[1]]) as f32, i16::from_le_bytes([c[2], c[3]]) as f32];
        self.input.extend(pcm.as_chunks::<FRAME_BYTES>().0.iter().skip(skip).map(frame));
    }

    /// No llega más sonido del archivo.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Cuadros del archivo que faltan para poder sacar `n` cuadros a `speed` (cuadros del archivo por cada uno de
    /// la salida).
    pub fn missing(&self, n: usize, speed: f64) -> usize {
        let steps = n.saturating_sub(self.ready.len()).div_ceil(HOP);
        if steps == 0 || self.ended {
            return 0;
        }
        let last = self.pos + (steps - 1) as f64 * HOP as f64 * speed.max(0.0);
        let need = last.round() as i64 + SEEK + 2 * HOP as i64;
        (need - self.from - self.input.len() as i64).max(0) as usize
    }

    /// Adelanta `frames` cuadros del archivo sin hacerlos sonar (si la línea de tiempo salta); para atrás no va.
    pub fn skip(&mut self, frames: f64) {
        self.pos += frames.max(0.0);
    }

    /// Llena `out` con lo que sigue a `speed` y devuelve cuántos cuadros puso: menos si falta sonido del archivo
    /// (ver `missing`) o si ya se terminó.
    pub fn pull(&mut self, speed: f64, out: &mut [[f32; 2]]) -> usize {
        while self.ready.len() < out.len() && self.missing(self.ready.len() + 1, speed) == 0 && !self.done() {
            self.step(speed.max(0.0));
        }
        let n = out.len().min(self.ready.len());
        for (o, s) in out.iter_mut().zip(self.ready.drain(..n)) {
            *o = s;
        }
        n
    }

    /// Ya sonó todo el archivo: el último trozo llegó hasta su final.
    fn done(&self) -> bool {
        self.ended && self.cont.is_some_and(|c| c >= self.from + self.input.len() as i64)
    }

    fn at(&self, i: i64) -> [f32; 2] {
        usize::try_from(i - self.from).ok().and_then(|k| self.input.get(k)).copied().unwrap_or([0.0; 2])
    }

    /// Pega un trozo más: sale medio trozo de sonido.
    fn step(&mut self, speed: f64) {
        let nominal = self.pos.round() as i64;
        let c = match self.cont {
            // Si seguir de largo cae dentro de lo que se puede correr, es lo que mejor empalma.
            Some(k) if (k - nominal).abs() <= SEEK => k,
            Some(k) => self.best(nominal, k),
            // El primero, como si el anterior terminara justo acá: el sonido arranca tal cual.
            None => {
                for i in 0..HOP {
                    let (s, fall) = (self.at(nominal + i as i64), 1.0 - self.rise[i]);
                    self.tail[i] = [s[0] * fall, s[1] * fall];
                }
                nominal
            }
        };
        for i in 0..HOP {
            let (a, b, w) = (self.at(c + i as i64), self.at(c + (HOP + i) as i64), self.rise[i]);
            let t = self.tail[i];
            self.ready.push_back([t[0] + a[0] * w, t[1] + a[1] * w]);
            self.tail[i] = [b[0] * (1.0 - w), b[1] * (1.0 - w)];
        }
        self.cont = Some(c + HOP as i64);
        self.pos += HOP as f64 * speed;
        // Lo que ya no puede hacer falta: lo de antes del próximo empalme y de donde llega la próxima búsqueda.
        let keep = (c + HOP as i64).min(self.pos.round() as i64 - SEEK);
        let drop = (keep - self.from).clamp(0, self.input.len() as i64);
        self.input.drain(..drop as usize);
        self.from += drop;
    }

    /// El lugar a ±`SEEK` de `nominal` donde el sonido más se parece al que sigue en `like`: la correlación
    /// dividida por la energía, así no gana solo lo más fuerte.
    fn best(&self, nominal: i64, like: i64) -> i64 {
        let (lo, hi) = ((nominal - SEEK).max(self.from), nominal + SEEK);
        let mono = |i: i64| {
            let s = self.at(i);
            s[0] + s[1]
        };
        let score = |c: i64, every: usize| {
            let (mut xy, mut yy) = (0f32, 1.0f32);
            for i in (0..HOP as i64).step_by(every) {
                let (x, y) = (mono(like + i), mono(c + i));
                xy += x * y;
                yy += y * y;
            }
            xy / yy.sqrt()
        };
        let pick = |from: i64, to: i64, step: usize, every: usize| {
            (from..=to).step_by(step).map(|c| (c, score(c, every))).fold((from, f32::MIN), |b, x| if x.1 > b.1 { x } else { b }).0
        };
        let rough = pick(lo, hi, COARSE as usize, COARSE_EVERY);
        pick((rough - COARSE + 1).max(lo), (rough + COARSE - 1).min(hi), 1, 1)
    }
}
