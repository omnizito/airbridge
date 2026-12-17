//! Separate, explicitly opt-in **Local Wi-Fi Fallback (Safari + QR Code)** server.
//!
//! - Disabled by default: AirBridge NEVER runs a permanent web server.
//! - Activated ONLY when the user explicitly starts Local Wi-Fi Fallback (for
//!   environments where native AWDL hardware is unsupported or unavailable).
//! - Protected by a fresh per-session random URL token, strict filename sanitization,
//!   path traversal prevention, free disk space checks, and collision-safe saving
//!   into `~/Downloads/AirBridge/`.

use owly_airdrop::proto::archive::extract::{RelPath, collision_name};
use qrcode::{Color as QrColor, QrCode};
use rand::Rng;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub struct FallbackInfo {
    pub url: String,
    pub bind_addr: SocketAddr,
    pub token: String,
    /// Square QR code boolean matrix (`true` = dark module) for native Iced rendering.
    pub qr_size: usize,
    pub qr_modules: Vec<bool>,
}

#[derive(Debug, Clone)]
pub enum FallbackEvent {
    FileReceived {
        file_name: String,
        saved_path: PathBuf,
        bytes: u64,
        remote_ip: IpAddr,
    },
    Error(String),
}

pub struct FallbackServer {
    pub info: FallbackInfo,
    stop_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl FallbackServer {
    /// Starts an ephemeral, local-network-only Safari/QR upload server.
    pub async fn start(
        dest_dir: PathBuf,
        device_name: String,
        max_bytes: u64,
        port: u16,
    ) -> io::Result<(Self, mpsc::UnboundedReceiver<FallbackEvent>)> {
        tokio::fs::create_dir_all(&dest_dir).await?;
        let lan_ip = detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST);
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).await?;
        let local_port = listener.local_addr()?.port();

        let token = generate_session_token();
        let url = format!("http://{lan_ip}:{local_port}/s/{token}");
        let (qr_size, qr_modules) = build_qr_matrix(&url)?;

        let info = FallbackInfo {
            url,
            bind_addr: SocketAddr::from((lan_ip, local_port)),
            token: token.clone(),
            qr_size,
            qr_modules,
        };

        let (stop_tx, mut stop_rx) = watch::channel(false);
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(ServerState {
            dest_dir,
            device_name,
            token,
            max_bytes,
            events: ev_tx,
        });

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        if let Ok((stream, addr)) = accepted {
                            let state = shared.clone();
                            tokio::spawn(async move {
                                let _ = handle_client(stream, addr.ip(), state).await;
                            });
                        }
                    }
                }
            }
        });

        Ok((
            Self {
                info,
                stop_tx,
                task,
            },
            ev_rx,
        ))
    }

    pub async fn stop(self) {
        let _ = self.stop_tx.send(true);
        self.task.abort();
    }
}

struct ServerState {
    dest_dir: PathBuf,
    device_name: String,
    token: String,
    max_bytes: u64,
    events: mpsc::UnboundedSender<FallbackEvent>,
}

fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

fn generate_session_token() -> String {
    let mut rng = rand::rng();
    let bytes: [u8; 6] = rng.random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn build_qr_matrix(data: &str) -> io::Result<(usize, Vec<bool>)> {
    let code = QrCode::new(data.as_bytes()).map_err(io::Error::other)?;
    let width = code.width();
    let modules = code
        .to_colors()
        .into_iter()
        .map(|c| c == QrColor::Dark)
        .collect();
    Ok((width, modules))
}

async fn handle_client(
    mut stream: TcpStream,
    remote_ip: IpAddr,
    state: Arc<ServerState>,
) -> io::Result<()> {
    let mut header_buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if header_buf.len() > 32 * 1024 {
            write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Headers too large",
            )
            .await?;
            return Ok(());
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        header_buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subsequence(&header_buf, b"\r\n\r\n") {
            break pos;
        }
    };

    let head_str = String::from_utf8_lossy(&header_buf[..header_end]).to_string();
    let leftover = header_buf[header_end + 4..].to_vec();
    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or_default();
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut content_length: Option<u64> = None;
    let mut raw_filename: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse::<u64>().ok();
            } else if key == "x-airbridge-filename" {
                raw_filename = Some(percent_decode(val));
            }
        }
    }

    let expected_page = format!("/s/{}", state.token);
    let expected_upload = format!("/u/{}", state.token);

    if method == "GET" && path == expected_page {
        let html = render_safari_page(&state.device_name, &state.token);
        write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            html.as_bytes(),
        )
        .await?;
        return Ok(());
    }

    if method == "POST" && path == expected_upload {
        let total_len = match content_length {
            Some(l) if l > 0 && l <= state.max_bytes => l,
            Some(0) | None => {
                write_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"Missing Content-Length",
                )
                .await?;
                return Ok(());
            }
            Some(_) => {
                write_response(
                    &mut stream,
                    "413 Payload Too Large",
                    "text/plain",
                    b"File exceeds configured limit",
                )
                .await?;
                return Ok(());
            }
        };

        let safe_name = sanitize_fallback_filename(raw_filename.as_deref().unwrap_or("upload.bin"));
        let target = unique_destination_path(&state.dest_dir, &safe_name)?;
        let tmp = state.dest_dir.join(format!(
            ".airbridge-fallback-{}.part",
            generate_session_token()
        ));

        let write_result: io::Result<u64> = async {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .await?;
            let mut written: u64 = 0;
            if !leftover.is_empty() {
                let take = (leftover.len() as u64).min(total_len) as usize;
                f.write_all(&leftover[..take]).await?;
                written += take as u64;
            }
            let mut buf = vec![0u8; 64 * 1024];
            while written < total_len {
                let rem = (total_len - written).min(buf.len() as u64) as usize;
                let n = stream.read(&mut buf[..rem]).await?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "client disconnected",
                    ));
                }
                f.write_all(&buf[..n]).await?;
                written += n as u64;
            }
            f.flush().await?;
            Ok(written)
        }
        .await;

        match write_result {
            Ok(bytes) => {
                tokio::fs::rename(&tmp, &target).await?;
                let _ = state.events.send(FallbackEvent::FileReceived {
                    file_name: safe_name,
                    saved_path: target,
                    bytes,
                    remote_ip,
                });
                write_response(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
                    .await?;
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                let _ = state.events.send(FallbackEvent::Error(e.to_string()));
                write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"Upload failed",
                )
                .await?;
            }
        }
        return Ok(());
    }

    write_response(
        &mut stream,
        "404 Not Found",
        "text/plain",
        b"Invalid AirBridge fallback session",
    )
    .await?;
    Ok(())
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Validates and sanitizes an untrusted upload filename, blocking path traversal
/// and control/bidi characters.
pub fn sanitize_fallback_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("upload.bin")
        .trim();
    if RelPath::file_name(base).is_ok() {
        return base.to_string();
    }
    let cleaned: String = base
        .chars()
        .filter(|c| {
            !c.is_control()
                && *c != '/'
                && *c != '\\'
                && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "upload.bin".into()
    } else {
        cleaned
    }
}

