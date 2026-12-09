//! Client Ollama (IA locale) : réponse JSON contrainte par un schéma, et texte en flux.

use futures_util::StreamExt;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct Ollama {
    pub host: String,
    pub model: String,
    pub num_ctx: u32,
    http: reqwest::Client,
}

impl Ollama {
    pub fn new(host: &str, model: &str, num_ctx: u32) -> Self {
        Self { host: host.trim_end_matches('/').to_string(), model: model.into(), num_ctx, http: reqwest::Client::new() }
    }

    fn body(&self, system: &str, user: &str, temperature: f32, num_predict: u32, stream: bool) -> Value {
        json!({
            "model": self.model,
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
            // même num_ctx partout : sinon Ollama recharge le modèle
            "options": {"temperature": temperature, "num_ctx": self.num_ctx, "num_predict": num_predict},
            "keep_alive": "30m",
            "think": false,
            "stream": stream,
        })
    }

    async fn post(&self, mut body: Value) -> anyhow::Result<reqwest::Response> {
        let url = format!("{}/api/chat", self.host);
        let resp = self.http.post(&url).json(&body).send().await
            .map_err(|_| anyhow::anyhow!("Ollama ne répond pas"))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        // certains modèles refusent l'option « think » : on réessaie sans
        if text.to_lowercase().contains("think") {
            body.as_object_mut().map(|o| o.remove("think"));
            let r = self.http.post(&url).json(&body).send().await?;
            if r.status().is_success() {
                return Ok(r);
            }
            anyhow::bail!("Erreur Ollama : {}", r.text().await.unwrap_or_default());
        }
        anyhow::bail!("Erreur Ollama : {text}")
    }

    pub async fn complete_json(&self, system: &str, user: &str, schema: &Value) -> anyhow::Result<Value> {
        let mut body = self.body(system, user, 0.0, 300, false);
        body["format"] = schema.clone();
        let v: Value = self.post(body).await?.json().await?;
        let content = v.pointer("/message/content").and_then(|c| c.as_str()).unwrap_or("{}");
        Ok(serde_json::from_str(content)?)
    }

    /// Envoie le texte morceau par morceau à `on_text`.
    pub async fn stream_text(&self, system: &str, user: &str, mut on_text: impl FnMut(&str)) -> anyhow::Result<()> {
        let resp = self.post(self.body(system, user, 0.3, 400, true)).await?;
        let mut stream = resp.bytes_stream();
        let mut buf = Vec::new();
        while let Some(part) = stream.next().await {
            buf.extend_from_slice(&part?);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let v: Value = serde_json::from_slice(&line)?;
                if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
                    anyhow::bail!("Erreur Ollama : {e}");
                }
                if let Some(t) = v.pointer("/message/content").and_then(|c| c.as_str()) {
                    if !t.is_empty() {
                        on_text(t);
                    }
                }
            }
        }
        Ok(())
    }
}
