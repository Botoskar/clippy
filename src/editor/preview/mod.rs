//! Vista previa: el lienzo con la proporción elegida y cada imagen recortada, girada y ubicada como se va a
//! exportar; abajo, la proporción y la pantalla completa. Desde el panel del clip se entra a recortar su imagen
//! acá mismo.

use eframe::egui::{self, Pos2, Rect};

use super::media::{Frame, Overlay, Placed, Ratio};

/// Proporciones del lienzo que se pueden elegir (None = la del primer clip).
pub(super) const RATIOS: [(Option<Ratio>, &str); 7] = [
    (None, "Original"),
    (Some((16, 9)), "16:9"),
    (Some((9, 16)), "9:16"),
    (Some((1, 1)), "1:1"),
    (Some((4, 5)), "4:5"),
    (Some((4, 3)), "4:3"),
    (Some((21, 9)), "21:9"),
];

/// Alto de la barra de abajo de la vista previa y aire entre ella y la imagen.
pub(super) const BAR_H: f32 = crate::ui::theme::CONTROL_HEIGHT;
pub(super) const BAR_GAP: f32 = crate::ui::theme::ROW_GAP;
/// Recortando: ancho de las formas del recorte, y lo mínimo que tienen que tener al lado de los botones para ir en el
/// mismo renglón (si no, van en uno propio, arriba).
pub(super) const CROP_SHAPES_W: f32 = 340.0;
pub(super) const CROP_SHAPES_MIN: f32 = 140.0;
/// Espacio entre los botones de la barra del recorte.
pub(super) const CROP_GAP: f32 = 8.0;
/// Agarradera de un borde o una esquina (del recorte y del encuadre).
pub(super) const GRIP: f32 = 14.0;
/// Lo mínimo que puede quedar del recorte (px de pantalla).
pub(super) const CROP_MIN: f32 = 32.0;
/// Cuántos puntos de pantalla tiene que moverse el mouse para que un clic sobre el clip cuente como arrastre.
pub(super) const FRAME_DRAG_THRESHOLD: f32 = 3.0;
/// La franja (px de pantalla) de un clip que siempre queda visible, por mucho que se lo corra.
pub(super) const KEEP_VISIBLE: f32 = 24.0;
/// En pantalla completa, segundos con el mouse quieto hasta que se esconden la barra y el cursor.
pub(super) const IDLE_HIDE: f64 = 2.5;
/// Alto de la barra de pantalla completa (con la sombra que la separa del video) y margen de sus controles.
pub(super) const FS_BAR_H: f32 = 96.0;
pub(super) const FS_PAD: f32 = 24.0;

/// La vista previa en pantalla completa: solo el video y, abajo, una barra que se esconde con el mouse quieto.
pub(super) struct Fullscreen {
    /// La ventana estaba maximizada: al salir vuelve a estarlo.
    pub(super) was_maximized: bool,
    /// Cuándo se entró (cada vez la barra arranca visible, sin fundido) y cuándo se movió el mouse.
    since: f64,
    pub(super) moved: f64,
    /// Arrastrando por la barra de tiempo.
    scrubbing: bool,
}

/// Recortando la imagen de una pieza o de la cámara.
pub(super) struct CropEdit {
    pub(super) target: CropTarget,
    /// El recorte sobre la imagen (girada y espejada en la pieza; la imagen de cámara tal cual), de 0 a 1
    /// (izquierda, arriba, derecha, abajo).
    pub(super) rect: [f32; 4],
    /// Proporción fija elegida (índice en `crop_shapes`), o libre.
    shape: usize,
    /// Mientras se arrastra: qué bordes se mueven (izquierda, arriba, derecha, abajo) y cómo estaba el recorte.
    drag: Option<([bool; 4], [f32; 4])>,
}

/// Qué imagen se recorta: la de una pieza (el `id`) o la de la cámara.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum CropTarget {
    Piece(u64),
    Cam,
}

/// Las líneas donde quedó pegado el arrastre (px del lienzo): la vertical y la horizontal.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct SnapGuides {
    pub(super) v: Option<f32>,
    pub(super) h: Option<f32>,
}

/// Cuántos puntos de pantalla se toleran para que algo se pegue (con el imán).
pub(super) const SNAP_PX: f32 = 8.0;

/// A qué se le agarra el mouse al arrastrar el encuadre: una pieza o la cámara.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DragTarget {
    Piece(u64),
    Cam,
}

/// Cómo estaba al apretar: el frame de la pieza o el estilo de la caja de la cámara.
pub(super) enum DragStart {
    Piece(Frame),
    Cam(Overlay),
}

