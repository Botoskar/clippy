//! Envío de clips a Discord por webhook (WinHTTP en streaming, DPAPI para el token).
//! Nunca se envía nada solo: siempre por acción explícita del usuario.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, LocalFree, HLOCAL};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WinHttpWriteData, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use crate::i18n::{tr, trf};

/// Límites de archivo seleccionables en Ajustes (MB). El límite base oficial de Discord es 20 MiB.
pub const DISCORD_LIMITS_MB: [u32; 3] = [20, 50, 100];
pub const DEFAULT_LIMIT_MB: u32 = 20;

const CHUNK_SIZE: usize = 64 * 1024;
const DPAPI_ENTROPY: &[u8] = b"Clippy discord webhook v1";
const ALLOWED_HOSTS: [&str; 6] = [
    "discord.com",
    "discordapp.com",
    "ptb.discord.com",
    "canary.discord.com",
    "ptb.discordapp.com",
    "canary.discordapp.com",
];

const TIMEOUT_RESOLVE_MS: i32 = 10_000;
const TIMEOUT_CONNECT_MS: i32 = 10_000;
const TIMEOUT_SEND_MS: i32 = 30_000;
const TIMEOUT_RECEIVE_MS: i32 = 60_000;
/// Timeout corto solo para la sonda de error: tras un fallo de escritura intentamos leer
/// la respuesta HTTP que el servidor ya haya mandado, pero sin esperar el receive completo
/// (60 s por defecto) de un servidor que dejó de leer y no va a responder.
const TIMEOUT_PROBE_RECEIVE_MS: i32 = 1_000;

/// Etapa del envío: mientras es `STAGE_SENDING` se puede cancelar entre bloques;
/// una vez enviado el cuerpo completo pasa a `STAGE_WAITING_RESPONSE` y Cancelar se deshabilita.
pub const STAGE_SENDING: u8 = 0;
pub const STAGE_WAITING_RESPONSE: u8 = 1;

/// Límite en bytes (MiB) correspondiente a la opción elegida en Ajustes.
pub fn limit_bytes(limit_mb: u32) -> u64 {
    let mb = if DISCORD_LIMITS_MB.contains(&limit_mb) { limit_mb } else { DEFAULT_LIMIT_MB };
    (mb as u64) * 1024 * 1024
}

/// Tope «Por tamaño» cuando Discord rechazó el archivo en el servidor: el mayor escalón 20/50/100 MiB
/// estrictamente menor al peso del clip. Si el clip ya entra en 20 MiB o menos, no hay propuesta automática.
pub fn export_size_cap_mb(file_bytes: u64) -> Option<u32> {
    if file_bytes <= limit_bytes(20) {
        return None;
    }
    DISCORD_LIMITS_MB
        .iter()
        .rev()
        .copied()
        .find(|&mb| limit_bytes(mb) < file_bytes)
}

/// Progreso y cancelación compartidos entre el hilo de WinHTTP y la UI.
/// La cancelación se chequea solo por flag entre bloques; nunca se cierran handles desde otro hilo.
pub struct UploadProgress {
    pub sent: AtomicU64,
    pub total: AtomicU64,
    pub stage: AtomicU8,
    pub cancel: AtomicBool,
}

impl UploadProgress {
    pub fn new(total: u64) -> Self {
        Self {
            sent: AtomicU64::new(0),
            total: AtomicU64::new(total),
            stage: AtomicU8::new(STAGE_SENDING),
            cancel: AtomicBool::new(false),
        }
    }

    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        let sent = self.sent.load(Ordering::Relaxed).min(total);
        (sent as f64 / total as f64) as f32
    }

    pub fn is_waiting_response(&self) -> bool {
        self.stage.load(Ordering::Acquire) == STAGE_WAITING_RESPONSE
    }

    pub fn request_cancel(&self) {
        if !self.is_waiting_response() {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

/// Error de validación de URL de webhook (nunca incluye el token).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    NotHttps,
    InvalidHost,
    InvalidPort,
    InvalidPath,
    UnsafeChars,
}

impl UrlError {
    pub fn user_message(&self) -> &'static str {
        match self {
            UrlError::Empty => tr!(
                "Pegá la URL del webhook de Discord.",
                "Paste the Discord webhook URL.",
                "Cole a URL do webhook do Discord."
            ),
            UrlError::NotHttps => tr!(
                "La URL del webhook debe usar HTTPS.",
                "The webhook URL must use HTTPS.",
                "A URL do webhook deve usar HTTPS."
            ),
            UrlError::InvalidHost => tr!(
                "Solo se aceptan webhooks de dominios oficiales de Discord.",
                "Only webhooks from official Discord domains are accepted.",
                "Apenas webhooks de domínios oficiais do Discord são aceitos."
            ),
            UrlError::InvalidPort => tr!(
                "La URL del webhook no puede usar un puerto distinto de 443.",
                "The webhook URL cannot use a port other than 443.",
                "A URL do webhook não pode usar uma porta diferente de 443."
            ),
            UrlError::InvalidPath | UrlError::UnsafeChars => tr!(
                "La URL no parece un webhook válido de Discord.",
                "That doesn't look like a valid Discord webhook URL.",
                "Essa URL não parece um webhook válido do Discord."
            ),
        }
    }
}

/// URL validada de un webhook de Discord. Opaca: su Debug y Display nunca exponen el token.
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookUrl {
    host: String,
    port: u16,
    https: bool,
    webhook_id: String,
    path: String,
}

impl Drop for WebhookUrl {
    fn drop(&mut self) {
        // Limpieza en memoria del path (que contiene el token).
        unsafe {
            for b in self.path.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
}

impl fmt::Debug for WebhookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WebhookUrl({})", self.masked())
    }
}

impl fmt::Display for WebhookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

impl WebhookUrl {
    /// Valida una URL de webhook de Discord y reescribe siempre el host a `discord.com`.
    pub fn parse(raw: &str) -> Result<Self, UrlError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(UrlError::Empty);
        }
        if s.bytes().any(|b| b <= 0x20 || b == 0x7F || b == b'\\' || b == b'%' || b == b'#' || b == b'?') {
            return Err(UrlError::UnsafeChars);
        }
        let Some(rest) = strip_https_prefix(s) else {
            return Err(UrlError::NotHttps);
        };
        let Some((authority, path_rest)) = rest.split_once('/') else {
            return Err(UrlError::InvalidPath);
        };
        if authority.contains('@') || authority.is_empty() {
            return Err(UrlError::InvalidHost);
        }
        let (host_raw, port) = match authority.split_once(':') {
            Some((h, p)) => {
                if p != "443" {
                    return Err(UrlError::InvalidPort);
                }
                (h, 443u16)
            }
            None => (authority, INTERNET_DEFAULT_HTTPS_PORT),
        };
        let host_lower = host_raw.to_ascii_lowercase();
        if !ALLOWED_HOSTS.contains(&host_lower.as_str()) {
            return Err(UrlError::InvalidHost);
        }
        let path = format!("/{path_rest}");
        let webhook_id = validate_webhook_path(&path)?;
        Ok(Self {
            host: "discord.com".to_string(),
            port,
            https: true,
            webhook_id,
            path,
        })
    }

    /// Versión enmascarada segura para mostrar en Ajustes o logs.
    pub fn masked(&self) -> String {
        format!("https://{}/api/webhooks/{}/••••", self.host, self.webhook_id)
    }

    #[cfg(test)]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Solo para tests contra un servidor HTTP local (127.0.0.1). No existe en compilaciones reales.
    #[cfg(test)]
    pub(crate) fn parse_local_for_test(url: &str) -> Result<Self, UrlError> {
        let rest = url.strip_prefix("http://127.0.0.1:").ok_or(UrlError::InvalidHost)?;
        let (port_str, path_rest) = rest.split_once('/').ok_or(UrlError::InvalidPath)?;
        let port: u16 = port_str.parse().map_err(|_| UrlError::InvalidPort)?;
        let path = format!("/{path_rest}");
        let webhook_id = validate_webhook_path(&path).unwrap_or_else(|_| "000000000000000000".into());
        Ok(Self {
            host: "127.0.0.1".to_string(),
            port,
            https: false,
            webhook_id,
            path,
        })
    }
}

