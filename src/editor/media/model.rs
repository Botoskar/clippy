use std::path::PathBuf;

use serde::{Deserialize, Serialize};
// --- Exportación -------------------------------------------------------------------

/// Una pieza tal como se exporta (y como la muestra la vista previa).
#[derive(Clone, Debug)]
pub struct Clip {
    /// La pieza de la línea de tiempo de la que sale (0 si no sale de una).
    pub id: u64,
    pub path: PathBuf,
    /// Dónde empieza en la línea de tiempo y cuánto dura ahí.
    pub start: i64,
    pub len: i64,
    /// Dónde empieza en el archivo.
    pub src_in: i64,
    /// Cuánto del archivo pasa en cada instante de la línea (ver `src_at`).
    pub speed: f64,
    /// Cuánto tarda en aparecer desde negro (o silencio) y en irse.
    pub fade: (i64, i64),
    /// Fundido cruzado con la pieza anterior y con la siguiente de su pista: lo que se superponen.
    pub xfade: (i64, i64),
    /// Volumen de su audio (0 = mudo).
    pub gain: f32,
    /// Forma del fundido de entrada y del de salida.
    pub curves: (Curve, Curve),
    /// Cómo se ve su imagen en el lienzo.
    pub frame: Frame,
}

/// Velocidades que se pueden elegir. 0 no está: es la de una imagen congelada.
pub const SPEED_MIN: f64 = 0.1;
pub const SPEED_MAX: f64 = 10.0;

/// El instante del archivo que se ve (o se oye) en `t` de la línea, para una pieza que empieza en `start` y en el
/// archivo en `src_in`: 1 = velocidad normal, 2 = el doble de rápido, 0 = una imagen congelada.
pub fn src_at(start: i64, src_in: i64, speed: f64, t: i64) -> i64 {
    src_in + ((t - start) as f64 * speed).round() as i64
}

/// Proporción del lienzo (ancho, alto).
pub type Ratio = (u32, u32);

/// Tamaño (px, pares) del video que sale: con la proporción `ratio` (o la del primer clip, `first`) y como lado
/// corto el del primer clip, o `short` si es más chico (0 = como el original).
pub fn canvas_size(first: (u32, u32), ratio: Option<Ratio>, short: u32) -> (u32, u32) {
    let (sw, sh) = (first.0.max(2) as u64, first.1.max(2) as u64);
    let (rw, rh) = ratio.map_or((sw, sh), |(w, h)| (w.max(1) as u64, h.max(1) as u64));
    let base = sw.min(sh);
    let s = if short == 0 || short as u64 >= base { base } else { short as u64 };
    let (w, h) = if rw >= rh { (s * rw / rh, s) } else { (s, s * rh / rw) };
    ((w as u32).max(2) & !1, (h as u32).max(2) & !1)
}

/// Misma forma (proporción) a menos de un píxel.
pub fn same_shape((aw, ah): (u32, u32), (bw, bh): (u32, u32)) -> bool {
    (aw as f64 * bh as f64 / ah.max(1) as f64 - bw as f64).abs() < 1.0
}

/// Cómo ocupa el lienzo una imagen que no tiene su forma.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Sizing {
    /// Entra entera, con bordes negros.
    #[default]
    Whole,
    /// Llena el lienzo; lo que sobra queda afuera.
    Fill,
    /// Se deforma hasta tener la forma del lienzo (clips grabados con resolución estirada).
    Stretch,
}

/// Escala mínima y máxima (multiplicador del tamaño base del encaje).
pub const SCALE_MIN: f32 = 0.05;
pub const SCALE_MAX: f32 = 8.0;

/// Cómo se ve la imagen de una pieza: girada, espejada, recortada, cómo ocupa el lienzo y dónde, a qué tamaño.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Cuartos de vuelta en el sentido del reloj (0 a 3).
    pub turns: u8,
    /// Espejada de izquierda a derecha (ya girada).
    pub flip: bool,
    /// Lo que se ve del cuadro del archivo, de 0 a 1: izquierda, arriba, derecha, abajo.
    pub crop: [f32; 4],
    pub sizing: Sizing,
    /// Desplazamiento del centro del recuadro respecto del centro del lienzo, en fracciones del lienzo:
    /// x positivo a la derecha, y positivo hacia abajo. [0, 0] = centrado.
    pub offset: [f32; 2],
    /// Multiplicador del tamaño base que da `sizing`: [ancho, alto]. [1, 1] = tamaño base.
    pub scale: [f32; 2],
}

