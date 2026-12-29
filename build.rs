//! Genera el ícono del .exe (varios tamaños) y lo embebe como recurso.

#[path = "src/ui_kit/icon_draw.rs"]
mod icon_draw;

use std::io::Write;

fn png(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, size, size);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&icon_draw::app_rgba(size)).unwrap();
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/ui_kit/icon_draw.rs");
    println!("cargo:rerun-if-changed=assets/logo-256.rgba");
    println!("cargo:rerun-if-changed=assets/xaste-256.rgba");
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| png(s)).collect();

    // Archivo .ico con imágenes PNG (formato aceptado desde Windows Vista).
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, img) in sizes.iter().zip(&images) {
        let b = if *s >= 256 { 0 } else { *s as u8 };
        ico.extend_from_slice(&[b, b, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in &images {
        ico.extend_from_slice(img);
    }
    let ico_path = out.join("clippy.ico");
    std::fs::write(&ico_path, ico).unwrap();

    let rc_path = out.join("clippy.rc");
    let mut rc = std::fs::File::create(&rc_path).unwrap();
    writeln!(rc, "1 ICON \"{}\"", ico_path.display().to_string().replace('\\', "\\\\")).unwrap();
    // Sin esto, Windows muestra en la barra de tareas el nombre del archivo (clippy / Clippy).
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut parts = ver.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let (maj, min, pat) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    writeln!(rc, "1 VERSIONINFO").unwrap();
    writeln!(rc, "FILEVERSION {maj},{min},{pat},0").unwrap();
    writeln!(rc, "PRODUCTVERSION {maj},{min},{pat},0").unwrap();
    writeln!(rc, "FILEFLAGSMASK 0x3fL").unwrap();
    writeln!(rc, "FILEFLAGS 0x0L").unwrap();
    writeln!(rc, "FILEOS 0x40004L").unwrap();
    writeln!(rc, "FILETYPE 0x1L").unwrap();
    writeln!(rc, "FILESUBTYPE 0x0L").unwrap();
    writeln!(rc, "BEGIN").unwrap();
    writeln!(rc, "  BLOCK \"StringFileInfo\"").unwrap();
    writeln!(rc, "  BEGIN").unwrap();
    writeln!(rc, "    BLOCK \"040904B0\"").unwrap();
    writeln!(rc, "    BEGIN").unwrap();
    writeln!(rc, "      VALUE \"FileDescription\", \"ClipEz\"").unwrap();
    writeln!(rc, "      VALUE \"ProductName\", \"ClipEz\"").unwrap();
    writeln!(rc, "      VALUE \"FileVersion\", \"{ver}\"").unwrap();
    writeln!(rc, "      VALUE \"ProductVersion\", \"{ver}\"").unwrap();
    writeln!(rc, "      VALUE \"OriginalFilename\", \"ClipEz.exe\"").unwrap();
    writeln!(rc, "      VALUE \"InternalName\", \"ClipEz\"").unwrap();
    writeln!(rc, "    END").unwrap();
    writeln!(rc, "  END").unwrap();
    writeln!(rc, "  BLOCK \"VarFileInfo\"").unwrap();
    writeln!(rc, "  BEGIN").unwrap();
    writeln!(rc, "    VALUE \"Translation\", 0x409, 1200").unwrap();
    writeln!(rc, "  END").unwrap();
    writeln!(rc, "END").unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE);
}