fn strip_https_prefix(s: &str) -> Option<&str> {
    s.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        .then(|| &s[8..])
}

/// Valida `^/api(/v\d{1,2})?/webhooks/\d{17,20}/[A-Za-z0-9_-]{20,}$` y devuelve el `webhook_id`.
fn validate_webhook_path(path: &str) -> Result<String, UrlError> {
    if path.contains("..") {
        return Err(UrlError::UnsafeChars);
    }
    let parts: Vec<&str> = path.split('/').collect();
    // Esperado: ["", "api", "webhooks", "<id>", "<token>"] o ["", "api", "v10", "webhooks", "<id>", "<token>"]
    let (id, token) = match parts.as_slice() {
        ["", "api", "webhooks", id, token] => (*id, *token),
        ["", "api", ver, "webhooks", id, token] => {
            let Some(digits) = ver.strip_prefix('v') else {
                return Err(UrlError::InvalidPath);
            };
            if !(1..=2).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(UrlError::InvalidPath);
            }
            (*id, *token)
        }
        _ => return Err(UrlError::InvalidPath),
    };
    if !(17..=20).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UrlError::InvalidPath);
    }
    if token.len() < 20
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(UrlError::InvalidPath);
    }
    Ok(id.to_string())
}

// ---------------------------------------------------------------------------
// DPAPI (cifrado en disco ligado al usuario actual de Windows) + base64 puro
// ---------------------------------------------------------------------------

