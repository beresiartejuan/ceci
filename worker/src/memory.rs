//! Memoria semántica del agente: recuerdos cortos con su embedding,
//! guardados en `$CECI_DATA_DIR/memory.json`. La búsqueda es por similitud
//! coseno contra todos los recuerdos (para unos miles alcanza y sobra).
//!
//! Los embeddings salen de cualquier proveedor con `/embeddings` estilo
//! OpenAI; por defecto `embeddinggemma:300m` de Ollama en el worker.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use ceci_protocol::{MemoryHit, MemoryItem, MemorySource};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::chats;
use crate::config::ProviderConfig;

/// Un recuerdo nuevo tan parecido a uno existente lo reemplaza (es la
/// versión actualizada del mismo dato).
pub const DUPLICATE_SCORE: f32 = 0.82;
pub const MAX_TEXT: usize = 1000;

/// Cliente de embeddings con los prefijos que espera cada familia de modelos.
pub struct Embedder {
    pub http: reqwest::Client,
    pub provider: ProviderConfig,
    pub model: String,
}

impl Embedder {
    fn family(&self) -> Family {
        let m = self.model.to_lowercase();
        if m.contains("embeddinggemma") {
            Family::Gemma
        } else if m.contains("qwen3-embedding") {
            Family::Qwen3
        } else {
            Family::Plain
        }
    }

    fn document(&self, text: &str) -> String {
        match self.family() {
            Family::Gemma => format!("title: none | text: {text}"),
            Family::Qwen3 | Family::Plain => text.to_string(),
        }
    }

    fn query(&self, text: &str) -> String {
        match self.family() {
            Family::Gemma => format!("task: search result | query: {text}"),
            Family::Qwen3 => format!(
                "Instruct: Given a question or message, retrieve stored memories that help answer it\nQuery: {text}"
            ),
            Family::Plain => text.to_string(),
        }
    }

    async fn embed(&self, inputs: Vec<String>) -> Result<Vec<Vec<f32>>> {
        let vectors = crate::ai::embed(&self.http, &self.provider, &self.model, &inputs)
            .await
            .with_context(|| format!("embeddings con {} en {}", self.model, self.provider.name))?;
        Ok(vectors.into_iter().map(normalize).collect())
    }

    pub async fn documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed(texts.iter().map(|t| self.document(t)).collect()).await
    }

    pub async fn search_vector(&self, query: &str) -> Result<Vec<f32>> {
        Ok(self.embed(vec![self.query(query)]).await?.remove(0))
    }
}

enum Family {
    Gemma,
    Qwen3,
    Plain,
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

/// Similitud coseno de dos vectores normalizados.
fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    item: MemoryItem,
    embedding: Vec<f32>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    memories: Vec<Entry>,
}

/// Qué pasó al guardar un recuerdo.
pub enum Saved {
    New(MemoryItem),
    /// Reemplazó a uno muy parecido (se devuelve el texto anterior).
    Replaced(MemoryItem, String),
}

#[derive(Clone, Default)]
pub struct Store(Arc<Mutex<Option<Vec<Entry>>>>);

fn path() -> PathBuf {
    chats::data_dir().join("memory.json")
}

fn read_file() -> Result<Vec<Entry>> {
    match std::fs::read_to_string(path()) {
        Ok(text) => Ok(serde_json::from_str::<File>(&text).context("memory.json está dañado")?.memories),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("no se pudo leer la memoria"),
    }
}

fn write_file(entries: &[Entry]) -> Result<()> {
    let path = path();
    std::fs::create_dir_all(chats::data_dir())?;
    let tmp = path.with_extension("json.tmp");
    #[derive(Serialize)]
    struct Out<'a> {
        memories: &'a [Entry],
    }
    std::fs::write(&tmp, serde_json::to_vec(&Out { memories: entries })?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn clean_text(text: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        bail!("el recuerdo está vacío");
    }
    if text.chars().count() > MAX_TEXT {
        bail!("el recuerdo es muy largo (máximo {MAX_TEXT} caracteres): guardá un dato por vez");
    }
    Ok(text)
}

impl Store {
    /// Corre `f` con los recuerdos cargados (se leen del disco la primera vez).
    async fn with<T>(&self, f: impl FnOnce(&mut Vec<Entry>) -> Result<T>) -> Result<T> {
        let mut guard = self.0.lock().await;
        if guard.is_none() {
            *guard = Some(read_file()?);
        }
        f(guard.as_mut().unwrap())
    }