impl Default for Frame {
    fn default() -> Self {
        Frame { turns: 0, flip: false, crop: [0.0, 0.0, 1.0, 1.0], sizing: Sizing::Whole, offset: [0.0, 0.0], scale: [1.0, 1.0] }
    }
}

/// Dónde cae una imagen en el lienzo: el rectángulo (px; izquierda, arriba, derecha, abajo) y el punto del cuadro
/// del archivo (0 a 1) que se ve en cada esquina (arriba a la izquierda, arriba a la derecha, abajo a la derecha,
/// abajo a la izquierda).
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub dst: [f32; 4],
    pub uv: [[f32; 2]; 4],
}

impl Placed {
    /// La parte del cuadro del archivo que se ve (0 a 1; izquierda, arriba, derecha, abajo).
    pub fn src_rect(&self) -> [f32; 4] {
        let xs = self.uv.map(|p| p[0]);
        let ys = self.uv.map(|p| p[1]);
        let (min, max) = (|v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min), |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max));
        [min(xs), min(ys), max(xs), max(ys)]
    }

    /// El punto del archivo (0 a 1) que se ve en (fx, fy) del rectángulo (0 a 1). Como los giros son de a un cuarto
    /// de vuelta, mezclar las esquinas da el punto exacto.
    pub fn uv_at(&self, fx: f32, fy: f32) -> [f32; 2] {
        let lerp = |a: [f32; 2], b: [f32; 2], k: f32| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
        lerp(lerp(self.uv[0], self.uv[1], fx), lerp(self.uv[3], self.uv[2], fx), fy)
    }
}

impl Frame {
    /// Sin girar, espejar ni recortar: si el archivo tiene la forma del lienzo, se ve tal cual.
    pub fn is_plain(&self) -> bool {
        Frame { sizing: Sizing::Whole, ..*self } == Frame::default()
    }

    /// El punto del cuadro del archivo (0 a 1) que se ve en (u, v) de la imagen ya recortada, girada y espejada.
    pub fn source(&self, u: f32, v: f32) -> [f32; 2] {
        let u = if self.flip { 1.0 - u } else { u };
        let (x, y) = match self.turns % 4 {
            0 => (u, v),
            1 => (v, 1.0 - u),
            2 => (1.0 - u, 1.0 - v),
            _ => (1.0 - v, u),
        };
        let [l, t, r, b] = self.crop;
        [l + x * (r - l), t + y * (b - t)]
    }

    /// Al revés que `source` sin recortar: dónde queda (0 a 1) en la imagen girada y espejada el punto (x, y) del
    /// cuadro del archivo.
    pub fn view(&self, x: f32, y: f32) -> [f32; 2] {
        let (u, v) = match self.turns % 4 {
            0 => (x, y),
            1 => (1.0 - y, x),
            2 => (1.0 - x, 1.0 - y),
            _ => (y, 1.0 - x),
        };
        [if self.flip { 1.0 - u } else { u }, v]
    }

    /// Tamaño (px) de la imagen recortada y girada de un archivo de `w`×`h`.
    pub fn view_size(&self, (w, h): (f32, f32)) -> (f32, f32) {
        let [l, t, r, b] = self.crop;
        let (cw, ch) = ((r - l) * w, (b - t) * h);
        if self.turns % 2 == 1 {
            (ch, cw)
        } else {
            (cw, ch)
        }
    }

    /// Desplazamiento sanitizado: lo no finito cae a 0 (centrado).
    pub fn safe_offset(&self) -> [f32; 2] {
        [if self.offset[0].is_finite() { self.offset[0] } else { 0.0 }, if self.offset[1].is_finite() { self.offset[1] } else { 0.0 }]
    }

    /// Escala sanitizada: lo no finito cae a 1 y lo finito queda entre [`SCALE_MIN`] y [`SCALE_MAX`].
    pub fn safe_scale(&self) -> [f32; 2] {
        [
            if self.scale[0].is_finite() { self.scale[0].clamp(SCALE_MIN, SCALE_MAX) } else { 1.0 },
            if self.scale[1].is_finite() { self.scale[1].clamp(SCALE_MIN, SCALE_MAX) } else { 1.0 },
        ]
    }

