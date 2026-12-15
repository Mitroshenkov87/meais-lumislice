use crate::{Error, Result};
use std::io::Read;

#[derive(Clone, Debug, Default)]
pub struct UrlGuard;

impl UrlGuard {
    pub fn validate(&self, url: &str) -> Result<url::Url> {
        let parsed = url::Url::parse(url).map_err(|error| Error::UnsafeUrl(error.to_string()))?;
        if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(Error::UnsafeUrl(url.into()));
        }
        Ok(parsed)
    }
}

#[derive(Clone, Debug)]
pub struct HttpClient {
    agent: ureq::Agent,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self { agent: ureq::AgentBuilder::new().build() }
    }
}

impl HttpClient {
    pub fn get_bytes(&self, url: &str, guard: &UrlGuard, max_bytes: usize) -> Result<Vec<u8>> {
        let url = guard.validate(url)?;
        let response = self.agent.get(url.as_str()).call().map_err(|error| Error::Download(error.to_string()))?;
        let mut bytes = Vec::new();
        response.into_reader().take(max_bytes as u64 + 1).read_to_end(&mut bytes).map_err(|error| Error::Download(error.to_string()))?;
        if bytes.len() > max_bytes {
            return Err(Error::Download(format!("response exceeds {max_bytes} bytes")));
        }
        Ok(bytes)
    }
}