/// Arrastrando un clip o la caja de la cámara en el lienzo: moverlo o redimensionarlo por sus bordes y
/// esquinas. El deshacer se anota un solo paso, recién al cruzar el umbral (`before`); Esc lo cancela sin
/// dejar paso.
pub(super) struct FrameDrag {
    pub(super) target: DragTarget,
    pub(super) mode: FrameDragMode,
    /// Dónde se apretó (puntos de pantalla).
    pub(super) press: Pos2,
    /// Cómo estaba al apretar.
    pub(super) start: DragStart,
    /// Rectángulo completo del encuadre al apretar (px del lienzo).
    start_full: [f32; 4],
    /// Tamaño base del encaje o de la caja base (px del lienzo, antes de la escala).
    base: (f32, f32),
    /// Puntos de pantalla por px del lienzo.
    k: f32,
    /// El lienzo, en px.
    cw: f32,
    ch: f32,
    /// Ya cruzó el umbral: el arrastre está en curso.
    pub(super) active: bool,
    /// Cómo estaba la línea al cruzar el umbral (para el paso de deshacer).
    before: Option<super::Snapshot>,
}

pub(super) enum FrameDragMode {
    Move,
    /// Qué bordes se mueven: izquierda, arriba, derecha, abajo.
    Resize([bool; 4]),
}

impl FrameDrag {
    /// La pieza a la que apunta el arrastre (0 si es la cámara; `set_frame` no toca nada con 0).
    pub(super) fn target_id(&self) -> u64 {
        match self.target {
            DragTarget::Piece(id) => id,
            DragTarget::Cam => 0,
        }
    }
}

/// La caja de la cámara como se ve en el lienzo: para dibujarla y para el hit-test.
pub(super) struct CamGeom {
    piece: u64,
    /// Rectángulo completo en px del lienzo (puede salirse).
    pub(super) full: [f32; 4],
    placed: Placed,
    screen_full: Rect,
    screen_visible: Rect,
    pub(super) tex: egui::TextureId,
    pub(super) alpha: f32,
}

/// A qué se le puede agarrar el mouse sobre el lienzo.
pub(super) enum Hit {
    /// La agarradera de la pieza elegida: qué bordes mueve.
    Handle(u64, [bool; 4]),
    /// El cuerpo de una capa.
    Body(u64),
    /// La agarradera de la caja de la cámara (elegida): qué bordes mueve.
    CamHandle([bool; 4]),
    /// El cuerpo de la caja de la cámara.
    CamBody,
}

/// Una capa visible del lienzo, con su geometría de pantalla: para dibujar y para el hit-test.
pub(super) struct LayerGeom {
    pub(super) id: u64,
    placed: Placed,
    /// Rectángulo completo en px del lienzo (puede salirse).
    pub(super) full: [f32; 4],
    /// Tamaño del archivo, en px.
    src: (f32, f32),
    screen_full: Rect,
    screen_visible: Rect,
    pub(super) tex: egui::TextureId,
    pub(super) alpha: f32,
}

/// Con qué se puede pegar el arrastre (con el imán): cuánto tolera y a qué líneas (px del lienzo: los
/// bordes y el centro del lienzo y, si hay, los de la capa de abajo).
pub(super) struct SnapCtx {
    on: bool,
    tol: f32,
    pub(super) xs: Vec<f32>,
    pub(super) ys: Vec<f32>,
}

/// Cómo quedó el lienzo en el último cuadro, para que `--test-canvas` sepa dónde tocar (y qué mostró el recorte).
#[derive(Clone)]
#[cfg(feature = "devtools")]
pub(super) struct TestCanvasLayout {
    pub(super) area: Rect,
    pub(super) canvas: Rect,
    pub(super) scale: f32,
    pub(super) cw: f32,
    pub(super) ch: f32,
    /// Cada capa: la pieza y su rectángulo completo y visible (pantalla).
    pub(super) layers: Vec<(u64, Rect, Rect)>,
    /// Las agarraderas de la pieza elegida: el punto de pantalla y qué bordes mueve cada una.
    pub(super) handles: Vec<(Pos2, [bool; 4])>,
    /// La caja de la cámara (pantalla) y sus agarraderas, si se ve y está elegida.
    pub(super) cam: Option<Rect>,
    pub(super) cam_handles: Vec<(Pos2, [bool; 4])>,
    /// Dónde quedó pegado el arrastre, si está pegado.
    pub(super) snap: SnapGuides,
    /// Recortando la cámara (y no una pieza).
    pub(super) crop_cam: bool,
    /// Recortando: la imagen entera en pantalla y el recuadro del recorte.
    pub(super) crop_img: Option<Rect>,
    pub(super) crop_shown: Option<Rect>,
}

mod canvas;
mod crop;
mod fullscreen;
mod geom;
