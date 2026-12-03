//! OEE Line's camera API, authenticated with the camera token (`X-Camera-Token: vlc_...`).

use super::settings::CameraConfig;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug)]
pub enum ApiError {
    /// 401: the token is wrong or revoked.
    Unauthorized,
    /// 429: slow down.
    RateLimited,
    /// Another 4xx: the request itself is refused (do not resend it).
    Rejected(u16, String),
    /// Network trouble or a server error: try again.
    Retry(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized => f.write_str("camera token refused (401)"),
            ApiError::RateLimited => f.write_str("rate limited (429)"),
            ApiError::Rejected(s, m) => write!(f, "refused ({s}): {m}"),
            ApiError::Retry(m) => f.write_str(m),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub state: &'static str,
    pub detail: Option<String>,
    pub total: u64,
    pub ts: u64,
    pub config_rev: i64,
    pub fps: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct HealthReply {
    #[serde(default)]
    pub config_rev: Option<i64>,
    #[serde(default)]
    pub still_requested: bool,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    pub fn new(base: &str, token: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("voltrus-oee-edge/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base: format!("{}/line/api/camera", base.trim_end_matches('/')),
            token: token.to_string(),
        })
    }

    async fn check(res: Result<reqwest::Response, reqwest::Error>) -> Result<String, ApiError> {
        let res = res.map_err(|e| ApiError::Retry(format!("camera api: {e}")))?;
        let status = res.status().as_u16();
        let body = res.text().await.unwrap_or_default();
        match status {
            200..=299 => Ok(body),
            401 => Err(ApiError::Unauthorized),
            429 => Err(ApiError::RateLimited),
            400..=499 => Err(ApiError::Rejected(status, body.chars().take(200).collect())),
            _ => Err(ApiError::Retry(format!(
                "camera api answered {status}: {}",
                body.chars().take(200).collect::<String>()
            ))),
        }
    }

    pub async fn config(&self) -> Result<CameraConfig, ApiError> {
        let res = self
            .http
            .get(format!("{}/config", self.base))
            .header("X-Camera-Token", &self.token)
            .send()
            .await;
        let body = Self::check(res).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Retry(format!("camera config: {e}")))
    }

    pub async fn health(&self, r: &HealthReport) -> Result<HealthReply, ApiError> {
        let res = self
            .http
            .post(format!("{}/health", self.base))
            .header("X-Camera-Token", &self.token)
            .json(r)
            .send()
            .await;
        let body = Self::check(res).await?;
        Ok(serde_json::from_str(&body).unwrap_or_default())
    }

    async fn jpeg(&self, path_and_query: String, jpeg: Vec<u8>) -> Result<(), ApiError> {
        let res = self
            .http
            .post(format!("{}/{path_and_query}", self.base))
            .header("X-Camera-Token", &self.token)
            .header("Content-Type", "image/jpeg")
            .body(jpeg)
            .send()
            .await;
        Self::check(res).await.map(|_| ())
    }

    pub async fn still(&self, ts: u64, jpeg: Vec<u8>) -> Result<(), ApiError> {
        self.jpeg(format!("still?ts={ts}"), jpeg).await
    }

    /// `query` from [`super::snapshots::Meta::query`].
    pub async fn snapshot(&self, query: &str, jpeg: Vec<u8>) -> Result<(), ApiError> {
        self.jpeg(format!("snapshot?{query}"), jpeg).await
    }
}