/// Cifra una cadena con DPAPI (CurrentUser, sin UI, entropía fija) y la devuelve en base64.
pub fn protect(plain: &str) -> Result<String, String> {
    let mut input_bytes = plain.as_bytes().to_vec();
    let mut entropy_bytes = DPAPI_ENTROPY.to_vec();
    let data_in = CRYPT_INTEGER_BLOB {
        cbData: input_bytes.len() as u32,
        pbData: input_bytes.as_mut_ptr(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(
            &data_in,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
    };
    // Limpiar copia en claro antes de seguir.
    for b in &mut input_bytes {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    ok.map_err(|_| "DPAPI protect falló".to_string())?;
    let encrypted = unsafe {
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let out = slice.to_vec();
        let _ = LocalFree(HLOCAL(data_out.pbData as *mut _));
        out
    };
    Ok(b64_encode(&encrypted))
}

/// Descifra un blob base64 creado con `protect`. Nunca entra en pánico si está corrupto.
pub fn unprotect(b64: &str) -> Result<String, String> {
    let mut cipher = b64_decode(b64.trim()).ok_or_else(|| "base64 inválido".to_string())?;
    if cipher.is_empty() {
        return Err("blob vacío".to_string());
    }
    let mut entropy_bytes = DPAPI_ENTROPY.to_vec();
    let data_in = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_mut_ptr(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &data_in,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
        .map_err(|_| "DPAPI unprotect falló".to_string())?;
    }
    let plain = unsafe {
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let out = slice.to_vec();
        // Limpiar buffer nativo antes de liberarlo.
        std::ptr::write_bytes(data_out.pbData, 0, data_out.cbData as usize);
        let _ = LocalFree(HLOCAL(data_out.pbData as *mut _));
        out
    };
    String::from_utf8(plain).map_err(|_| "UTF-8 inválido".to_string())
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { B64_TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (i, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let is_last = (i + 1) * 4 == bytes.len();
        let a = b64_val(chunk[0])? as u32;
        let b = b64_val(chunk[1])? as u32;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        if (pad2 || pad3) && !is_last {
            return None;
        }
        if pad2 && !pad3 {
            return None;
        }
        let c = if pad2 { 0 } else { b64_val(chunk[2])? as u32 };
        let d = if pad3 { 0 } else { b64_val(chunk[3])? as u32 };
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Errores de envío y mensajes traducidos (nunca incluyen el token)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscordError {
    /// Precheck local: el archivo supera el límite configurado en Ajustes.
    TooLarge { file_bytes: u64, limit_mb: u32 },
    /// El servidor de Discord respondió que el archivo es demasiado grande (p. ej. 413 / 40005).
    RejectedTooLarge { file_bytes: u64 },
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited { retry_after_secs: u64 },
    NoInternet,
    ConnectionInterrupted,
    NetworkError(u32),
    Timeout,
    TlsError,
    RedirectBlocked,
    Canceled,
    UncertainDelivery,
    ServerError(u32),
    Io(String),
}

impl DiscordError {
    pub fn user_message(&self) -> String {
        match self {
            DiscordError::TooLarge { file_bytes, limit_mb } => {
                let x = format!("{:.1}", *file_bytes as f64 / 1_048_576.0);
                let y = *limit_mb;
                trf!(
                    "Este clip pesa {x} MB y el límite es {y} MB.",
                    "This clip is {x} MB and the limit is {y} MB.",
                    "Este clipe tem {x} MB e o limite é {y} MB."
                )
            }
            DiscordError::RejectedTooLarge { file_bytes } => {
                let x = format!("{:.1}", *file_bytes as f64 / 1_048_576.0);
                trf!(
                    "Discord rechazó el clip por tamaño ({x} MB): el límite de este servidor es menor al configurado en Ajustes.",
                    "Discord rejected the clip for size ({x} MB): this server's limit is lower than the one set in Settings.",
                    "O Discord rejeitou o clipe por tamanho ({x} MB): o limite deste servidor é menor que o configurado em Ajustes."
                )
            }
            DiscordError::Unauthorized => tr!(
                "El webhook no es válido o fue revocado (401).",
                "The webhook is invalid or was revoked (401).",
                "O webhook não é válido ou foi revogado (401)."
            )
            .into(),
            DiscordError::Forbidden => tr!(
                "Sin permisos para enviar a este webhook (403).",
                "No permission to post to this webhook (403).",
                "Sem permissão para enviar para este webhook (403)."
            )
            .into(),
            DiscordError::NotFound => tr!(
                "El webhook no existe o fue eliminado (404).",
                "The webhook doesn't exist or was deleted (404).",
                "O webhook não existe ou foi excluído (404)."
            )
            .into(),
            DiscordError::RateLimited { retry_after_secs } => {
                let s = (*retry_after_secs).max(1);
                trf!(
                    "Discord pidió esperar {s} s antes de volver a enviar (429).",
                    "Discord asked to wait {s} s before sending again (429).",
                    "O Discord pediu para esperar {s} s antes de enviar novamente (429)."
                )
            }
            DiscordError::NoInternet => tr!(
                "Sin conexión a internet.",
                "No internet connection.",
                "Sem conexão com a internet."
            )
            .into(),
            DiscordError::ConnectionInterrupted => tr!(
                "Se cortó la conexión durante el envío. Si el clip es pesado, puede superar el límite del servidor.",
                "The connection was interrupted while sending. If the clip is large, it may exceed the server's limit.",
                "A conexão foi interrompida durante o envio. Se o clipe for pesado, pode exceder o limite do servidor."
            )
            .into(),
            DiscordError::NetworkError(code) => trf!(
                "Error de red al enviar a Discord ({code}).",
                "Network error while sending to Discord ({code}).",
                "Erro de rede ao enviar ao Discord ({code})."
            ),
            DiscordError::Timeout => tr!(
                "Se agotó el tiempo de espera al conectar con Discord.",
                "Timed out while connecting to Discord.",
                "Tempo esgotado ao conectar ao Discord."
            )
            .into(),
            DiscordError::TlsError => tr!(
                "Error de conexión segura (TLS) con Discord.",
                "Secure connection (TLS) error with Discord.",
                "Erro de conexão segura (TLS) com o Discord."
            )
            .into(),
            DiscordError::RedirectBlocked => tr!(
                "Discord devolvió una redirección bloqueada por seguridad.",
                "Discord returned a redirect that was blocked for security.",
                "O Discord retornou um redirecionamento bloqueado por segurança."
            )
            .into(),
            DiscordError::Canceled => tr!(
                "Envío cancelado.",
                "Sending canceled.",
                "Envio cancelado."
            )
            .into(),
            DiscordError::UncertainDelivery => tr!(
                "Puede que haya llegado; revisá el canal.",
                "It may have arrived; check the channel.",
                "Pode ter chegado; verifique o canal."
            )
            .into(),
            DiscordError::ServerError(code) => trf!(
                "Discord devolvió un error ({code}).",
                "Discord returned an error ({code}).",
                "O Discord retornou um erro ({code})."
            ),
            DiscordError::Io(detail) => trf!(
                "No se pudo leer el archivo del clip: {detail}",
                "Couldn't read the clip file: {detail}",
                "Não foi possível ler o arquivo do clipe: {detail}"
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Construcción multipart y sanitización de nombre de archivo
// ---------------------------------------------------------------------------

/// Limpia el nombre de archivo para Content-Disposition (sin comillas, saltos de línea ni rutas).
pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|&c| !c.is_control() && c != '"' && c != '\\' && c != '/' && c != ';')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "clip.mp4".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Genera un boundary único sin depender de crates externos.
fn make_boundary() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    format!("----ClippyBoundary{pid:x}{nanos:x}")
}

/// Arma el prefijo y sufijo del cuerpo `multipart/form-data`.
/// Incluye siempre `"allowed_mentions":{"parse":[]}` para impedir menciones incluso con `@everyone.mp4`.
pub fn build_multipart_framing(boundary: &str, filename: &str) -> (Vec<u8>, Vec<u8>) {
    let safe_name = sanitize_filename(filename);
    let content_type = if safe_name.to_ascii_lowercase().ends_with(".mp4") {
        "video/mp4"
    } else {
        "application/octet-stream"
    };
    let payload_json = r#"{"allowed_mentions":{"parse":[]}}"#;
    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload_json}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"{safe_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
    );
    let suffix = format!("\r\n--{boundary}--\r\n");
    (prefix.into_bytes(), suffix.into_bytes())
}

/// Arma el JSON para el botón "Probar webhook": mensaje corto, sin archivo ni menciones.
pub fn build_test_payload() -> Vec<u8> {
    let msg = tr!(
        "ClipEz: webhook conectado correctamente.",
        "ClipEz: webhook connected successfully.",
        "ClipEz: webhook conectado com sucesso."
    );
    serde_json::json!({
        "content": msg,
        "allowed_mentions": { "parse": [] }
    })
    .to_string()
    .into_bytes()
}

// ---------------------------------------------------------------------------
// Cliente WinHTTP (streaming, sin redirecciones, sin reintentos automáticos)
// ---------------------------------------------------------------------------

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Timeouts {
    resolve: i32,
    connect: i32,
    send: i32,
    receive: i32,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            resolve: TIMEOUT_RESOLVE_MS,
            connect: TIMEOUT_CONNECT_MS,
            send: TIMEOUT_SEND_MS,
            receive: TIMEOUT_RECEIVE_MS,
        }
    }
}

/// Envía un archivo de clip al webhook en streaming (bloques de 64 KiB).
/// Chequea el límite antes de abrir conexión y nunca modifica el archivo local.
pub fn upload_file(
    url: &WebhookUrl,
    path: &Path,
    limit_mb: u32,
    progress: &UploadProgress,
) -> Result<(), DiscordError> {
    upload_file_with_timeouts(url, path, limit_mb, progress, Timeouts::default())
}

fn upload_file_with_timeouts(
    url: &WebhookUrl,
    path: &Path,
    limit_mb: u32,
    progress: &UploadProgress,
    timeouts: Timeouts,
) -> Result<(), DiscordError> {
    let meta = std::fs::metadata(path).map_err(|e| DiscordError::Io(e.to_string()))?;
    let file_len = meta.len();
    if file_len > limit_bytes(limit_mb) {
        return Err(DiscordError::TooLarge { file_bytes: file_len, limit_mb });
    }
    let mut file = File::open(path).map_err(|e| DiscordError::Io(e.to_string()))?;
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip.mp4".to_string());
    let boundary = make_boundary();
    let (prefix, suffix) = build_multipart_framing(&boundary, &filename);
    let total_len = (prefix.len() as u64)
        .saturating_add(file_len)
        .saturating_add(suffix.len() as u64);
    progress.total.store(total_len, Ordering::Relaxed);
    progress.sent.store(0, Ordering::Relaxed);
    progress.stage.store(STAGE_SENDING, Ordering::Release);

    if progress.cancel.load(Ordering::Acquire) {
        return Err(DiscordError::Canceled);
    }

    let content_type_hdr = format!("Content-Type: multipart/form-data; boundary={boundary}\r\n");
    let result = send_post_streaming(
        url,
        &content_type_hdr,
        total_len,
        timeouts,
        progress,
        |write_chunk| {
            write_chunk(&prefix)?;
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut remaining = file_len;
            while remaining > 0 {
                if progress.cancel.load(Ordering::Acquire) {
                    return Err(DiscordError::Canceled);
                }
                let want = (remaining as usize).min(buf.len());
                let n = file.read(&mut buf[..want]).map_err(|e| DiscordError::Io(e.to_string()))?;
                if n == 0 {
                    return Err(DiscordError::Io("fin de archivo inesperado".into()));
                }
                write_chunk(&buf[..n])?;
                remaining -= n as u64;
            }
            if progress.cancel.load(Ordering::Acquire) {
                return Err(DiscordError::Canceled);
            }
            write_chunk(&suffix)?;
            Ok(())
        },
        Some((file_len, limit_mb)),
    );

    match &result {
        Ok(()) => crate::log::log("discord: clip enviado correctamente"),
        Err(e) => crate::log::log(&format!("discord: envío finalizado con estado {e:?}")),
    }
    result
}

/// Envía un mensaje corto de prueba sin archivo ni menciones (Cambio C).
pub fn test_webhook(url: &WebhookUrl) -> Result<(), DiscordError> {
    test_webhook_with_timeouts(url, Timeouts::default())
}

fn test_webhook_with_timeouts(url: &WebhookUrl, timeouts: Timeouts) -> Result<(), DiscordError> {
    let body = build_test_payload();
    let progress = UploadProgress::new(body.len() as u64);
    let result = send_post_streaming(
        url,
        "Content-Type: application/json\r\n",
        body.len() as u64,
        timeouts,
        &progress,
        |write_chunk| write_chunk(&body),
        None,
    );
    match &result {
        Ok(()) => crate::log::log("discord: prueba de webhook OK"),
        Err(e) => crate::log::log(&format!("discord: prueba de webhook falló ({e:?})")),
    }
    result
}

/// Ejecuta un POST WinHTTP en streaming sin redirecciones ni reintentos automáticos.
/// Todos los handles viven y se cierran únicamente en este hilo (Cambio B).
fn send_post_streaming<F>(
    url: &WebhookUrl,
    content_type_header: &str,
    total_len: u64,
    timeouts: Timeouts,
    progress: &UploadProgress,
    mut body_writer: F,
    file_ctx: Option<(u64, u32)>,
) -> Result<(), DiscordError>
where
    F: FnMut(&mut dyn FnMut(&[u8]) -> Result<(), DiscordError>) -> Result<(), DiscordError>,
{
    let total_u32 = u32::try_from(total_len).map_err(|_| {
        let (fb, lm) = file_ctx.unwrap_or((total_len, DEFAULT_LIMIT_MB));
        DiscordError::TooLarge { file_bytes: fb, limit_mb: lm }
    })?;

    unsafe {
        let session = Handle(WinHttpOpen(
            w!("Clippy-Discord"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(map_winhttp_error(GetLastError().0));
        }

        let conn = Handle(WinHttpConnect(session.0, &HSTRING::from(url.host.as_str()), url.port, 0));
        if conn.0.is_null() {
            return Err(map_winhttp_error(GetLastError().0));
        }

        let flags = if url.https { WINHTTP_FLAG_SECURE } else { Default::default() };
        let req = Handle(WinHttpOpenRequest(
            conn.0,
            w!("POST"),
            &HSTRING::from(url.path.as_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ));
        if req.0.is_null() {
            return Err(map_winhttp_error(GetLastError().0));
        }

        // Timeouts (resolve, connect, send, receive) — Cambio B.
        WinHttpSetTimeouts(req.0, timeouts.resolve, timeouts.connect, timeouts.send, timeouts.receive)
            .map_err(|_| map_winhttp_error(GetLastError().0))?;

        // Prohibir cualquier redirección (nunca seguir Location a otro host ni al mismo).
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        WinHttpSetOption(Some(req.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy.to_ne_bytes()))
            .map_err(|_| map_winhttp_error(GetLastError().0))?;

        if progress.cancel.load(Ordering::Acquire) {
            return Err(DiscordError::Canceled);
        }

        let headers: Vec<u16> = format!("{content_type_header}Accept: application/json\r\n")
            .encode_utf16()
            .collect();
        WinHttpSendRequest(req.0, Some(&headers), None, 0, total_u32, 0)
            .map_err(|_| map_winhttp_error(GetLastError().0))?;

        // Envío del cuerpo en bloques, chequeando cancelación entre cada bloque.
        let mut writer = |chunk: &[u8]| -> Result<(), DiscordError> {
            let mut offset = 0;
            while offset < chunk.len() {
                if progress.cancel.load(Ordering::Acquire) {
                    return Err(DiscordError::Canceled);
                }
                let mut written = 0u32;
                let part = &chunk[offset..];
                let sent_so_far = progress.sent.load(Ordering::Relaxed);
                WinHttpWriteData(req.0, Some(part.as_ptr() as *const _), part.len() as u32, &mut written).map_err(|_| {
                    map_post_body_winhttp_error(GetLastError().0, sent_so_far)
                })?;
                if written == 0 {
                    return Err(map_post_body_winhttp_error(GetLastError().0, sent_so_far));
                }
                offset += written as usize;
                progress.sent.fetch_add(written as u64, Ordering::Relaxed);
            }
            Ok(())
        };
        if let Err(write_err) = body_writer(&mut writer) {
            // Cancelación pedida durante el envío: devolver Canceled sin sonda ni espera.
            if progress.cancel.load(Ordering::Acquire) {
                return Err(DiscordError::Canceled);
            }
            // Cancelación del usuario o error de lectura del archivo local: no hay respuesta que interpretar.
            if matches!(write_err, DiscordError::Canceled | DiscordError::Io(_)) {
                return Err(write_err);
            }
            // La escritura falló a mitad de la subida (p. ej. el servidor respondió 413 y cortó la conexión
            // antes de recibir todo el cuerpo). Antes de informar un error de red, intentar leer la respuesta
            // HTTP que el servidor ya haya enviado y mapear su código real (413/40005, 401, 403, 404, 429...).
            // Para la sonda pedimos un timeout de recepción corto: si el servidor dejó de leer y no responde,
            // no queremos quedarnos esperando el receive completo (60 s por defecto) por un estado que no existe.
            // Ojo (medido): Windows congela el timeout de recepción al momento del SendRequest y acá lo
            // ignora (también con WINHTTP_OPTION_RECEIVE_TIMEOUT); el ajuste es best-effort para versiones
            // que lo respeten. En la práctica el camino ya es rápido: con el cuerpo incompleto el fallo de
            // escritura llega por corte del servidor (sonda instantánea) o con respuesta temprana (413),
            // y sin cuerpo pendiente ReceiveResponse respeta el timeout configurado.
            let probe_receive = timeouts.receive.min(TIMEOUT_PROBE_RECEIVE_MS);
            // Si el ajuste falla seguimos con el timeout original: la sonda puede demorar más, pero el
            // error final no cambia. En tests avisamos por stderr para no perder el detalle en silencio.
            if WinHttpSetTimeouts(req.0, timeouts.resolve, timeouts.connect, timeouts.send, probe_receive).is_err() {
                #[cfg(test)]
                eprintln!("discord: no se pudo reducir el timeout de recepción de la sonda de error");
            }
            let probe_status = read_status_if_available(req.0);
            if let Some(status) = probe_status {
                // La sonda obtuvo un estado HTTP real (413/401/403/429...): mapearlo aunque se haya
                // pedido cancelación, es mejor diagnóstico que un genérico "cancelado". Antes de leer
                // cabeceras y cuerpo restauramos los timeouts originales para no truncar el cuerpo.
                let _ = WinHttpSetTimeouts(req.0, timeouts.resolve, timeouts.connect, timeouts.send, timeouts.receive);
                let retry_hdr = query_header_string(req.0, "Retry-After");
                let resp_body = read_response_body(req.0);
                return map_http_status(status, retry_hdr.as_deref(), &resp_body, file_ctx);
            }
            // Sin respuesta del servidor: si la cancelación llegó durante la sonda, devolver Canceled.
            if progress.cancel.load(Ordering::Acquire) {
                return Err(DiscordError::Canceled);
            }
            return Err(write_err);
        }

        // Cuerpo enviado completo: pasamos a esperar respuesta (Cambio A).
        // A partir de acá, cualquier fallo o cancelación tardía devuelve UncertainDelivery.
        progress.stage.store(STAGE_WAITING_RESPONSE, Ordering::Release);
        if progress.cancel.load(Ordering::Acquire) {
            return Err(DiscordError::UncertainDelivery);
        }

        if WinHttpReceiveResponse(req.0, std::ptr::null_mut()).is_err() {
            return Err(DiscordError::UncertainDelivery);
        }

        let mut status = 0u32;
        let mut len = 4u32;
        let mut idx = 0u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            &mut idx,
        )
        .is_err()
        {
            return Err(DiscordError::UncertainDelivery);
        }

        let retry_hdr = query_header_string(req.0, "Retry-After");
        let resp_body = read_response_body(req.0);

        map_http_status(status, retry_hdr.as_deref(), &resp_body, file_ctx)
    }
}

/// Tras un fallo de escritura a mitad de la subida, intenta recibir la respuesta HTTP del servidor.
/// Devuelve el código de estado solo si se pudo leer una respuesta HTTP válida (estado >= 100).
unsafe fn read_status_if_available(req: *mut core::ffi::c_void) -> Option<u32> {
    if WinHttpReceiveResponse(req, std::ptr::null_mut()).is_err() {
        return None;
    }
    let mut status = 0u32;
    let mut len = 4u32;
    let mut idx = 0u32;
    WinHttpQueryHeaders(
        req,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        PCWSTR::null(),
        Some(&mut status as *mut u32 as *mut _),
        &mut len,
        &mut idx,
    )
    .ok()?;
    (status >= 100).then_some(status)
}

unsafe fn query_header_string(req: *mut core::ffi::c_void, name: &str) -> Option<String> {
    let hname = HSTRING::from(name);
    let mut len = 0u32;
    let mut idx = 0u32;
    let _ = WinHttpQueryHeaders(req, WINHTTP_QUERY_CUSTOM, &hname, None, &mut len, &mut idx);
    if len == 0 || len > 4096 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2)];
    idx = 0;
    WinHttpQueryHeaders(
        req,
        WINHTTP_QUERY_CUSTOM,
        &hname,
        Some(buf.as_mut_ptr() as *mut _),
        &mut len,
        &mut idx,
    )
    .ok()?;
    let chars = (len as usize) / 2;
    Some(String::from_utf16_lossy(&buf[..chars.min(buf.len())]).trim().to_string())
}

unsafe fn read_response_body(req: *mut core::ffi::c_void) -> Vec<u8> {
    const MAX_RESP: usize = 64 * 1024;
    let mut out = Vec::new();
    loop {
        let mut avail = 0u32;
        if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
            break;
        }
        let want = (avail as usize).min(MAX_RESP.saturating_sub(out.len()));
        if want == 0 {
            break;
        }
        let start = out.len();
        out.resize(start + want, 0);
        let mut read = 0u32;
        if WinHttpReadData(req, out[start..].as_mut_ptr() as *mut _, want as u32, &mut read).is_err() {
            out.truncate(start);
            break;
        }
        out.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }
    out
}

/// Tras empezar a mandar el cuerpo del POST, 12152 (respuesta inválida del servidor) suele ser entrega incierta.
fn map_post_body_winhttp_error(code: u32, body_bytes_sent: u64) -> DiscordError {
    if body_bytes_sent > 0 && code == 12_152 {
        return DiscordError::UncertainDelivery;
    }
    map_winhttp_error(code)
}

fn map_winhttp_error(code: u32) -> DiscordError {
    match code {
        12002 => DiscordError::Timeout,
        12007 | 12029 => DiscordError::NoInternet,
        12030 => DiscordError::ConnectionInterrupted,
        12037 | 12038 | 12044 | 12045 | 12175 => DiscordError::TlsError,
        _ => DiscordError::NetworkError(code),
    }
}

fn map_http_status(
    status: u32,
    retry_after_header: Option<&str>,
    body: &[u8],
    file_ctx: Option<(u64, u32)>,
) -> Result<(), DiscordError> {
    match status {
        200 | 204 => Ok(()),
        300..=399 => Err(DiscordError::RedirectBlocked),
        401 => Err(DiscordError::Unauthorized),
        403 => Err(DiscordError::Forbidden),
        404 => Err(DiscordError::NotFound),
        413 => {
            let fb = file_ctx.map(|(b, _)| b).unwrap_or(0);
            Err(DiscordError::RejectedTooLarge { file_bytes: fb })
        }
        429 => {
            let secs = parse_retry_after(body, retry_after_header).unwrap_or(5);
            Err(DiscordError::RateLimited { retry_after_secs: secs })
        }
        _ => {
            // Discord puede devolver error JSON 40005 ("Request entity too large") con 400/413.
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) {
                if v.get("code").and_then(|c| c.as_u64()) == Some(40005) {
                    let fb = file_ctx.map(|(b, _)| b).unwrap_or(0);
                    return Err(DiscordError::RejectedTooLarge { file_bytes: fb });
                }
            }
            Err(DiscordError::ServerError(status))
        }
    }
}

/// Extrae el tiempo de espera en segundos (redondeado hacia arriba) del JSON `retry_after` o header `Retry-After`.
fn parse_retry_after(body: &[u8], header: Option<&str>) -> Option<u64> {
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) {
        if let Some(f) = v.get("retry_after").and_then(|r| r.as_f64()) {
            if f.is_finite() && f > 0.0 {
                return Some(f.ceil() as u64);
            }
        }
    }
    if let Some(h) = header {
        if let Ok(f) = h.trim().parse::<f64>() {
            if f.is_finite() && f > 0.0 {
                return Some(f.ceil() as u64);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tests unitarios y contra servidor HTTP local (TcpListener, nunca Discord real)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::time::Duration;

    const SAMPLE_TOKEN: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_secretToken";
    const SAMPLE_ID: &str = "123456789012345678";

    fn sample_url(host: &str) -> String {
        format!("https://{host}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}")
    }

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("clippy-discord-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, Vec<(String, String)>, Vec<u8>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let mut headers = Vec::new();
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vv = v.trim().to_string();
                if kl == "content-length" {
                    content_len = vv.parse().unwrap_or(0);
                }
                headers.push((kl, vv));
            }
        }
        let mut body = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        (req_line, headers, body)
    }

    fn spawn_single_response(response: &'static str) -> (WebhookUrl, Arc<AtomicUsize>, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            hits_c.fetch_add(1, Ordering::SeqCst);
            let (_line, _hdrs, body) = read_http_request(&mut stream);
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            body
        });
        let url = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        (url, hits, handle)
    }

    #[test]
    fn url_validation_and_host_rewrite() {
        for host in ALLOWED_HOSTS {
            let parsed = WebhookUrl::parse(&sample_url(host)).unwrap();
            assert_eq!(parsed.host(), "discord.com", "host {host} must rewrite to discord.com");
        }
        let v10 = WebhookUrl::parse(&format!(
            "https://ptb.discord.com:443/api/v10/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        assert_eq!(v10.host(), "discord.com");

        // Rechazos obligatorios
        assert_eq!(WebhookUrl::parse(""), Err(UrlError::Empty));
        assert_eq!(WebhookUrl::parse(&format!("http://discord.com/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}")), Err(UrlError::NotHttps));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com.evil.tld/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}")), Err(UrlError::InvalidHost));
        assert_eq!(WebhookUrl::parse(&format!("https://user:pass@discord.com/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}")), Err(UrlError::InvalidHost));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com:8443/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}")), Err(UrlError::InvalidPort));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com/api/webhooks/{SAMPLE_ID}/short")), Err(UrlError::InvalidPath));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com/api/webhooks/12345/{SAMPLE_TOKEN}")), Err(UrlError::InvalidPath));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}%2fextra")), Err(UrlError::UnsafeChars));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com/api/webhooks/../{SAMPLE_ID}/{SAMPLE_TOKEN}")), Err(UrlError::UnsafeChars));
        assert_eq!(WebhookUrl::parse(&format!("https://discord.com/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}#frag")), Err(UrlError::UnsafeChars));
    }

    #[test]
    fn url_parse_non_ascii_prefix_does_not_panic() {
        assert_eq!(WebhookUrl::parse("webhook→abc"), Err(UrlError::NotHttps));
    }

    #[test]
    fn export_size_cap_mb_steps() {
        assert_eq!(export_size_cap_mb(limit_bytes(20)), None);
        assert_eq!(export_size_cap_mb(limit_bytes(20) + 1), Some(20));
        assert_eq!(export_size_cap_mb(45 * 1024 * 1024), Some(20));
        assert_eq!(export_size_cap_mb(55 * 1024 * 1024), Some(50));
        assert_eq!(export_size_cap_mb(105 * 1024 * 1024), Some(100));
    }

    #[test]
    fn url_redaction_never_leaks_token() {
        let u = WebhookUrl::parse(&sample_url("canary.discord.com")).unwrap();
        let dbg = format!("{u:?}");
        let disp = format!("{u}");
        let mask = u.masked();
        for s in [&dbg, &disp, &mask] {
            assert!(!s.contains(SAMPLE_TOKEN), "token leaked in: {s}");
            assert!(s.contains(SAMPLE_ID));
            assert!(s.contains("discord.com"));
        }
    }

    #[test]
    fn post_body_winhttp_error_after_body_started_is_uncertain_delivery() {
        assert_eq!(map_post_body_winhttp_error(12_152, 1), DiscordError::UncertainDelivery);
        assert_eq!(map_post_body_winhttp_error(12_030, 512), DiscordError::ConnectionInterrupted);
        assert_eq!(map_post_body_winhttp_error(12_152, 0), DiscordError::NetworkError(12_152));
    }

    #[test]
    fn dpapi_roundtrip_and_corrupt_blob() {
        let raw = sample_url("discord.com");
        let enc = protect(&raw).unwrap();
        assert!(!enc.contains(SAMPLE_TOKEN), "plaintext token must not appear in DPAPI blob");
        let dec = unprotect(&enc).unwrap();
        assert_eq!(dec, raw);

        // Blob alterado / corrupto falla sin entrar en pánico.
        let mut tampered = enc.into_bytes();
        tampered[0] = if tampered[0] == b'A' { b'B' } else { b'A' };
        let tampered_str = String::from_utf8(tampered).unwrap();
        assert!(unprotect(&tampered_str).is_err());
        assert!(unprotect("not-valid-base64!!!").is_err());
        assert!(unprotect("").is_err());
    }

    /// Separa un cuerpo `multipart/form-data` en partes usando el boundary del `Content-Type` recibido.
    fn parse_multipart(content_type: &str, body: &[u8]) -> Vec<(Vec<String>, Vec<u8>)> {
        let boundary = content_type
            .split(';')
            .map(str::trim)
            .find_map(|p| p.strip_prefix("boundary="))
            .expect("Content-Type must carry a boundary")
            .trim_matches('"')
            .to_string();
        let delim = format!("--{boundary}").into_bytes();
        let mut positions = Vec::new();
        let mut i = 0;
        while i + delim.len() <= body.len() {
            if &body[i..i + delim.len()] == delim.as_slice() {
                positions.push(i);
                i += delim.len();
            } else {
                i += 1;
            }
        }
        let mut parts = Vec::new();
        for (k, &pos) in positions.iter().enumerate() {
            let after = pos + delim.len();
            if body[after..].starts_with(b"--") {
                break; // delimitador de cierre
            }
            assert!(body[after..].starts_with(b"\r\n"), "delimiter must be followed by CRLF");
            let seg_start = after + 2;
            let seg_end = positions.get(k + 1).copied().unwrap_or(body.len());
            let mut seg = &body[seg_start..seg_end];
            if seg.ends_with(b"\r\n") {
                seg = &seg[..seg.len() - 2];
            }
            let split = seg
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .expect("part must have a header/body separator");
            let header_text = String::from_utf8(seg[..split].to_vec()).unwrap();
            let headers: Vec<String> = header_text.split("\r\n").map(str::to_string).collect();
            parts.push((headers, seg[split + 4..].to_vec()));
        }
        parts
    }

    fn part_name(headers: &[String]) -> Option<String> {
        let cd = headers.iter().find(|h| {
            h.split_once(':').is_some_and(|(k, _)| k.eq_ignore_ascii_case("Content-Disposition"))
        })?;
        cd.split(';')
            .map(str::trim)
            .find_map(|p| p.strip_prefix("name="))
            .map(|v| v.trim_matches('"').to_string())
    }

    #[test]
    fn multipart_has_empty_allowed_mentions_and_safe_everyone_filename() {
        // El servidor local recibe el POST real y devuelve el cuerpo y las cabeceras tal cual llegaron.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (_line, hdrs, body) = read_http_request(&mut stream);
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.flush();
            (hdrs, body)
        });
        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let f = temp_file("@everyone.mp4", b"fake-mp4-bytes-for-multipart");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Ok(()));
        let (hdrs, body) = h.join().unwrap();

        let content_type = hdrs
            .iter()
            .find(|(k, _)| k == "content-type")
            .map(|(_, v)| v.clone())
            .expect("request must carry Content-Type");
        assert!(content_type.starts_with("multipart/form-data"), "{content_type}");

        let parts = parse_multipart(&content_type, &body);
        assert_eq!(parts.len(), 2, "multipart body must contain exactly 2 parts");
        for (headers, _) in &parts {
            for line in headers {
                assert!(
                    !line.starts_with(' ') && !line.starts_with('\t'),
                    "header line must not start with whitespace: {line:?}"
                );
                assert!(line.contains(':'), "malformed header line: {line:?}");
            }
        }
        assert_eq!(part_name(&parts[0].0).as_deref(), Some("payload_json"));
        assert_eq!(part_name(&parts[1].0).as_deref(), Some("files[0]"));

        let json: serde_json::Value =
            serde_json::from_slice(&parts[0].1).expect("payload_json part must be valid JSON");
        assert_eq!(json["allowed_mentions"], serde_json::json!({ "parse": [] }));
        assert!(json.get("content").is_none(), "no text content that could mention anyone");

        let file_cd = parts[1].0.iter().find(|l| l.starts_with("Content-Disposition")).unwrap();
        assert!(file_cd.contains(r#"filename="@everyone.mp4""#), "{file_cd}");
        assert_eq!(parts[1].1, b"fake-mp4-bytes-for-multipart");
        let _ = std::fs::remove_file(&f);

        // Escape seguro de comillas y saltos de línea en filename.
        let cleaned = sanitize_filename("bad\"name\r\n/\\;clip.mp4");
        assert!(!cleaned.contains('"'));
        assert!(!cleaned.contains('\r'));
        assert!(!cleaned.contains('\n'));
    }

    #[test]
    fn local_http_status_responses() {
        let f = temp_file("status.mp4", b"fake-mp4-data");

        // 204 No Content
        let (u, hits, h) = spawn_single_response("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        let p = UploadProgress::new(0);
        assert_eq!(upload_file(&u, &f, 20, &p), Ok(()));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let body = h.join().unwrap();
        assert!(String::from_utf8_lossy(&body).contains(r#"{"allowed_mentions":{"parse":[]}}"#));

        // 200 OK
        let (u, _, h) = spawn_single_response("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Ok(()));
        let _ = h.join();

        // 401
        let (u, _, h) = spawn_single_response("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Err(DiscordError::Unauthorized));
        let _ = h.join();

        // 403
        let (u, _, h) = spawn_single_response("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Err(DiscordError::Forbidden));
        let _ = h.join();

        // 404
        let (u, _, h) = spawn_single_response("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Err(DiscordError::NotFound));
        let _ = h.join();

        // 413 ordenado: cuerpo recibido por completo, respuesta 413 y cierre limpio.
        let (u, hits_413, h) = spawn_single_response("HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(
            upload_file(&u, &f, 50, &UploadProgress::new(0)),
            Err(DiscordError::RejectedTooLarge { file_bytes: 13 })
        );
        assert_eq!(hits_413.load(Ordering::SeqCst), 1);
        let _ = h.join();

        // 429 con JSON retry_after (y sin reintento automático)
        let (u, hits, h) = spawn_single_response(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: 21\r\n\r\n{\"retry_after\": 2.34}",
        );
        assert_eq!(
            upload_file(&u, &f, 20, &UploadProgress::new(0)),
            Err(DiscordError::RateLimited { retry_after_secs: 3 })
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "must never auto-retry 429");
        let _ = h.join();

        // 429 con header Retry-After
        let (u, _, h) = spawn_single_response(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\nContent-Length: 0\r\n\r\n",
        );
        assert_eq!(
            upload_file(&u, &f, 20, &UploadProgress::new(0)),
            Err(DiscordError::RateLimited { retry_after_secs: 7 })
        );
        let _ = h.join();

        // 500
        let (u, hits, h) = spawn_single_response("HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Err(DiscordError::ServerError(500)));
        assert_eq!(hits.load(Ordering::SeqCst), 1, "must never auto-retry 500");
        let _ = h.join();

        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn redirect_302_is_blocked_and_target_receives_zero_connections() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_port = target.local_addr().unwrap().port();

        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let first_port = first.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut stream, _) = first.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/steal\r\nContent-Length: 0\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{first_port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let f = temp_file("redir.mp4", b"data");
        assert_eq!(upload_file(&u, &f, 20, &UploadProgress::new(0)), Err(DiscordError::RedirectBlocked));
        let _ = h.join();

        // El segundo servidor no debe haber recibido ninguna conexión.
        assert!(target.accept().is_err(), "redirect target must receive 0 connections");
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn change_a_post_body_failure_is_uncertain_delivery_and_never_retries() {
        // El servidor lee el cuerpo completo y luego corta la conexión sin responder.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let h = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            hits_c.fetch_add(1, Ordering::SeqCst);
            let _ = read_http_request(&mut stream);
            // El cliente tiene que terminar de escribir y pasar a esperar la respuesta.
            // Si el corte llega en la última escritura, WinHTTP falla antes de ese cambio de etapa.
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(stream); // cierra sin enviar respuesta HTTP
        });

        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let f = temp_file("uncertain.mp4", b"payload-bytes");
        let progress = UploadProgress::new(0);
        let res = upload_file(&u, &f, 20, &progress);
        assert_eq!(res, Err(DiscordError::UncertainDelivery));
        assert!(progress.is_waiting_response());
        assert_eq!(hits.load(Ordering::SeqCst), 1, "must send exactly 1 POST, never retry");
        assert!(DiscordError::UncertainDelivery.user_message().contains("Puede que haya llegado"));
        let _ = h.join();
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn change_b_cancel_between_chunks_and_timeout() {
        // 1. Cancelación entre bloques con archivo grande (4 MiB) y servidor lento.
        let data = vec![0x5Au8; 4 * 1024 * 1024];
        let f = temp_file("cancel_big.mp4", &data);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 16 * 1024];
                // Drena lento hasta que el cliente cierra: ninguna escritura queda trabada.
                while matches!(stream.read(&mut buf), Ok(n) if n > 0) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let progress = Arc::new(UploadProgress::new(0));
        let p2 = progress.clone();
        let canceler = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while p2.sent.load(Ordering::Relaxed) <= CHUNK_SIZE as u64
                && start.elapsed() < Duration::from_secs(5)
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            p2.request_cancel();
        });
        let res = upload_file(&u, &f, 20, &progress);
        assert_eq!(res, Err(DiscordError::Canceled));
        assert!(!progress.is_waiting_response());
        let sent = progress.sent.load(Ordering::Relaxed);
        assert!(sent > 0 && sent < progress.total.load(Ordering::Relaxed));
        let _ = canceler.join();
        let _ = srv.join();
        let _ = std::fs::remove_file(&f);

        // 2. Timeout cuando el servidor acepta pero no contesta.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv2 = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = read_http_request(&mut stream);
                std::thread::sleep(Duration::from_millis(800));
            }
        });
        let u2 = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let f2 = temp_file("timeout.mp4", b"tiny");
        let fast = Timeouts { resolve: 500, connect: 500, send: 500, receive: 250 };
        let res2 = upload_file_with_timeouts(&u2, &f2, 20, &UploadProgress::new(0), fast);
        // El cuerpo ya se envió, así que el timeout en receive responde UncertainDelivery (Cambio A).
        assert_eq!(res2, Err(DiscordError::UncertainDelivery));
        let _ = srv2.join();
        let _ = std::fs::remove_file(&f2);
    }

    #[test]
    fn change_c_test_webhook_sends_short_json_without_file_or_mentions() {
        let (u, hits, h) = spawn_single_response("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(test_webhook(&u), Ok(()));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let body = h.join().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(v.get("content").and_then(|c| c.as_str()).is_some_and(|s| !s.is_empty()));
        assert_eq!(v["allowed_mentions"]["parse"], serde_json::json!([]));
        assert!(!String::from_utf8_lossy(&body).contains("files[0]"));
    }

    #[test]
    fn streaming_multimegabyte_byte_exact_and_file_immutable() {
        let mut payload = vec![0u8; 2 * 1024 * 1024 + 12345];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 31) & 0xFF) as u8;
        }
        let f = temp_file("@everyone_stream.mp4", &payload);
        let mtime_before = std::fs::metadata(&f).unwrap().modified().unwrap();

        let (u, _, h) = spawn_single_response("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        let progress = UploadProgress::new(0);
        assert_eq!(upload_file(&u, &f, 20, &progress), Ok(()));
        assert!((progress.fraction() - 1.0).abs() < 1e-6);

        let received = h.join().unwrap();
        assert!(received.windows(payload.len()).any(|w| w == payload.as_slice()), "uploaded bytes must match file byte-for-byte");

        // Inmutabilidad del clip local: mismo contenido y mismo mtime.
        let mtime_after = std::fs::metadata(&f).unwrap().modified().unwrap();
        assert_eq!(mtime_before, mtime_after);
        assert_eq!(std::fs::read(&f).unwrap(), payload);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn early_413_before_body_complete_maps_to_rejected_or_interrupted_not_no_internet() {
        // El servidor lee solo las cabeceras (y algo del cuerpo), responde 413 con JSON 40005 y corta
        // la conexión antes de recibir el resto de un archivo de varios MB.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let h = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            hits_c.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let mut first = [0u8; 1024];
            let _ = reader.read(&mut first);
            let payload = r#"{"code": 40005, "message": "Request entity too large"}"#;
            let resp = format!(
                "HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            // Corta la conexión sin haber recibido el resto del cuerpo.
            drop(reader);
            drop(stream);
        });
        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let data = vec![0x33u8; 8 * 1024 * 1024];
        let f = temp_file("early413.mp4", &data);
        let mtime_before = std::fs::metadata(&f).unwrap().modified().unwrap();
        let progress = UploadProgress::new(0);
        let res = upload_file(&u, &f, 20, &progress);
        let _ = h.join();
        let ok_err = matches!(
            res,
            Err(DiscordError::RejectedTooLarge { file_bytes })
                if file_bytes == data.len() as u64
        ) || matches!(res, Err(DiscordError::ConnectionInterrupted));
        assert!(
            ok_err,
            "early 413 with RST must be RejectedTooLarge or ConnectionInterrupted, got {res:?}"
        );
        assert!(
            !matches!(res, Err(DiscordError::NoInternet) | Ok(())),
            "must never map early 413 to NoInternet or success"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "must send exactly 1 POST, never retry");
        assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), mtime_before);
        assert_eq!(std::fs::read(&f).unwrap(), data);
        let _ = std::fs::remove_file(&f);
    }

    /// Contrato de la sonda con servidor vivo y mudo (proceso real de WinHTTP), medido:
    /// - El servidor acepta, lee la petición completa, y NO responde; a los 4 s cierra.
    /// - La escritura del cuerpo "falla" con un error simulado después de escribirlo completo.
    /// - Contrato observable y verificable: el camino de error termina acotado (por los timeouts
    ///   configurados o por el interior de WinHTTP/cierre del servidor) y JAMÁS queda colgado con
    ///   la conexión viva ni entra en la etapa normal de esperar respuesta (`STAGE_WAITING_RESPONSE`).
    ///   Sin cancelación devuelve el error original de la escritura; con cancel pedida a ~100 ms
    ///   (durante la sonda) devuelve `Canceled`.
    /// - Cota de ~1 s de la sonda (TIMEOUT_PROBE_RECEIVE_MS): es best-effort y NO se puede verificar
    ///   determinísticamente con WinHTTP real: en esta máquina Windows congela el timeout de
    ///   recepción al momento del `SendRequest` y post-envío lo ignora, incluso vía
    ///   `WINHTTP_OPTION_RECEIVE_TIMEOUT` (medido: espera el receive configurado con cuerpo
    ///   completo y ~4 s por su cuenta con cuerpo incompleto). El ajuste queda por si otra versión
    ///   de Windows lo respeta; no puede empeorar el resultado. Los casos reales de producción
    ///   (corte del servidor, 413 temprano) terminan en < ~1 s: ver
    ///   `write_failure_probe_is_bounded_and_cancel_short_circuits` y `early_413_...`.
    #[test]
    fn probe_receive_bound_is_enforced_with_live_mute_server() {
        let timeouts = Timeouts { resolve: 2_000, connect: 2_000, send: 500, receive: 3_000 };
        let write_err = DiscordError::NetworkError(48_879);

        for pedir_cancelacion in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 8 * 1024];
                    // Lee la petición completa y después queda vivo y mudo. El cierre a los 4 s
                    // garantiza que el test no pueda colgarse aunque WinHTTP ignore los timeouts.
                    let _ = stream.read(&mut buf);
                    std::thread::sleep(Duration::from_secs(4));
                    drop(stream);
                }
            });
            let u = WebhookUrl::parse_local_for_test(&format!(
                "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
            ))
            .unwrap();
            let progress = Arc::new(UploadProgress::new(0));

            let canceler = pedir_cancelacion.then(|| {
                let p = progress.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    p.request_cancel();
                })
            });

            let start = std::time::Instant::now();
            let res = send_post_streaming(
                &u,
                "Content-Type: application/json\r\n",
                64,
                timeouts,
                &progress,
                // Escribe el cuerpo completo y recién ahí falla: dispara el camino de error/sonda
                // sin depender del comportamiento interno de WinHTTP con cuerpo incompleto.
                |write_chunk| {
                    write_chunk(&[0u8; 64])?;
                    Err(write_err.clone())
                },
                None,
            );
            let elapsed = start.elapsed();

            // El servidor cierra a los 4 s: aunque WinHTTP ignorara todos los timeouts, acá no
            // puede colgarse. La sonda corta de 1 s, si aplica, baja la espera aún más.
            assert!(
                elapsed < Duration::from_millis(6_000),
                "el camino de error no debe colgarse con el servidor vivo y mudo, tardó {elapsed:?} con {res:?}"
            );
            if pedir_cancelacion {
                assert_eq!(res, Err(DiscordError::Canceled), "cancel pedida a ~100 ms debe ganar sin status del servidor");
            } else {
                assert_eq!(res, Err(write_err.clone()), "sin status ni cancel debe devolver el error de escritura original");
            }
            assert!(!progress.is_waiting_response());
            if let Some(h) = canceler {
                let _ = h.join();
            }
            let _ = srv.join();
        }
    }

    /// Si la sonda obtiene un estado HTTP real, se mapea ese estado aunque se haya pedido
    /// cancelación durante la espera: el diagnóstico concreto (413/401/429...) gana al genérico
    /// `Canceled`. El caso sin estado (cancel durante la sonda → `Canceled`) está en
    /// `probe_receive_bound_is_enforced_with_live_mute_server`.
    #[test]
    fn probe_status_beats_cancel_requested_during_probe() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 8 * 1024];
                let _ = stream.read(&mut buf);
                // Responde 413 de una: la sonda lee este estado casi instantáneamente, antes de
                // que la cancelación pedida a ~100 ms llegue a pesar.
                let _ = stream.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = stream.flush();
                drop(stream);
            }
        });
        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();
        let progress = Arc::new(UploadProgress::new(0));
        let canceler = {
            let p = progress.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                p.request_cancel();
            })
        };
        let res = send_post_streaming(
            &u,
            "Content-Type: application/json\r\n",
            64,
            Timeouts::default(),
            &progress,
            |write_chunk| {
                write_chunk(&[0u8; 64])?;
                Err(DiscordError::NetworkError(48_879))
            },
            Some((64, 20)),
        );
        assert_eq!(
            res,
            Err(DiscordError::RejectedTooLarge { file_bytes: 64 }),
            "el estado 413 de la sonda debe mapearse aunque se haya pedido cancel"
        );
        let _ = canceler.join();
        let _ = srv.join();
    }

    /// Contrato del camino de error acotado en `send_post_streaming` (extremo a extremo con WinHTTP):
    /// - Si el servidor deja de leer el cuerpo y corta sin responder, el camino de error termina
    ///   rápido con el error acotado de la escritura (Timeout / ConnectionInterrupted / NetworkError):
    ///   la sonda de respuesta de error se acota a ~1 s y no espera el receive completo configurado
    ///   (3 s acá, 60 s en default). Nota: en esta configuración `WinHttpWriteData` no respeta el
    ///   timeout de envío y queda acotado por el corte del servidor; la sonda corta protege igual
    ///   el caso de servidor vivo pero mudo (p. ej. 413 enviado con la conexión abierta).
    /// - Si se pide cancelación durante el envío, devuelve `Canceled` acotado, sin sonda larga.
    #[test]
    fn write_failure_probe_is_bounded_and_cancel_short_circuits() {
        let data = vec![0x11u8; 8 * 1024 * 1024];
        let timeouts = Timeouts { resolve: 2_000, connect: 2_000, send: 500, receive: 3_000 };

        for pedir_cancelacion in [false, true] {
            // Servidor que lee cabeceras y unos KB, no lee más, y a los ~300 ms corta con RST
            // sin responder jamás: la escritura falla y el camino de error tiene que ser acotado.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let srv = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 8 * 1024];
                    let _ = stream.read(&mut buf);
                    // Margen para que (en el caso con cancel) la cancelación pedida a ~100 ms
                    // se vea antes del corte.
                    std::thread::sleep(Duration::from_millis(300));
                    // Corte sin leer ni responder: la escritura del cliente falla de una.
                    drop(stream);
                }
            });
            let u = WebhookUrl::parse_local_for_test(&format!(
                "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
            ))
            .unwrap();
            let f = temp_file("probe_bounded.mp4", &data);
            let progress = Arc::new(UploadProgress::new(0));

            let canceler = pedir_cancelacion.then(|| {
                let p = progress.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    p.request_cancel();
                })
            });

            let start = std::time::Instant::now();
            let res = upload_file_with_timeouts(&u, &f, 20, &progress, timeouts);
            let elapsed = start.elapsed();

            assert!(
                elapsed < Duration::from_millis(2_500),
                "camino de error debe acotarse (sin cancelación: ~0,5 s send + ~1 s sonda; con cancelación: acotado), tardó {elapsed:?} con {res:?}"
            );
            if pedir_cancelacion {
                assert_eq!(res, Err(DiscordError::Canceled), "cancel pedida a ~100 ms debe ganar");
                assert!(!progress.is_waiting_response());
            } else {
                assert!(
                    matches!(
                        res,
                        Err(DiscordError::Timeout)
                            | Err(DiscordError::ConnectionInterrupted)
                            | Err(DiscordError::NetworkError(_))
                    ),
                    "sin cancelación debe ser el error acotado de la escritura, no UncertainDelivery ni éxito: {res:?}"
                );
            }
            if let Some(h) = canceler {
                let _ = h.join();
            }
            let _ = srv.join();
            let _ = std::fs::remove_file(&f);
        }
    }

    #[test]
    fn precheck_over_limit_never_opens_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let u = WebhookUrl::parse_local_for_test(&format!(
            "http://127.0.0.1:{port}/api/webhooks/{SAMPLE_ID}/{SAMPLE_TOKEN}"
        ))
        .unwrap();

        // Archivo de 21 MiB (> 20 MiB).
        let dir = std::env::temp_dir().join(format!("clippy-discord-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("oversize.mp4");
        let file = File::create(&f).unwrap();
        file.set_len(21 * 1024 * 1024).unwrap();
        drop(file);

        let res = upload_file(&u, &f, 20, &UploadProgress::new(0));
        assert_eq!(res, Err(DiscordError::TooLarge { file_bytes: 21 * 1024 * 1024, limit_mb: 20 }));
        assert!(listener.accept().is_err(), "precheck must not open any TCP connection");
        let _ = std::fs::remove_file(&f);
    }
}
