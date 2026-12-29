// Dibujo de íconos (lo usa también build.rs para el ícono del .exe).
#![allow(dead_code)]

/// Logo de ClipEz (el perro), 256×256 RGBA sin premultiplicar. El recorte ya trae el fondo transparente.
pub const LOGO: &[u8] = include_bytes!("../../assets/logo-256.rgba");
/// Logo de Botox, 256×256 RGBA sin premultiplicar (fondo transparente).
pub const BOTOX: &[u8] = include_bytes!("../../assets/botox-256.rgba");
/// Logo de Botox para UI chica: 64×64 RGBA pre-filtrado con Lanczos3 desde el original 2048×2048.
pub const BOTOX_64: &[u8] = include_bytes!("../../assets/botox-64.rgba");
/// Logo de Xaste (easter egg), 256×256 RGBA sin premultiplicar.
pub const XASTE: &[u8] = include_bytes!("../../assets/xaste-256.rgba");
pub const LOGO_SIZE: u32 = 256;

/// Ícono de estado (bandeja). Grabando: el logo. Pausado: el mismo logo, más apagado.
pub fn status_rgba(size: u32, on: bool) -> Vec<u8> {
    let mut v = app_rgba(size);
    if !on {
        for px in v.as_chunks_mut::<4>().0 {
            px[0] = (px[0] as u16 * 110 / 255) as u8;
            px[1] = (px[1] as u16 * 110 / 255) as u8;
            px[2] = (px[2] as u16 * 110 / 255) as u8;
        }
    }
    v
}

/// Ícono de la app, escalado desde el logo.
pub fn app_rgba(size: u32) -> Vec<u8> {
    scaled(LOGO, size)
}

/// Logo de Xaste, escalado al tamaño pedido.
pub fn xaste_rgba(size: u32) -> Vec<u8> {
    scaled(XASTE, size)
}

fn scaled(src: &[u8], size: u32) -> Vec<u8> {
    let mut v = vec![0u8; (size * size * 4) as usize];
    if size == 0 {
        return v;
    }
    let scale = LOGO_SIZE as f32 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let sx = (x as f32 + 0.5) * scale - 0.5;
            let sy = (y as f32 + 0.5) * scale - 0.5;
            let px = sample(src, sx, sy);
            let i = ((y * size + x) * 4) as usize;
            v[i..i + 4].copy_from_slice(&px);
        }
    }
    v
}

fn sample(src: &[u8], x: f32, y: f32) -> [u8; 4] {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let p00 = texel(src, x0, y0);
    let p10 = texel(src, x0 + 1, y0);
    let p01 = texel(src, x0, y0 + 1);
    let p11 = texel(src, x0 + 1, y0 + 1);
    let mut out = [0u8; 4];
    for c in 0..4 {
        let top = p00[c] as f32 * (1.0 - tx) + p10[c] as f32 * tx;
        let bot = p01[c] as f32 * (1.0 - tx) + p11[c] as f32 * tx;
        out[c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn texel(src: &[u8], x: i32, y: i32) -> [u8; 4] {
    let x = x.clamp(0, LOGO_SIZE as i32 - 1) as u32;
    let y = y.clamp(0, LOGO_SIZE as i32 - 1) as u32;
    let i = ((y * LOGO_SIZE + x) * 4) as usize;
    [src[i], src[i + 1], src[i + 2], src[i + 3]]
}
