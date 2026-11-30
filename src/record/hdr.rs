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
    /// Copia propia de la imagen de 16 bits, para leerla desde el shader.
    input: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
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
                target: None,
            })
        }
    }

    /// Deja en `dst` (BGRA de 8 bits, del mismo tamaño) la imagen de 16 bits `src` pasada a SDR. `white`: el blanco de
    /// lo SDR en unidades de scRGB (ver `screen::hdr_white`).
    pub fn run(&mut self, context: &ID3D11DeviceContext, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, white: f32) -> Result<()> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut d) };
        let (copy, view) = self.input(d.Width, d.Height)?;
        let target = self.target(dst)?;
        unsafe {
            if let Some(l) = &self.lock {
                l.Enter();
            }
            context.CopyResource(&copy, src);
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

    /// La copia de 16 bits (la misma mientras no cambie el tamaño).
    fn input(&mut self, w: u32, h: u32) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
        if let Some((t, v)) = &self.input {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut d) };
            if (d.Width, d.Height) == (w, h) {
                return Ok((t.clone(), v.clone()));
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
            Ok((t, v))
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