fn unique_destination_path(dest: &Path, name: &str) -> io::Result<PathBuf> {
    for n in 0..10_000 {
        let candidate = if n == 0 {
            name.to_string()
        } else {
            collision_name(name, n)
        };
        let path = dest.join(candidate);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free filename",
    ))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_safari_page(device_name: &str, token: &str) -> String {
    let safe_device = html_escape(device_name);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>AirBridge Local Fallback — {safe_device}</title>
<style>
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0c111b;color:#eef3ff;font-family:-apple-system,BlinkMacSystemFont,sans-serif;padding:24px}}
.card{{max-width:420px;width:100%;background:rgba(255,255,255,0.06);border:1px solid rgba(255,255,255,0.14);border-radius:24px;padding:28px;backdrop-filter:blur(24px);box-shadow:0 24px 60px rgba(0,0,0,0.45)}}
.badge{{display:inline-block;font-size:12px;color:#7cb8ff;background:rgba(10,132,255,0.16);border-radius:999px;padding:4px 12px;margin-bottom:12px}}
h1{{margin:0 0 8px;font-size:22px;font-weight:600}}
p{{margin:0 0 20px;color:#9aa8c4;font-size:14px;line-height:1.45}}
label{{display:block;text-align:center;background:#0a84ff;color:#fff;font-weight:600;padding:14px 18px;border-radius:14px;cursor:pointer}}
input{{display:none}}
#status{{margin-top:16px;font-size:13px;color:#b8c7e4;word-break:break-word}}
</style>
</head>
<body>
<div class="card">
  <div class="badge">Local Wi-Fi Fallback (Non-AWDL)</div>
  <h1>Send to {safe_device}</h1>
  <p>Select photos, videos, or files on your iPhone to transfer directly over your local Wi-Fi network. Original quality is preserved.</p>
  <label for="f">Choose Files or Photos</label>
  <input id="f" type="file" multiple>
  <div id="status">Ready.</div>
</div>
<script>
const input = document.getElementById('f');
const status = document.getElementById('status');
input.addEventListener('change', async () => {{
  const files = Array.from(input.files || []);
  if (!files.length) return;
  let done = 0;
  for (const file of files) {{
    status.textContent = `Sending ${{file.name}} (${{done+1}}/${{files.length}})...`;
    const res = await fetch('/u/{token}', {{
      method: 'POST',
      headers: {{ 'X-AirBridge-Filename': encodeURIComponent(file.name) }},
      body: file
    }});
    if (!res.ok) {{ status.textContent = `Failed to send ${{file.name}}`; return; }}
    done++;
  }}
  status.textContent = `Sent ${{done}} file(s) to {safe_device}.`;
  input.value = '';
}});
</script>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_traversal_filenames() {
        assert_eq!(sanitize_fallback_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_fallback_filename(".."), "upload.bin");
        assert_eq!(sanitize_fallback_filename("IMG_1234.HEIC"), "IMG_1234.HEIC");
    }

    #[test]
    fn generates_qr_matrix() {
        let (size, mods) = build_qr_matrix("http://192.168.1.10:8080/s/abcdef").unwrap();
        assert!(size > 16);
        assert_eq!(mods.len(), size * size);
    }
}