    /// Tamaño base (px del lienzo) que ocupa la imagen según `sizing`, antes de `scale`.
    pub fn fit_size(&self, src: (f32, f32), canvas: (f32, f32)) -> Option<(f32, f32)> {
        let (vw, vh) = self.view_size(src);
        if vw < 1.0 || vh < 1.0 {
            return None;
        }
        let (sx, sy) = (canvas.0 / vw, canvas.1 / vh);
        Some(match self.sizing {
            Sizing::Whole => (vw * sx.min(sy), vh * sx.min(sy)),
            Sizing::Fill => (vw * sx.max(sy), vh * sx.max(sy)),
            Sizing::Stretch => canvas,
        })
    }

    /// Rectángulo completo (px del lienzo; puede salirse del lienzo) donde cae la imagen, con el offset
    /// del centro y el multiplicador de tamaño aplicados.
    pub fn bounds(&self, src: (f32, f32), canvas: (f32, f32)) -> Option<[f32; 4]> {
        let (bw, bh) = self.fit_size(src, canvas)?;
        let [ox, oy] = self.safe_offset();
        let [sx, sy] = self.safe_scale();
        let (dw, dh) = (bw * sx, bh * sy);
        let (cx, cy) = (canvas.0 / 2.0 + ox * canvas.0, canvas.1 / 2.0 + oy * canvas.1);
        Some([cx - dw / 2.0, cy - dh / 2.0, cx + dw / 2.0, cy + dh / 2.0])
    }

    /// Dónde va, en un lienzo de `canvas` px, la imagen de un archivo de `src` px: centrada (o corrida por
    /// `offset`), entera, llenándolo o estirada, a la escala de `scale`.
    /// Solo la parte que queda adentro del lienzo; None si no se ve nada.
    pub fn place(&self, src: (f32, f32), canvas: (f32, f32)) -> Option<Placed> {
        let [x0, y0, x1, y1] = self.bounds(src, canvas)?;
        let (dw, dh) = (x1 - x0, y1 - y0);
        let (l, t, r, b) = (x0.max(0.0), y0.max(0.0), x1.min(canvas.0), y1.min(canvas.1));
        if r - l < 0.5 || b - t < 0.5 {
            return None;
        }
        let (u0, v0, u1, v1) = ((l - x0) / dw, (t - y0) / dh, (r - x0) / dw, (b - y0) / dh);
        Some(Placed { dst: [l, t, r, b], uv: [self.source(u0, v0), self.source(u1, v0), self.source(u1, v1), self.source(u0, v1)] })
    }
}

/// Forma de los fundidos del audio.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Curve {
    /// Potencia constante: al cruzarse dos sonidos distintos el volumen no baja.
    #[default]
    Even,
    /// En línea recta.
    Linear,
    /// Arranca y termina despacio.
    Smooth,
}

impl Curve {
    /// Volumen (0 a 1) a un avance `x` (0 a 1) del fundido.
    pub fn shape(self, x: f32) -> f32 {
        match self {
            Curve::Even => (x * std::f32::consts::FRAC_PI_2).sin(),
            Curve::Linear => x,
            Curve::Smooth => x * x * (3.0 - 2.0 * x),
        }
    }
}

