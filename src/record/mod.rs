//! Grabación: captura de pantalla y audio, codificación en la GPU, buffer en RAM y guardado de clips.

pub mod audio;
mod aac;
mod capture;
pub mod clock;
mod convert;
mod cursor;
mod encoder;
mod game;
mod hdr;
mod mux;
pub mod screen;
mod secondary;
mod track;
pub mod recorder;
mod wgc;

pub use encoder::{supported_codecs, Device, CPU_MAX_FPS, CPU_MAX_SHORT};
/// El juego de mentira de `devtools` compila su carga para la placa con lo mismo que el cursor.
#[cfg(feature = "devtools")]
pub use cursor::compile_shaders;
