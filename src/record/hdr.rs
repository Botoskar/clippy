//! Monitores en HDR. Con HDR, Windows compone el escritorio en scRGB (lineal, 1.0 = 80 nits) y pone lo SDR a la altura
//! del "Brillo del contenido SDR". En 8 bits, Desktop Duplication corta todo en 1.0 sin ajustar nada y el clip sale unas
//! 3 veces más claro: por eso en HDR se captura en 16 bits y una pasada en la GPU lo lleva a SDR (sRGB de 8 bits) como
//! se ve con HDR apagado, antes del cursor y de la conversión a NV12. El clip sigue siendo SDR (H.264 BT.709).

use anyhow::{anyhow, Result};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};

use super::cursor::compile_shaders;

/// El formato que se le pide a Desktop Duplication con HDR.
pub const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

/// Lo SDR queda igual que con HDR apagado (dividir por su blanco y volver a sRGB). Lo que pasa de ese blanco (las luces
/// de un juego en HDR) se baja hasta que su canal más alto llega a 1, en vez de cortar cada canal: un cielo o un fuego
/// conservan su color en lugar de quedar blancos.
const SHADER: &str = r"
Texture2D img;
cbuffer K : register(b0) { float white; };
struct V { float4 pos : SV_Position; };
V vs(uint id : SV_VertexID) {
    V v;
    float2 uv = float2(id & 1, id >> 1);
    v.pos = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
float4 ps(V v) : SV_Target {
    float3 c = max(img.Load(int3(v.pos.xy, 0)).rgb / white, 0);
    c /= max(1, max(c.r, max(c.g, c.b)));
    float3 srgb = c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1 / 2.4) - 0.055;
    return float4(srgb, 1);
}
";

pub struct ToSdr {
    device: ID3D11Device,
    /// El encoder usa el mismo dispositivo desde sus hilos: la pasada (varias llamadas) va de una.
    lock: Option<ID3D11Multithread>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    /// El blanco SDR (`white` del shader) y cuál tiene cargado.
    consts: ID3D11Buffer,
    white: f32,
    /// Copia propia de la imagen de 16 bits, para leerla desde el shader. Solo si la placa no deja crear la vista
    /// directo sobre el cuadro del capturador (`direct_ok` en falso).
    input: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    /// Vista directo sobre el cuadro de 16 bits que manda el capturador (la misma mientras no cambie el cuadro).
    direct: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    /// Se probó la vista directo y la placa no la permite (cuadros sin `D3D11_BIND_SHADER_RESOURCE`).
    direct_ok: bool,
    target: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
}