/// Avance (0 a 1) de un fundido de largo `f` a `d` de su comienzo.
pub fn ramp(d: i64, f: i64) -> f32 {
    if f > 0 {
        (d as f32 / f as f32).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

impl Clip {
    pub fn end(&self) -> i64 {
        self.start + self.len
    }
    pub fn src_at(&self, t: i64) -> i64 {
        src_at(self.start, self.src_in, self.speed, t)
    }
    pub fn src_out(&self) -> i64 {
        self.src_at(self.end())
    }
    pub fn covers(&self, t: i64) -> bool {
        self.start <= t && t < self.end()
    }
    /// Cuánto se ve (0 a 1) en `t`: aparece de a poco (desde negro o sobre la anterior) y se va a negro. Al
    /// fundirse con la siguiente no se apaga: la siguiente le aparece encima.
    pub fn alpha(&self, t: i64) -> f32 {
        let (cin, cout) = self.curves;
        cin.shape(ramp(t - self.start, self.fade.0.max(self.xfade.0))) * cout.shape(ramp(self.end() - t, self.fade.1))
    }
    /// Volumen en `t` con sus fundidos (de entrada, de salida y cruzados), cada uno con la forma de su curva.
    pub fn gain_at(&self, t: i64) -> f32 {
        let (cin, cout) = self.curves;
        self.gain * cin.shape(ramp(t - self.start, self.fade.0.max(self.xfade.0))) * cout.shape(ramp(self.end() - t, self.fade.1.max(self.xfade.1)))
    }
    pub(super) fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// Lo que se exporta.
#[derive(Clone, Default)]
pub struct Edit {
    /// Pistas de video visibles, de abajo hacia arriba: la de más arriba tapa a las otras.
    pub video: Vec<Vec<Clip>>,
    /// Lo que suena, por pista.
    pub audio: Vec<Vec<Clip>>,
    /// Las piezas de la pista de cámara (la segunda pantalla), si se ve: van encima de todo, dentro de la
    /// caja del overlay (`cam`). Sus propios `start`/`len`/`src_in`/`speed` dicen qué tramo del `.cam.mp4`
    /// se ve en cada instante de la línea (los huecos quedan sin cámara).
    pub cam_clips: Vec<Clip>,
    /// Proporción del lienzo; None = la del primer clip.
    pub ratio: Option<Ratio>,
    /// Dónde va la cámara en el lienzo (esquina y tamaño). `visible` ya no se usa: quedó para abrir sesiones
    /// viejas, que lo migran a piezas y lo limpian.
    pub cam: Option<Overlay>,
}

/// Dónde se ve la cámara de la segunda pantalla (`.cam.mp4`) en el lienzo: la esquina y el tamaño de su caja,
/// corrida y escalada desde ahí, y qué parte de su imagen se ve. Los tiempos ya no están acá: la pista de
/// cámara de la línea de tiempo tiene una pieza por tramo visible.
/// `visible` solo lo leen las sesiones viejas al abrirse (se migra a piezas y se limpia).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    /// Esquina donde va la imagen: 0 = arriba a la izquierda, 1 = arriba a la derecha, 2 = abajo a la derecha,
    /// 3 = abajo a la izquierda (en el orden de las manecillas del reloj mirando el lienzo).
    pub corner: u8,
    /// Lado de la cámara contra el lado corto del lienzo, de 0 a 1 (0,2 = mediana).
    pub size: f32,
    /// Tramos donde se ve (sesiones viejas; las nuevas lo dejan vacío).
    pub visible: Vec<(i64, i64)>,
    /// Desplazamiento del centro de la caja respecto del centro de su caja base (esquina y tamaño), en
    /// fracciones del lienzo: x positivo a la derecha, y positivo hacia abajo. [0, 0] = en su caja base.
    pub offset: [f32; 2],
    /// Multiplicador del tamaño base de la caja: [ancho, alto]. [1, 1] = tamaño base.
    pub scale: [f32; 2],
    /// Qué parte de la imagen de la cámara se ve, de 0 a 1: izquierda, arriba, derecha, abajo.
    pub crop: [f32; 4],
}

/// Lo mínimo que puede quedar del recorte de la cámara (fracción del lado).
pub const CAM_CROP_MIN: f32 = 0.001;

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay {
    pub const SIZES: [(&'static str, f32); 4] = [("S", 0.14), ("M", 0.2), ("L", 0.3), ("XL", 0.45)];

    pub fn new() -> Self {
        Overlay { corner: 2, size: 0.2, visible: Vec::new(), offset: [0.0, 0.0], scale: [1.0, 1.0], crop: [0.0, 0.0, 1.0, 1.0] }
    }

    /// Dónde cae en un lienzo de `canvas` px: cuadrada, con un 3 % del lado corto de aire contra los bordes.
    pub fn place(&self, canvas: (f32, f32)) -> [f32; 4] {
        let lado = self.size.clamp(0.05, 0.8) * canvas.0.min(canvas.1);
        let m = 0.03 * canvas.0.min(canvas.1);
        let (w, h) = canvas;
        let (l, r, t, b) = (m, w - m - lado, m, h - m - lado);
        match self.corner % 4 {
            0 => [l, t, l + lado, t + lado],
            1 => [r, t, r + lado, t + lado],
            2 => [r, b, r + lado, b + lado],
            _ => [l, b, l + lado, b + lado],
        }
    }

    /// Desplazamiento sanitizado: lo no finito cae a 0.
    pub fn safe_offset(&self) -> [f32; 2] {
        [if self.offset[0].is_finite() { self.offset[0] } else { 0.0 }, if self.offset[1].is_finite() { self.offset[1] } else { 0.0 }]
    }

    /// Escala sanitizada: lo no finito cae a 1 y lo finito queda entre [`SCALE_MIN`] y [`SCALE_MAX`].
    pub fn safe_scale(&self) -> [f32; 2] {
        [
            if self.scale[0].is_finite() { self.scale[0].clamp(SCALE_MIN, SCALE_MAX) } else { 1.0 },
            if self.scale[1].is_finite() { self.scale[1].clamp(SCALE_MIN, SCALE_MAX) } else { 1.0 },
        ]
    }

    /// Recorte sanitizado: lo no finito cae al entero; lo finito queda entre 0 y 1, normalizado; si queda
    /// más chico que [`CAM_CROP_MIN`], al entero.
    pub fn safe_crop(&self) -> [f32; 4] {
        let c = self.crop;
        if !c.iter().all(|v| v.is_finite()) {
            return [0.0, 0.0, 1.0, 1.0];
        }
        let [l, t, r, b] = [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0), c[3].clamp(0.0, 1.0)];
        let (l, t, r, b) = (l.min(r), t.min(b), l.max(r), t.max(b));
        if r - l < CAM_CROP_MIN || b - t < CAM_CROP_MIN {
            [0.0, 0.0, 1.0, 1.0]
        } else {
            [l, t, r, b]
        }
    }

    /// Cuánto el centro de la caja base (`corner` y `size`) está corrido del centro del lienzo, en fracciones
    /// del lienzo.
    pub fn base_bias(&self, canvas: (f32, f32)) -> [f32; 2] {
        let b = self.place(canvas);
        [((b[0] + b[2]) / 2.0) / canvas.0 - 0.5, ((b[1] + b[3]) / 2.0) / canvas.1 - 0.5]
    }

    /// Desplazamiento total del centro de la caja respecto del centro del lienzo: el de su caja base más el
    /// propio.
    pub fn effective_offset(&self, canvas: (f32, f32)) -> [f32; 2] {
        let [bx, by] = self.base_bias(canvas);
        let [ox, oy] = self.safe_offset();
        [ox + bx, oy + by]
    }

    /// La caja está centrada en el lienzo (a menos de una diezmilésima).
    pub fn is_centered(&self, canvas: (f32, f32)) -> bool {
        let [x, y] = self.effective_offset(canvas);
        x.abs() < 1e-4 && y.abs() < 1e-4
    }

    /// Centra la caja base actual en el lienzo: el offset compensa el sesgo de la esquina y el tamaño.
    pub fn center(&mut self, canvas: (f32, f32)) {
        let [bx, by] = self.base_bias(canvas);
        self.offset = [-bx, -by];
    }

    /// Rectángulo completo (px del lienzo; puede salirse del lienzo) donde cae la caja, con el offset del
    /// centro y el multiplicador de tamaño aplicados.
    pub fn bounds(&self, canvas: (f32, f32)) -> [f32; 4] {
        let b = self.place(canvas);
        let [ox, oy] = self.safe_offset();
        let [sx, sy] = self.safe_scale();
        let (cx, cy) = ((b[0] + b[2]) / 2.0 + ox * canvas.0, (b[1] + b[3]) / 2.0 + oy * canvas.1);
        let (hw, hh) = ((b[2] - b[0]) * sx / 2.0, (b[3] - b[1]) * sy / 2.0);
        [cx - hw, cy - hh, cx + hw, cy + hh]
    }

    /// Dónde cae la caja en el lienzo (recortada al lienzo) y el punto de la imagen de la cámara (0 a 1) que
    /// se ve en cada esquina. None si no se ve nada.
    pub fn placed(&self, canvas: (f32, f32)) -> Option<Placed> {
        let [x0, y0, x1, y1] = self.bounds(canvas);
        let (w, h) = (x1 - x0, y1 - y0);
        if !w.is_finite() || !h.is_finite() || w < 0.5 || h < 0.5 {
            return None;
        }
        let (l, t, r, b) = (x0.max(0.0), y0.max(0.0), x1.min(canvas.0), y1.min(canvas.1));
        if r - l < 0.5 || b - t < 0.5 {
            return None;
        }
        let [cl, ct, cr, cb] = self.safe_crop();
        let at = |x: f32, y: f32| [cl + (cr - cl) * (x - x0) / w, ct + (cb - ct) * (y - y0) / h];
        Some(Placed { dst: [l, t, r, b], uv: [at(l, t), at(r, t), at(r, b), at(l, b)] })
    }
}

impl Edit {
    pub fn len(&self) -> i64 {
        self.video.iter().chain(&self.audio).flatten().chain(&self.cam_clips).map(Clip::end).max().unwrap_or(0)
    }

    /// La primera pieza de video (nunca una de la pista de cámara): de ella salen el tamaño y los cuadros
    /// por segundo.
    pub fn first_video(&self) -> Option<&Clip> {
        self.video.iter().flatten().min_by_key(|c| c.start)
    }

    /// Si el video es una sola pista de piezas pegadas desde el inicio, a velocidad normal, sin fundidos, sin
    /// tocar su imagen, en un lienzo con la forma del primer clip (`first`, su tamaño) y sin nada que suene
    /// después del final, esas piezas: se pueden copiar sin recodificar.
    pub fn copy_parts(&self, first: (u32, u32)) -> Option<&[Clip]> {
        if self.ratio.is_some_and(|r| !same_shape(first, r)) {
            return None;
        }
        if self.cam_on() {
            return None;
        }
        let mut used = self.video.iter().filter(|t| !t.is_empty());
        let parts = used.next()?;
        if used.next().is_some() {
            return None;
        }
        let mut t = 0;
        for c in parts {
            if (c.start - t).abs() > 2_000 || c.fade != (0, 0) || c.xfade != (0, 0) || c.speed != 1.0 || !c.frame.is_plain() {
                return None;
            }
            t = c.end();
        }
        (self.len() <= t + 2_000).then_some(parts.as_slice())
    }

    /// Si la cámara de la segunda pantalla se ve en algún tramo (la pista de cámara, con alguna pieza):
    /// con ella encima hay que componer y recodificar, no hay copia sin recodificar (lo miran la exportación
    /// y el diálogo por igual).
    pub fn cam_on(&self) -> bool {
        !self.cam_clips.is_empty()
    }

    /// Lo que suena es justo el audio de `parts`, sin cambios: se puede copiar tal cual.
    pub(super) fn plain_audio(&self, parts: &[Clip]) -> bool {
        let same = |a: &Clip, v: &Clip| {
            a.path == v.path
                && (a.start, a.src_in, a.len, a.fade, a.xfade) == (v.start, v.src_in, v.len, (0, 0), (0, 0))
                && a.speed == 1.0
                && (a.gain - 1.0).abs() < 0.001
        };
        let mut used = self.audio.iter().filter(|t| !t.is_empty());
        used.next().is_some_and(|a| a.len() == parts.len() && a.iter().zip(parts).all(|(a, v)| same(a, v))) && used.next().is_none()
    }
}

/// Cuánto se superpone cada pieza de una pista (`spans`: inicio y fin, en orden de inicio) con la anterior
/// y con la siguiente: el largo de sus fundidos cruzados.
pub fn overlaps(spans: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut f = vec![(0, 0); spans.len()];
    for i in 1..spans.len() {
        let ((_, a_end), (b_start, b_end)) = (spans[i - 1], spans[i]);
        let o = (a_end.min(b_end) - b_start).max(0);
        f[i].0 = o;
        f[i - 1].1 = o;
    }
    f
}

/// Lo que se ve en `t`, de abajo hacia arriba: (pista, pieza, opacidad). Arriba va la pista más alta y, en
/// cada pista, la pieza que empieza después. Lo que queda debajo de algo opaco no se ve; debajo de todo, negro.
pub fn layers(video: &[Vec<Clip>], t: i64) -> Vec<(usize, usize, f32)> {
    let mut out = Vec::new();
    'tracks: for (ti, track) in video.iter().enumerate().rev() {
        for (i, c) in track.iter().enumerate().rev().filter(|(_, c)| c.covers(t)) {
            let a = c.alpha(t);
            if a > 0.0 {
                out.push((ti, i, a));
            }
            if a >= 1.0 {
                break 'tracks;
            }
        }
    }
    out.reverse();
    out
}