    pub async fn list(&self) -> Result<Vec<MemoryItem>> {
        self.with(|entries| {
            let mut items: Vec<MemoryItem> = entries.iter().map(|e| e.item.clone()).collect();
            items.sort_by_key(|i| std::cmp::Reverse(i.updated_at));
            Ok(items)
        })
        .await
    }

    pub async fn add(&self, embedder: &Embedder, text: &str, source: MemorySource) -> Result<Saved> {
        let text = clean_text(text)?;
        let embedding = embedder.documents(std::slice::from_ref(&text)).await?.remove(0);
        let model = embedder.model.clone();
        self.with(move |entries| {
            let now = chats::now();
            let best = entries
                .iter_mut()
                .filter(|e| e.item.model == model)
                .map(|e| (cosine(&e.embedding, &embedding), e))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let saved = match best {
                Some((score, e)) if score >= DUPLICATE_SCORE => {
                    let old = std::mem::replace(&mut e.item.text, text);
                    e.item.updated_at = now;
                    e.item.source = source;
                    e.embedding = embedding;
                    Saved::Replaced(e.item.clone(), old)
                }
                _ => {
                    let item =
                        MemoryItem { id: chats::new_id(), text, source, created_at: now, updated_at: now, model };
                    entries.push(Entry { item: item.clone(), embedding });
                    Saved::New(item)
                }
            };
            write_file(entries)?;
            Ok(saved)
        })
        .await
    }

    /// Los `limit` recuerdos más parecidos a `query` con similitud ≥ `min_score`.
    /// Los indexados con otro modelo se ignoran hasta reindexar.
    pub async fn search(
        &self,
        embedder: &Embedder,
        query: &str,
        limit: usize,
        min_score: f32,
    ) -> Result<Vec<MemoryHit>> {
        if self.with(|e| Ok(e.is_empty())).await? {
            return Ok(Vec::new());
        }
        let q = embedder.search_vector(query).await?;
        let model = embedder.model.clone();
        self.with(move |entries| {
            let mut hits: Vec<MemoryHit> = entries
                .iter()
                .filter(|e| e.item.model == model)
                .map(|e| MemoryHit {
                    id: e.item.id.clone(),
                    text: e.item.text.clone(),
                    score: cosine(&e.embedding, &q),
                })
                .filter(|h| h.score >= min_score)
                .collect();
            hits.sort_by(|a, b| b.score.total_cmp(&a.score));
            hits.truncate(limit);
            Ok(hits)
        })
        .await
    }

    pub async fn delete(&self, id: &str) -> Result<Option<MemoryItem>> {
        self.with(|entries| {
            let Some(i) = entries.iter().position(|e| e.item.id == id) else { return Ok(None) };
            let removed = entries.remove(i);
            write_file(entries)?;
            Ok(Some(removed.item))
        })
        .await
    }

    /// Vuelve a calcular los embeddings de todo con el modelo actual.
    pub async fn reindex(&self, embedder: &Embedder) -> Result<usize> {
        let texts: Vec<(String, String)> =
            self.with(|e| Ok(e.iter().map(|e| (e.item.id.clone(), e.item.text.clone())).collect())).await?;
        let mut vectors = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(64) {
            let batch: Vec<String> = chunk.iter().map(|(_, t)| t.clone()).collect();
            vectors.extend(embedder.documents(&batch).await?);
        }
        let model = embedder.model.clone();
        self.with(move |entries| {
            let mut count = 0;
            for ((id, _), v) in texts.iter().zip(vectors) {
                if let Some(e) = entries.iter_mut().find(|e| &e.item.id == id) {
                    e.embedding = v;
                    e.item.model = model.clone();
                    count += 1;
                }
            }
            write_file(entries)?;
            Ok(count)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_of_normalized_vectors() {
        let a = normalize(vec![3.0, 4.0]);
        let b = normalize(vec![6.0, 8.0]);
        assert!((cosine(&a, &b) - 1.0).abs() < 1e-6);
        assert!(cosine(&a, &normalize(vec![-4.0, 3.0])).abs() < 1e-6);
        assert_eq!(cosine(&a, &[1.0]), 0.0);
    }

    #[test]
    fn texts_are_trimmed_and_limited() {
        assert_eq!(clean_text("  hola \n  mundo ").unwrap(), "hola mundo");
        assert!(clean_text("   ").is_err());
        assert!(clean_text(&"x".repeat(MAX_TEXT + 1)).is_err());
    }
}