impl ToSdr {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let code = compile_shaders(SHADER)?;
        unsafe {
            let (mut vs, mut ps, mut consts) = (None, None, None);
            device.CreateVertexShader(&code.vs, None, Some(&mut vs))?;
            device.CreatePixelShader(&code.ps, None, Some(&mut ps))?;
            let bd = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            device.CreateBuffer(&bd, None, Some(&mut consts))?;
            Ok(Self {
                device: device.clone(),
                lock: device.cast().ok(),
                vs: vs.ok_or_else(|| anyhow!("sin shader de HDR"))?,
                ps: ps.ok_or_else(|| anyhow!("sin shader de HDR"))?,
                consts: consts.ok_or_else(|| anyhow!("sin constantes de HDR"))?,
                white: 0.0,
                input: None,
                direct: None,
                direct_ok: true,
                target: None,
            })
        }
    }

    /// Deja en `dst` (BGRA de 8 bits, del mismo tamaño) la imagen de 16 bits `src` pasada a SDR. `white`: el blanco de
    /// lo SDR en unidades de scRGB (ver `screen::hdr_white`).
    pub fn run(&mut self, context: &ID3D11DeviceContext, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, white: f32) -> Result<()> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut d) };
        // La vista se crea sobre el cuadro que mandó el capturador, sin copiarlo: son 8 bytes por píxel (16 MB por
        // cuadro a 1080p) que sobran. Solo si la placa no deja, se copia a una textura propia.
        let (view, copy) = self.view(src)?;
        let target = self.target(dst)?;
        unsafe {
            if let Some(l) = &self.lock {
                l.Enter();
            }
            if let Some(copy) = &copy {
                context.CopyResource(copy, src);
            }
            if white != self.white {
                let k = [white, 0.0, 0.0, 0.0];
                context.UpdateSubresource(&self.consts, 0, None, k.as_ptr().cast(), 0, 0);
                self.white = white;
            }
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(view)]));
            context.RSSetState(None);
            let vp = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: d.Width as f32, Height: d.Height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
            context.RSSetViewports(Some(&[vp]));
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetRenderTargets(Some(&[Some(target)]), None);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
            if let Some(l) = &self.lock {
                l.Leave();
            }
        }
        Ok(())
    }

    /// Olvida la vista directa del cuadro del capturador: se sueltó la duplicación o la captura de Windows y el cuadro
    /// que tenía no sirve más (y en una sesión nueva puede ser otro). Se llama con cada `self.dup = None` /
    /// `self.wgc = None`.
    ///
    /// Nota: Desktop Duplication entrega cuadros sin keyed mutex y puede alternar entre dos texturas de ida y vuelta,
    /// así que el SRV queda bien cacheado por puntero COM (si vuelve el mismo objeto, es el mismo cuadro); pero si la
    /// duplicación se pierde y se reabre, el nuevo cuadro puede ser otra textura: por eso `forget_frame` borra la
    /// caché de la sesión vieja y `direct_ok` vuelve a `true` para reintentar la vista directa.
    pub fn forget_frame(&mut self) {
        self.direct = None;
        self.direct_ok = true;
    }

    /// La vista del cuadro de 16 bits y, si el shader no puede leerlo directo, la copia propia que hay que llenar
    /// (la misma mientras no cambie el tamaño).
    fn view(&mut self, src: &ID3D11Texture2D) -> Result<(ID3D11ShaderResourceView, Option<ID3D11Texture2D>)> {
        if self.direct_ok {
            if let Some((t, v)) = &self.direct {
                if t == src {
                    return Ok((v.clone(), None));
                }
            }
            let mut v = None;
            match unsafe { self.device.CreateShaderResourceView(src, None, Some(&mut v)) } {
                Ok(()) => {
                    let v = v.ok_or_else(|| anyhow!("sin vista de HDR"))?;
                    self.direct = Some((src.clone(), v.clone()));
                    return Ok((v, None));
                }
                Err(e) => {
                    crate::log::log(&format!("HDR: el cuadro no acepta vista directa, se copia primero: {e}"));
                    // Ni la vista cacheada (si la hubo) sirve más: se va con el cuadro que no la acepta.
                    self.direct = None;
                    self.direct_ok = false;
                }
            }
        }
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut d) };
        if let Some((t, v)) = &self.input {
            let mut l = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut l) };
            if (l.Width, l.Height) == (d.Width, d.Height) {
                return Ok((v.clone(), Some(t.clone())));
            }
        }
        let d = D3D11_TEXTURE2D_DESC {
            Width: d.Width,
            Height: d.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut t, mut v) = (None, None);
        unsafe {
            self.device.CreateTexture2D(&d, None, Some(&mut t))?;
            let t = t.ok_or_else(|| anyhow!("sin textura de HDR"))?;
            self.device.CreateShaderResourceView(&t, None, Some(&mut v))?;
            let v = v.ok_or_else(|| anyhow!("sin vista de HDR"))?;
            self.input = Some((t.clone(), v.clone()));
            Ok((v, Some(t)))
        }
    }

    /// Vista para dibujar en `tex` (la misma mientras no cambie la textura de la captura).
    fn target(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
        if let Some((t, v)) = &self.target {
            if t == tex {
                return Ok(v.clone());
            }
        }
        let mut v = None;
        unsafe { self.device.CreateRenderTargetView(tex, None, Some(&mut v))? };
        let v = v.ok_or_else(|| anyhow!("sin vista de la captura"))?;
        self.target = Some((tex.clone(), v.clone()));
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    /// Un f16 de un f32 (sirve para los valores de acá, que no llegan a los extremos).
    fn f16(x: f32) -> u16 {
        let b = x.to_bits();
        let sign = ((b >> 16) & 0x8000) as u16;
        let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
        if exp >= 31 {
            return sign | 0x7c00;
        }
        if exp <= 0 {
            return sign;
        }
        sign | ((exp as u16) << 10) | (((b >> 13) & 0x3ff) as u16)
    }

    /// Un dispositivo para probar: placa de verdad si hay (números reales) y si no WARP (corre igual, más lento).
    fn device() -> (ID3D11Device, ID3D11DeviceContext) {
        for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let mut device = None;
            let mut context = None;
            if unsafe {
                D3D11CreateDevice(
                    None,
                    kind,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .is_ok()
            {
                return (device.unwrap(), context.unwrap());
            }
        }
        panic!("sin dispositivo D3D11 para la prueba de HDR");
    }

    /// El cuadro sintético: franjas horizontales con valores scRGB que prueban el blanco SDR y las luces que pasan.
    fn src_texture(device: &ID3D11Device, w: u32, h: u32, srv: bool) -> ID3D11Texture2D {
        // (r, g, b) de cada franja, en scRGB con blanco SDR 2.5 (200 nits): la primera es el blanco, la última una
        // luz que pasa de ese blanco y tiene que conservar su color.
        const STRIPES: [(f32, f32, f32); 4] = [(2.5, 2.5, 2.5), (0.25, 0.25, 0.25), (4.0, 1.25, 1.25), (0.5, 1.0, 0.25)];
        let mut data = Vec::with_capacity((w * h * 8) as usize);
        for y in 0..h {
            let s = STRIPES[(y * STRIPES.len() as u32 / h) as usize];
            for _ in 0..w {
                data.extend_from_slice(&f16(s.0).to_le_bytes());
                data.extend_from_slice(&f16(s.1).to_le_bytes());
                data.extend_from_slice(&f16(s.2).to_le_bytes());
                data.extend_from_slice(&0x3f80u16.to_le_bytes()); // alfa en 1.0
            }
        }
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (if srv { D3D11_BIND_SHADER_RESOURCE.0 } else { 0 }) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: (w * 8) as u32, SysMemSlicePitch: 0 };
        let mut t = None;
        unsafe { device.CreateTexture2D(&d, Some(&initial), Some(&mut t)).unwrap() };
        t.unwrap()
    }

    /// Textura de salida (como la del capturador en SDR).
    fn dst_texture(device: &ID3D11Device, w: u32, h: u32) -> ID3D11Texture2D {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut t, mut v) = (None, None);
        unsafe {
            device.CreateTexture2D(&d, None, Some(&mut t)).unwrap();
            device.CreateShaderResourceView(t.as_ref().unwrap(), None, Some(&mut v)).unwrap();
            t.unwrap()
        }
    }

    /// Lee un píxel de la salida (por una copia a staging).
    fn pixel(context: &ID3D11DeviceContext, device: &ID3D11Device, tex: &ID3D11Texture2D, x: u32, y: u32) -> [u8; 4] {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut d) };
        let sd = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: (D3D11_CPU_ACCESS_READ.0) as u32, ..d };
        let mut staging = None;
        unsafe {
            device.CreateTexture2D(&sd, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            context.CopyResource(&staging, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let i = y as usize * (m.RowPitch as usize) + x as usize * 4;
            let s = std::slice::from_raw_parts(m.pData as *const u8, i + 4);
            let p: [u8; 4] = s[i..].try_into().unwrap();
            context.Unmap(&staging, 0);
            p
        }
    }

    /// El blanco SDR en scRGB (200 nits como lo pone Windows).
    const WHITE: f32 = 2.5;

    /// La conversión correcta: cada franja del cuadro sintético sale como debe (el blanco queda blanco y las luces
    /// que pasan conservan su color). Vale para las dos vistas: directa y con copia.
    fn check(context: &ID3D11DeviceContext, device: &ID3D11Device, dst: &ID3D11Texture2D) {
        let srgb = |c: f32| -> u8 {
            let c = c.clamp(0.0, 1.0);
            let c = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (c * 255.0).round() as u8
        };
        // (r, g, b) de la franja ya dividida por el blanco y acotada por su canal más alto (ver el shader).
        const CASES: [(f32, f32, f32); 4] = [(1.0, 1.0, 1.0), (0.1, 0.1, 0.1), (1.0, 0.3125, 0.3125), (0.2, 0.4, 0.1)];
        let h = 720;
        for (i, want) in CASES.iter().enumerate() {
            let y = i as u32 * h / CASES.len() as u32 + h / (2 * CASES.len() as u32);
            let got = pixel(context, device, dst, 8, y.min(h - 1));
            let expect = [srgb(want.2), srgb(want.1), srgb(want.0), 255]; // BGRA
            for (g, e) in got.iter().zip(expect) {
                assert!((*g as i32 - e as i32).abs() <= 2, "franja {i}: {got:?} ≈ {expect:?}");
            }
        }
    }

    /// Cuánto tarda `n` pasadas, con y sin sincronizar (el tiempo de cola de comandos y el de GPU de verdad).
    fn bench(label: &str, to_sdr: &mut ToSdr, context: &ID3D11DeviceContext, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, n: u32) {
        for _ in 0..5 {
            to_sdr.run(context, src, dst, WHITE).unwrap();
        }
        unsafe { context.Flush() };
        let mut queue = 0.0;
        for _ in 0..n {
            let t = Instant::now();
            to_sdr.run(context, src, dst, WHITE).unwrap();
            queue += t.elapsed().as_secs_f64();
        }
        let mut full = 0.0;
        for _ in 0..n {
            let t = Instant::now();
            to_sdr.run(context, src, dst, WHITE).unwrap();
            unsafe { context.Flush() };
            full += t.elapsed().as_secs_f64();
        }
        let d = (1920 * 1080 * 8) as f64 / 1e6;
        println!("{label}: en cola {:.1} µs/cuadro, con Flush {:.1} µs/cuadro ({} pasadas; la copia evitada son {:.0} MB/cuadro: {} MB leídos y escritos)", queue / n as f64 * 1e6, full / n as f64 * 1e6, n, d * 2.0, d);
    }

    #[test]
    fn hdr_a_sdr() {
        let (device, context) = device();
        let (w, h) = (1920, 720);
        let src = src_texture(&device, w, h, true);
        let dst = dst_texture(&device, w, h);
        let mut to_sdr = ToSdr::new(&device).unwrap();

        // Vista directa (el camino nuevo, sin copiar el cuadro).
        to_sdr.run(&context, &src, &dst, WHITE).unwrap();
        unsafe { context.Flush() };
        assert!(to_sdr.direct_ok && to_sdr.direct.is_some());
        check(&context, &device, &dst);

        // Al soltar el capturador (cambio de sesión, Alt+Tab, …) la vista del cuadro se suelta con él y `direct_ok`
        // queda en true para reintentar en la sesión nueva.
        to_sdr.forget_frame();
        assert!(to_sdr.direct.is_none() && to_sdr.direct_ok);
        to_sdr.run(&context, &src, &dst, WHITE).unwrap();
        unsafe { context.Flush() };
        check(&context, &device, &dst);
        assert!(to_sdr.direct.is_some());

        // El camino viejo con copia, apagando la vista directa: misma imagen de salida.
        to_sdr.direct_ok = false;
        to_sdr.run(&context, &src, &dst, WHITE).unwrap();
        unsafe { context.Flush() };
        check(&context, &device, &dst);
    }

    // Medición, no corre por defecto (240 pasadas a 1080p: en una máquina sin GPU las hace WARP y se van minutos).
    // Correrla a mano: `cargo test --locked hdr_bench -- --ignored --nocapture` (imprime µs/cuadro con y sin copia).
    #[test]
    #[ignore]
    fn hdr_bench() {
        let (device, context) = device();
        let (w, h) = (1920, 1080);
        let src = src_texture(&device, w, h, true);
        let dst = dst_texture(&device, w, h);
        let mut direct = ToSdr::new(&device).unwrap();
        let mut copy = ToSdr::new(&device).unwrap();
        copy.direct_ok = false;
        bench("HDR sin copia (directo)", &mut direct, &context, &src, &dst, 60);
        bench("HDR con copia (como antes)", &mut copy, &context, &src, &dst, 60);
        // Y con un cuadro que no acepta vista directa (como puede mandar la duplicación): cae a la copia sin error.
        let plain = src_texture(&device, w, h, false);
        direct.run(&context, &plain, &dst, WHITE).unwrap();
        assert!(!direct.direct_ok);
    }
}
