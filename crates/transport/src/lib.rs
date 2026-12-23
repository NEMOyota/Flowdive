//! No listening ports. The four legacy loopback endpoints are SSH direct-tcpip destinations.
use flow_core::wire::{self, Service};
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use russh::{
    client,
    keys::{Algorithm, HashAlg, PublicKeyOrCertificate},
};
use russh_sftp::client::SftpSession;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt, time::timeout};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};
use zeroize::Zeroizing;

pub const DEFAULT_PORT: u16 = 53837;
const MINI_CTX_PATH: &str = ".config/flowdive/minicpm.ctx";
pub const KEY_PATH: &str = ".config/strata/8080.key";
pub const PIN: &str = match option_env!("FLOWDIVE_HOST_PIN") {
    Some(v) if !v.is_empty() => v,
    _ => "SHA256:LlwwBRmZCZUKD7EJuAb63+IXeEulboptJiIOlC3gNq4",
};
pub fn valid_dns(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
pub fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
struct Verify;
impl client::Handler for Verify {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(
            matches!(key, PublicKeyOrCertificate::PublicKey{key,..} if key.algorithm()==Algorithm::Ed25519 && key.fingerprint(HashAlg::Sha256).to_string()==PIN),
        )
    }
}
type Outcome<T> = Result<T, &'static str>;
type Pipe = russh::ChannelStream<client::Msg>;
pub type Duplex = WebSocketStream<Pipe>;
pub struct Connection {
    ssh: client::Handle<Verify>,
    key: Zeroizing<String>,
    pub models: [Option<String>; 2],
    pub healthy: [bool; 4],
    pub mini_ctx: Option<u64>,
    pub planner_ctx: Option<u64>,
    pub owl_ctx: Option<u64>,
}
fn parse_key(raw: &[u8]) -> Outcome<Zeroizing<String>> {
    let clean = raw
        .strip_suffix(b"\r\n")
        .or_else(|| raw.strip_suffix(b"\n"))
        .unwrap_or(raw);
    if !(1..=1024).contains(&clean.len()) || !clean.iter().all(u8::is_ascii_graphic) {
        return Err("密钥格式不正确");
    }
    Ok(Zeroizing::new(String::from_utf8_lossy(clean).into_owned()))
}
// /health on llama.cpp-omni has no n_ctx. Accept only canonical, bounded
// capacities from the same pinned SSH account. No path or shell overrides.
fn parse_mini_ctx(raw: &[u8]) -> Option<u64> {
    let clean = raw
        .strip_suffix(b"\r\n")
        .or_else(|| raw.strip_suffix(b"\n"))
        .unwrap_or(raw);
    if !clean.iter().all(u8::is_ascii_digit) || clean.starts_with(b"0") {
        return None;
    }
    let n = std::str::from_utf8(clean).ok()?.parse::<u64>().ok()?;
    ((8192..=40960).contains(&n) && n.is_multiple_of(1024)).then_some(n)
}
async fn read_mini_ctx(sftp: &SftpSession) -> Option<u64> {
    let mut buf = Vec::with_capacity(8);
    // A valid file is at most five digits and CRLF. Read one extra byte to reject suffixes.
    sftp.open(MINI_CTX_PATH)
        .await
        .ok()?
        .take(8)
        .read_to_end(&mut buf)
        .await
        .ok()?;
    parse_mini_ctx(&buf)
}
async fn get_profile(ssh: &client::Handle<Verify>) -> Outcome<(Zeroizing<String>, Option<u64>)> {
    let channel = ssh
        .channel_open_session()
        .await
        .map_err(|_| "无法打开 SFTP")?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|_| "SFTP 不可用")?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|_| "无法连接 SFTP")?;
    // Read both files concurrently on the existing authenticated SFTP session.
    // A slow or missing capacity file must not invalidate a valid key.
    let (key, ctx) = tokio::join!(
        read_key(&sftp),
        timeout(Duration::from_secs(8), read_mini_ctx(&sftp))
    );
    Ok((key?, ctx.ok().flatten()))
}
async fn read_key(sftp: &SftpSession) -> Outcome<Zeroizing<String>> {
    let file = sftp.open(KEY_PATH).await.map_err(|_| "无法读取服务密钥")?;
    let mut buf = Zeroizing::new(Vec::with_capacity(1027));
    file.take(1027)
        .read_to_end(&mut buf)
        .await
        .map_err(|_| "密钥读取中断")?;
    parse_key(&buf)
}
fn model_info(v: &Value) -> Option<(String, Option<u64>)> {
    let entry = &v["data"][0];
    let name = entry["id"].as_str().filter(|x| !x.is_empty())?;
    let capacity = entry["meta"]["n_ctx"]
        .as_u64()
        .filter(|n| (1..=1048576).contains(n));
    Some((name.to_owned(), capacity))
}
impl Connection {
    pub async fn login(host: &str, user: String, password: Zeroizing<String>) -> Outcome<Self> {
        if !valid_dns(host) {
            return Err("请输入服务器主机名，不含端口");
        }
        if !valid_user(&user) || password.is_empty() {
            return Err("请输入有效的用户名和密码");
        }
        let conf = client::Config {
            keepalive_interval: Some(Duration::from_secs(10)),
            keepalive_max: 3,
            ..Default::default()
        };
        let mut ssh = timeout(
            Duration::from_secs(20),
            client::connect(Arc::new(conf), (host, DEFAULT_PORT), Verify),
        )
        .await
        .map_err(|_| "连接超时")?
        .map_err(|_| "SSH 连接或主机身份校验失败")?;
        let ok = timeout(
            Duration::from_secs(12),
            ssh.authenticate_password(user, password.as_str()),
        )
        .await
        .map_err(|_| "认证超时")?
        .map_err(|_| "认证失败")?;
        drop(password);
        if !ok.success() {
            return Err("用户名或密码错误");
        }
        let (key, mini_ctx) = timeout(Duration::from_secs(20), get_profile(&ssh))
            .await
            .map_err(|_| "SFTP 超时")??;
        let mut c = Self {
            ssh,
            key,
            mini_ctx,
            planner_ctx: None,
            owl_ctx: None,
            models: [None, None],
            healthy: [false; 4],
        };
        let (a, b, d, e) = tokio::join!(
            c.health(Service::Planner),
            c.health(Service::Companion),
            c.health(Service::Owl),
            c.health(Service::Transcript)
        );
        c.healthy = [a.is_some(), b.is_some(), d.is_some(), e.is_some()];
        c.planner_ctx = a.as_ref().and_then(|(_, ctx)| *ctx);
        c.owl_ctx = d.as_ref().and_then(|(_, ctx)| *ctx);
        c.models = [a.map(|(m, _)| m), d.map(|(m, _)| m)];
        Ok(c)
    }
    pub fn alive(&self) -> bool {
        !self.ssh.is_closed()
    }
    async fn pipe(&self, s: Service) -> Outcome<Pipe> {
        self.ssh
            .channel_open_direct_tcpip("127.0.0.1", s.ports().1.into(), "127.0.0.1", 0)
            .await
            .map(|c| c.into_stream())
            .map_err(|_| "服务通道不可用")
    }
    async fn health(&self, s: Service) -> Option<(String, Option<u64>)> {
        let v = timeout(Duration::from_secs(6), self.request(s, s.health(), None))
            .await
            .ok()?
            .ok()?;
        match s {
            Service::Planner | Service::Owl => model_info(&v),
            _ => (v["status"] == "ok").then(|| (String::new(), None)),
        }
    }
    async fn request(&self, s: Service, path: &str, body: Option<Vec<u8>>) -> Outcome<Value> {
        let pipe = self.pipe(s).await?;
        let (mut tx, conn) = http1::handshake(TokioIo::new(pipe))
            .await
            .map_err(|_| "HTTP 握手失败")?;
        // The driver is scoped to this future: cancelling the task also drops the SSH channel.
        let mut req = Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(path)
            .header("Host", format!("127.0.0.1:{}", s.ports().1))
            .header("Connection", "close");
        if s == Service::Planner {
            req = req.header("Authorization", format!("Bearer {}", self.key.as_str()))
        }
        if let Some(ref bytes) = body {
            req = req.header("Content-Length", bytes.len()).header(
                "Content-Type",
                if s == Service::Transcript {
                    "application/vnd.flowdive.ima-adpcm"
                } else {
                    "application/json"
                },
            );
        }
        let req = req
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|_| "请求无效")?;
        let exchange = async {
            let response = tx.send_request(req).await.map_err(|_| "服务暂不可用")?;
            if response.status() != 200 {
                return Err("服务拒绝请求");
            }
            let data = Limited::new(response.into_body(), 1024 * 1024)
                .collect()
                .await
                .map_err(|_| "响应无效")?
                .to_bytes();
            serde_json::from_slice(&data).map_err(|_| "无法解析响应")
        };
        tokio::pin!(exchange);
        tokio::select! {biased;r=&mut exchange=>r,_=conn=>exchange.await}
    }
    pub async fn disconnect(&self) {
        let _ = timeout(
            Duration::from_millis(650),
            self.ssh
                .disconnect(russh::Disconnect::ByApplication, "", ""),
        )
        .await;
    }
    pub async fn infer(
        &self,
        s: Service,
        jpeg: &[u8],
        role: &str,
        task: &str,
        limit: u32,
    ) -> Outcome<String> {
        let index = match s {
            Service::Planner => 0,
            Service::Owl => 1,
            _ => return Err("服务无操作权限"),
        };
        let model = self.models[index]
            .as_deref()
            .ok_or("规划或定位服务未就绪")?;
        let body = flow_core::automation::image_message(model, jpeg, role, task, limit)
            .to_string()
            .into_bytes();
        let v = timeout(
            Duration::from_secs(18),
            self.request(s, "/v1/chat/completions", Some(body)),
        )
        .await
        .map_err(|_| "操作推理超时")??;
        let choice = &v["choices"][0];
        if choice["finish_reason"].as_str() != Some("stop") {
            return Err("模型响应不完整");
        }
        choice["message"]["content"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .map(str::to_owned)
            .ok_or("没有有效的操作提议")
    }
    pub async fn vision(&self, jpeg: &[u8], question: Option<&str>) -> Outcome<String> {
        let (s, index) = if question.is_some() {
            (Service::Planner, 0)
        } else {
            (Service::Owl, 1)
        };
        let model = self.models[index].as_deref().ok_or("视觉服务未就绪")?;
        let body = wire::vision(model, jpeg, question).to_string().into_bytes();
        let v = timeout(
            Duration::from_secs(20),
            self.request(s, "/v1/chat/completions", Some(body)),
        )
        .await
        .map_err(|_| "观察超时")??;
        v["choices"][0]["message"]["content"]
            .as_str()
            .map(|s| s.chars().take(320).collect())
            .ok_or("未返回观察结果")
    }
    pub async fn transcribe(&self, pcm: &[i16]) -> Outcome<String> {
        let buf = flow_core::audio::ima(pcm).ok_or("音频超出范围")?;
        let v = timeout(
            Duration::from_secs(10),
            self.request(Service::Transcript, "/v1/transcribe", Some(buf)),
        )
        .await
        .map_err(|_| "转写超时")??;
        v["text"]
            .as_str()
            .filter(|s| s.len() <= 4096)
            .map(str::to_string)
            .ok_or("转写无效")
    }
    pub async fn duplex(&self, snapshot: &str) -> Outcome<(Duplex, Value)> {
        let pipe = self.pipe(Service::Companion).await?;
        open_duplex(pipe, snapshot).await
    }
}
/// Shared handshake over an SSH channel or an in-memory protocol fixture.
pub async fn open_duplex<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    pipe: S,
    snapshot: &str,
) -> Outcome<(WebSocketStream<S>, Value)> {
    let (mut ws, _) = client_async("ws://127.0.0.1:18722/backend", pipe)
        .await
        .map_err(|_| "语音握手失败")?;
    ws.send(Message::text(wire::init_with(snapshot).to_string()))
        .await
        .map_err(|_| "语音服务不可用")?;
    let reply = ws.next().await.and_then(Result::ok).ok_or("语音会话忙")?;
    let value: Value = serde_json::from_slice(&reply.into_data()).map_err(|_| "语音协议错误")?;
    if value["type"] != "session.created" {
        return Err("语音未就绪");
    }
    Ok((ws, value))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_file_is_optional_and_strict() {
        for raw in ["24576", "24576\n", "24576\r\n"] {
            assert_eq!(parse_mini_ctx(raw.as_bytes()), Some(24576));
        }
        for raw in [
            "",
            "0",
            "4096",
            "24575",
            "-24576",
            "024576",
            "24576\n1",
            "24576\n\n",
            "24576x",
            "65536",
            "24K",
        ] {
            assert_eq!(parse_mini_ctx(raw.as_bytes()), None);
        }
    }
    #[test]
    fn owl_reports_effective_context_not_training_limit() {
        let mut v = serde_json::json!({"data":[{"id":"local","meta":{"n_ctx_train":32768}}]});
        assert_eq!(model_info(&v), Some(("local".into(), None)));
        v["data"][0]["meta"]["n_ctx"] = 16384.into();
        assert_eq!(model_info(&v), Some(("local".into(), Some(16384))));
    }
    #[test]
    fn no_untrusted_destinations() {
        for host in ["", "https://invalid", "a:22", "a@b", "a b", "x\n", "a..b"] {
            assert!(!valid_dns(host))
        }
        assert!(valid_dns("example.invalid"));
    }
    #[test]
    fn sftp_file_is_one_bounded_line() {
        assert!(parse_key(b"").is_err());
        assert!(parse_key(b"x\r\ny").is_err());
        assert!(parse_key(&[65; 1025]).is_err());
        assert!(parse_key(b"abc\r\n").is_ok());
    }
    #[test]
    fn invalid_accounts() {
        for user in ["", "abc/def", "-x\n", "user@host"] {
            assert!(!valid_user(user))
        }
    }
}
