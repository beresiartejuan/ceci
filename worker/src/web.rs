//! Búsqueda web y lectura de páginas para el agente.
//!
//! `read_page` corre dentro del worker (no en el aislamiento), así que no puede
//! convertirse en una puerta a la red de la casa: sólo http/https, la IP de
//! cada salto se valida (nada de loopback, redes privadas, Tailscale, etc.) y
//! el pedido se clava a esa IP para que un DNS tramposo no cambie de idea.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use ceci_protocol::{WebSearchProvider, WebSearchResult};
use regex::Regex;
use reqwest::Url;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, LOCATION, USER_AGENT};
use serde_json::{Value, json};

/// User-Agent de navegador común: varios sitios (y DuckDuckGo) rechazan clientes raros.
const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";
const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
const PAGE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 3 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_SNIPPET: usize = 500;

// ---------------------------------------------------------------------------
// Búsqueda
// ---------------------------------------------------------------------------

/// Busca con el proveedor elegido. `limit` se acota a 1..=10.
pub async fn search(
    http: &reqwest::Client,
    provider: WebSearchProvider,
    key: Option<&str>,
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<WebSearchResult>> {
    let query = query.trim();
    if query.is_empty() {
        bail!("la búsqueda está vacía");
    }
    let limit = limit.clamp(1, 10);
    let key = key.map(str::trim).filter(|k| !k.is_empty());
    let mut results = match provider {
        WebSearchProvider::DuckDuckGo => search_ddg(http, query).await?,
        WebSearchProvider::Brave => {
            let key = key.ok_or_else(|| anyhow!("falta la clave de Brave Search (configurala en Ajustes)"))?;
            search_brave(http, key, query, limit).await?
        }
        WebSearchProvider::Tavily => {
            let key = key.ok_or_else(|| anyhow!("falta la clave de Tavily (configurala en Ajustes)"))?;
            search_tavily(http, key, query, limit).await?
        }
    };
    results.retain(|r| !r.url.is_empty());
    results.truncate(limit);
    for r in &mut results {
        r.title = clean_snippet(&r.title, 300);
        r.snippet = clean_snippet(&r.snippet, MAX_SNIPPET);
    }
    Ok(results)
}

/// Error de red sin la URL (puede llevar la consulta) y en castellano.
fn net_error(e: reqwest::Error, who: &str) -> anyhow::Error {
    if e.is_timeout() {
        anyhow!("{who} tardó demasiado en responder")
    } else if e.is_connect() {
        anyhow!("no se pudo conectar con {who}")
    } else {
        anyhow!("error de red con {who}: {}", e.without_url())
    }
}

async fn search_ddg(http: &reqwest::Client, query: &str) -> anyhow::Result<Vec<WebSearchResult>> {
    let resp = http
        .post("https://html.duckduckgo.com/html/")
        .header(USER_AGENT, BROWSER_UA)
        .header(ACCEPT, "text/html,application/xhtml+xml")
        .header(ACCEPT_LANGUAGE, "es-AR,es;q=0.9,en;q=0.8")
        .form(&[("q", query)])
        .timeout(SEARCH_TIMEOUT)
        .send()
        .await
        .map_err(|e| net_error(e, "DuckDuckGo"))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| net_error(e, "DuckDuckGo"))?;
    if status.as_u16() == 202 || body.contains("anomaly-modal") || body.contains("challenge-form") {
        bail!(
            "DuckDuckGo frenó la búsqueda porque detectó consultas automáticas (pide un captcha). \
             Probá de nuevo en un rato, o configurá Brave Search o Tavily (con clave) en Ajustes"
        );
    }
    if !status.is_success() {
        bail!("DuckDuckGo respondió HTTP {}", status.as_u16());
    }
    Ok(parse_ddg(&body))
}

static A_TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<a\s([^>]*)>(.*?)</a>").unwrap());
static CLASS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)class\s*=\s*"([^"]*)""#).unwrap());
static HREF_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)href\s*=\s*"([^"]*)""#).unwrap());
static SNIPPET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<(a|td|div)\s[^>]*class\s*=\s*"[^"]*result__snippet[^"]*"[^>]*>(.*?)</(?:a|td|div)>"#).unwrap()
});

/// Saca los resultados del HTML de `html.duckduckgo.com` (sin anuncios).
fn parse_ddg(html: &str) -> Vec<WebSearchResult> {
    // (inicio, fin, título, url)
    let mut links = Vec::new();
    for cap in A_TAG_RE.captures_iter(html) {
        let attrs = &cap[1];
        let Some(class) = CLASS_RE.captures(attrs) else { continue };
        if !class[1].split_whitespace().any(|c| c == "result__a") {
            continue;
        }
        let Some(href) = HREF_RE.captures(attrs) else { continue };
        let whole = cap.get(0).unwrap();
        links.push((whole.start(), whole.end(), cap[2].to_string(), decode_ddg_href(&href[1])));
    }
    let mut out = Vec::new();
    for (i, (_, end, title, url)) in links.iter().enumerate() {
        let next = links.get(i + 1).map_or(html.len(), |l| l.0);
        let snippet = SNIPPET_RE.captures(&html[*end..next]).map(|c| c[2].to_string()).unwrap_or_default();
        let is_ad = url.contains("duckduckgo.com/y.js") || url.contains("ad_domain=");
        if is_ad || !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        out.push(WebSearchResult { title: title.clone(), url: url.clone(), snippet });
    }
    out
}

/// Los enlaces de DuckDuckGo pasan por `//duckduckgo.com/l/?uddg=<url codificada>&rut=…`.
fn decode_ddg_href(href: &str) -> String {
    let href = decode_entities(href);
    if let Some(pos) = href.find("uddg=") {
        let value = href[pos + 5..].split('&').next().unwrap_or_default();
        return percent_decode(value);
    }
    if let Some(rest) = href.strip_prefix("//") {
        return format!("https://{rest}");
    }
    href
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

async fn search_brave(
    http: &reqwest::Client,
    key: &str,
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<WebSearchResult>> {
    let resp = http
        .get("https://api.search.brave.com/res/v1/web/search")
        .query(&[("q", query), ("count", &limit.to_string())])
        .header(ACCEPT, "application/json")
        .header("X-Subscription-Token", key)
        .timeout(SEARCH_TIMEOUT)
        .send()
        .await
        .map_err(|e| net_error(e, "Brave Search"))?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => bail!("Brave Search rechazó la clave (revisala en Ajustes)"),
        422 => bail!("Brave Search rechazó el pedido (¿la clave es válida?)"),
        429 => bail!("se alcanzó el límite de búsquedas de Brave Search; probá en un rato"),
        _ => bail!("Brave Search respondió HTTP {status}"),
    }
    let body: Value = resp.json().await.map_err(|e| net_error(e, "Brave Search"))?;
    Ok(parse_brave(&body))
}

fn parse_brave(body: &Value) -> Vec<WebSearchResult> {
    let items = body.pointer("/web/results").and_then(Value::as_array).cloned().unwrap_or_default();
    items
        .iter()
        .map(|r| WebSearchResult {
            title: str_field(r, "title"),
            url: str_field(r, "url"),
            snippet: str_field(r, "description"),
        })
        .collect()
}

async fn search_tavily(
    http: &reqwest::Client,
    key: &str,
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<WebSearchResult>> {
    let resp = http
        .post("https://api.tavily.com/search")
        .bearer_auth(key)
        .json(&json!({ "query": query, "max_results": limit, "search_depth": "basic" }))
        .timeout(SEARCH_TIMEOUT)
        .send()
        .await
        .map_err(|e| net_error(e, "Tavily"))?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => bail!("Tavily rechazó la clave (revisala en Ajustes)"),
        429 | 432 | 433 => bail!("se alcanzó el límite de búsquedas de Tavily; probá más tarde"),
        _ => bail!("Tavily respondió HTTP {status}"),
    }
    let body: Value = resp.json().await.map_err(|e| net_error(e, "Tavily"))?;
    Ok(parse_tavily(&body))
}

fn parse_tavily(body: &Value) -> Vec<WebSearchResult> {
    let items = body.get("results").and_then(Value::as_array).cloned().unwrap_or_default();
    items
        .iter()
        .map(|r| WebSearchResult {
            title: str_field(r, "title"),
            url: str_field(r, "url"),
            snippet: str_field(r, "content"),
        })
        .collect()
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());

/// Saca etiquetas y entidades, junta espacios y recorta a `max` caracteres.
fn clean_snippet(s: &str, max: usize) -> String {
    let text = decode_entities(&TAG_RE.replace_all(s, ""));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    clip_chars(&text, max).0
}

/// Recorta a `max` caracteres (no bytes). Devuelve también si recortó.
fn clip_chars(s: &str, max: usize) -> (String, bool) {
    match s.char_indices().nth(max) {
        Some((i, _)) => (format!("{}…", s[..i].trim_end()), true),
        None => (s.to_string(), false),
    }
}

// ---------------------------------------------------------------------------
// Lectura de páginas
// ---------------------------------------------------------------------------

/// Página leída: texto legible.
#[derive(Debug, Clone)]
pub struct Page {
    /// URL final (después de las redirecciones).
    pub url: String,
    pub title: Option<String>,
    pub text: String,
    /// El texto se recortó (por `max_chars` o porque la página era enorme).
    pub truncated: bool,
}

/// Trae una página web pública y devuelve su texto legible (hasta `max_chars`).
///
/// No usa `_http`: cada salto va con un cliente propio, clavado a la IP ya
/// validada, sin redirecciones automáticas, sin proxy y sin cookies.
pub async fn read_page(_http: &reqwest::Client, url: &str, max_chars: usize) -> anyhow::Result<Page> {
    match tokio::time::timeout(PAGE_TIMEOUT, fetch_page(url.trim(), max_chars)).await {
        Ok(r) => r,
        Err(_) => bail!("la página tardó demasiado en responder (más de {} s)", PAGE_TIMEOUT.as_secs()),
    }
}

async fn fetch_page(url: &str, max_chars: usize) -> anyhow::Result<Page> {
    let mut current = Url::parse(url).with_context(|| format!("la dirección no es válida: {url}"))?;
    let mut hops = 0;
    let resp = loop {
        let addr = validate_target(&current).await?;
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(PAGE_TIMEOUT)
            .user_agent(BROWSER_UA);
        if let TargetHost::Domain(domain) = target_host(&current)? {
            builder = builder.resolve(&domain, addr);
        }
        let client = builder.build().map_err(|e| anyhow!("no se pudo preparar el pedido: {}", e.without_url()))?;
        let resp = client
            .get(current.clone())
            .header(ACCEPT, "text/html,application/xhtml+xml,text/plain;q=0.9,application/json;q=0.8,*/*;q=0.5")
            .header(ACCEPT_LANGUAGE, "es-AR,es;q=0.9,en;q=0.8")
            .send()
            .await
            .map_err(|e| page_net_error(e, &current))?;
        if resp.status().is_redirection() {
            let Some(location) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) else {
                bail!("la página redirige sin decir a dónde (HTTP {})", resp.status().as_u16());
            };
            hops += 1;
            if hops > MAX_REDIRECTS {
                bail!("demasiadas redirecciones (más de {MAX_REDIRECTS})");
            }
            current = current.join(location).with_context(|| format!("redirección inválida: {location}"))?;
            continue;
        }
        break resp;
    };

    let status = resp.status();
    if !status.is_success() {
        bail!("la página respondió HTTP {} ({current})", status.as_u16());
    }
    let content_type =
        resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let kind = content_kind(&content_type)?;

    let mut resp = resp;
    let mut body = Vec::new();
    let mut cut = false;
    while let Some(chunk) = resp.chunk().await.map_err(|e| page_net_error(e, &current))? {
        let room = MAX_BODY - body.len();
        if chunk.len() >= room {
            body.extend_from_slice(&chunk[..room]);
            cut = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }

    let raw = decode_body(&body, &content_type);
    let (title, text) = match kind {
        ContentKind::Html => html_to_text(&raw, Some(&current)),
        ContentKind::Xml => (None, html_to_text(&raw, None).1),
        ContentKind::Sniff if raw.trim_start().starts_with('<') => html_to_text(&raw, Some(&current)),
        ContentKind::Text | ContentKind::Sniff => (None, tidy_text(&raw)),
    };
    let (text, clipped) = clip_chars(&text, max_chars);
    Ok(Page { url: current.to_string(), title, text, truncated: cut || clipped })
}

fn page_net_error(e: reqwest::Error, url: &Url) -> anyhow::Error {
    let host = url.host_str().unwrap_or_default();
    if e.is_timeout() {
        anyhow!("{host} tardó demasiado en responder")
    } else if e.is_connect() {
        anyhow!("no se pudo conectar con {host}")
    } else {
        anyhow!("error de red con {host}: {}", e.without_url())
    }
}

#[derive(Debug, PartialEq)]
enum ContentKind {
    Html,
    Xml,
    Text,
    /// Sin `Content-Type`: se decide mirando el cuerpo.
    Sniff,
}

fn content_kind(content_type: &str) -> anyhow::Result<ContentKind> {
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    Ok(match mime {
        "" => ContentKind::Sniff,
        "text/html" | "application/xhtml+xml" => ContentKind::Html,
        "application/xml" | "text/xml" | "application/rss+xml" | "application/atom+xml" => ContentKind::Xml,
        "text/plain" | "application/json" | "text/markdown" | "text/csv" => ContentKind::Text,
        m if m.ends_with("+json") => ContentKind::Text,
        m => bail!("no es una página de texto ({m})"),
    })
}

/// Latin-1 / Windows-1252 se mapean byte a carácter; lo demás, UTF-8 con reemplazos.
fn decode_body(body: &[u8], content_type: &str) -> String {
    let charset = content_type
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("charset="))
        .next()
        .map(|c| c.trim_matches('"').to_ascii_lowercase());
    match charset.as_deref() {
        Some("iso-8859-1" | "latin1" | "latin-1" | "windows-1252" | "cp1252" | "iso-8859-15") => {
            body.iter().map(|&b| b as char).collect()
        }
        _ => String::from_utf8_lossy(body).into_owned(),
    }
}

/// Valida esquema, host e IP del destino y devuelve la dirección a la que clavar el pedido.
async fn validate_target(url: &Url) -> anyhow::Result<SocketAddr> {
    if !matches!(url.scheme(), "http" | "https") {
        bail!("sólo se pueden leer páginas http o https");
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = match target_host(url)? {
        TargetHost::Ip(ip) => vec![SocketAddr::new(ip, port)],
        TargetHost::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local") || d.ends_with(".ts.net") {
                bail!("no se pueden leer direcciones de la red local ({d})");
            }
            tokio::net::lookup_host((d.as_str(), port))
                .await
                .with_context(|| format!("no se encontró el sitio {d}"))?
                .collect()
        }
    };
    let Some(first) = addrs.first().copied() else {
        bail!("no se encontró la dirección de {}", url.host_str().unwrap_or_default());
    };
    // Si alguna de las IPs es interna se rechaza todo: no hay que mezclar.
    if let Some(bad) = addrs.iter().find(|a| !is_public_ip(a.ip())) {
        bail!("no se pueden leer direcciones de la red local o reservadas ({})", bad.ip());
    }
    Ok(first)
}

enum TargetHost {
    Ip(IpAddr),
    Domain(String),
}

/// Host de la URL (el parser ya normaliza las IPv4 raras como `2130706433`).
fn target_host(url: &Url) -> anyhow::Result<TargetHost> {
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(|| anyhow!("la dirección no tiene host"))?;
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return Ok(TargetHost::Ip(IpAddr::V6(v6.parse().context("IPv6 inválida")?)));
    }
    Ok(match host.parse::<Ipv4Addr>() {
        Ok(v4) => TargetHost::Ip(IpAddr::V4(v4)),
        Err(_) => TargetHost::Domain(host.to_string()),
    })
}

/// `true` si la IP es pública y ruteable en internet (no loopback, privada,
/// enlace local, CGNAT/Tailscale, multicast, documentación, etc.).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let reserved = a == 0                               // "esta red"
        || a == 10                                      // RFC 1918
        || a == 127                                     // loopback
        || (a == 100 && (64..128).contains(&b))         // CGNAT 100.64/10 (Tailscale)
        || (a == 169 && b == 254)                       // enlace local
        || (a == 172 && (16..32).contains(&b))          // RFC 1918
        || (a == 192 && b == 168)                       // RFC 1918
        || (a == 192 && b == 0 && c == 0)               // asignaciones IETF
        || (a == 192 && b == 0 && c == 2)               // documentación
        || (a == 192 && b == 88 && c == 99)             // relay 6to4
        || (a == 198 && (b == 18 || b == 19))           // benchmarks
        || (a == 198 && b == 51 && c == 100)            // documentación
        || (a == 203 && b == 0 && c == 113)             // documentación
        || a >= 224; // multicast, reservadas y broadcast
    !reserved
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    // IPv4 mapeada (::ffff:a.b.c.d) o NAT64 (64:ff9b::a.b.c.d): manda la IPv4 de adentro.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return is_public_v4(embedded_v4(seg[6], seg[7]));
    }
    // Sólo unicast global (2000::/3): deja afuera ::, ::1, fc00::/7, fe80::/10, ff00::/8, ::a.b.c.d…
    if seg[0] & 0xe000 != 0x2000 {
        return false;
    }
    if seg[0] == 0x2001 && (seg[1] == 0 || seg[1] == 0xdb8) {
        return false; // Teredo y documentación
    }
    if seg[0] & 0xfff0 == 0x3ff0 {
        return false; // documentación 3fff::/20
    }
    if seg[0] == 0x2002 {
        return is_public_v4(embedded_v4(seg[1], seg[2])); // 6to4
    }
    true
}

fn embedded_v4(hi: u16, lo: u16) -> Ipv4Addr {
    let [a, b] = hi.to_be_bytes();
    let [c, d] = lo.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

// ---------------------------------------------------------------------------
// HTML → texto
// ---------------------------------------------------------------------------

/// Elementos cuyo contenido no es texto para leer.
const SKIP: &[&str] =
    &["script", "style", "noscript", "svg", "head", "nav", "footer", "form", "template", "iframe", "select"];
/// Elementos de texto crudo: su contenido puede tener `<` sin ser etiquetas.
const RAW: &[&str] = &["script", "style", "textarea", "title", "xmp"];
const BLOCK: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "tr",
    "section",
    "article",
    "header",
    "main",
    "aside",
    "ul",
    "ol",
    "table",
    "blockquote",
    "pre",
    "hr",
    "dl",
    "dt",
    "dd",
    "figure",
    "figcaption",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "body",
    "details",
    "summary",
    "address",
    "caption",
    "tbody",
    "thead",
];

/// Convierte HTML en texto legible. Devuelve (título, texto).
fn html_to_text(html: &str, base: Option<&Url>) -> (Option<String>, String) {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut title = None;
    let mut skip: Vec<String> = Vec::new();
    let mut links: Vec<(Option<String>, usize)> = Vec::new();
    let mut pre = 0usize;
    let mut i = 0;
    while i < html.len() {
        let Some(rel) = html[i..].find('<') else {
            if skip.is_empty() {
                push_text(&mut out, &html[i..], pre > 0);
            }
            break;
        };
        if rel > 0 && skip.is_empty() {
            push_text(&mut out, &html[i..i + rel], pre > 0);
        }
        i += rel;
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i = lower[i + 4..].find("-->").map_or(html.len(), |p| i + 4 + p + 3);
            continue;
        }
        let Some((tag, end)) = parse_tag(html, i) else {
            if skip.is_empty() {
                out.push('<');
            }
            i += 1;
            continue;
        };
        i = end;
        if tag.name.starts_with('!') || tag.name.starts_with('?') {
            continue;
        }
        let name = tag.name.as_str();

        // Texto crudo: script, style, title…: se busca el cierre directo.
        if !tag.closing && !tag.self_closing && RAW.contains(&name) {
            let close = format!("</{name}");
            let content_end = lower[i..].find(&close).map_or(html.len(), |p| i + p);
            if name == "title" && title.is_none() {
                let t = collapse_ws(&decode_entities(&html[i..content_end]));
                if !t.is_empty() {
                    title = Some(t);
                }
            } else if name == "textarea" && skip.is_empty() {
                push_text(&mut out, &html[i..content_end], false);
            }
            i = lower[content_end..].find('>').map_or(html.len(), |p| content_end + p + 1);
            continue;
        }

        if !skip.is_empty() {
            if name == "body" && !tag.closing && skip.first().is_some_and(|s| s == "head") {
                skip.clear(); // `<head>` sin cerrar
            } else if tag.closing && skip.last().is_some_and(|s| s == name) {
                skip.pop();
            } else if !tag.closing && !tag.self_closing && SKIP.contains(&name) {
                skip.push(name.to_string());
            } else if !tag.closing && !tag.self_closing && skip.last().is_some_and(|s| s == name) {
                skip.push(name.to_string()); // mismo elemento anidado
            }
            continue;
        }
        if !tag.closing && !tag.self_closing && SKIP.contains(&name) {
            skip.push(name.to_string());
            continue;
        }

        match (name, tag.closing) {
            ("a", false) => {
                let href = tag.attr("href").and_then(|h| absolute_link(&h, base));
                links.push((href, out.len()));
            }
            ("a", true) => {
                if let Some((Some(href), start)) = links.pop() {
                    let text = out.get(start..).unwrap_or_default().trim().to_string();
                    if !text.is_empty() && text != href && text.trim_end_matches('/') != href.trim_end_matches('/') {
                        out.push_str(&format!(" ({href})"));
                    }
                }
            }
            ("img", false) => {
                if let Some(alt) = tag.attr("alt").map(|a| collapse_ws(&a)).filter(|a| !a.is_empty()) {
                    push_text(&mut out, &format!(" [{alt}] "), false);
                }
            }
            ("pre", false) => {
                pre += 1;
                out.push('\n');
            }
            ("pre", true) => {
                pre = pre.saturating_sub(1);
                out.push('\n');
            }
            ("li", false) => out.push_str("\n- "),
            ("li", true) => {}
            ("td" | "th", _) => out.push(' '),
            (h, false) if is_heading(h) => {
                let level = h[1..].parse::<usize>().unwrap_or(1);
                out.push_str("\n\n");
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            (h, true) if is_heading(h) => out.push_str("\n\n"),
            ("p", _) => out.push_str("\n\n"),
            (n, _) if BLOCK.contains(&n) => out.push('\n'),
            _ => {}
        }
    }
    (title, tidy_text(&out))
}

fn is_heading(name: &str) -> bool {
    name.len() == 2 && name.starts_with('h') && matches!(name.as_bytes()[1], b'1'..=b'6')
}

/// Texto de un nodo: entidades decodificadas y espacios juntados (salvo dentro de `<pre>`).
fn push_text(out: &mut String, raw: &str, keep_lines: bool) {
    let text = decode_entities(raw);
    if keep_lines {
        out.push_str(&text);
        return;
    }
    let mut last_space = out.ends_with(|c: char| c.is_whitespace()) || out.is_empty();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
}

/// Junta espacios por línea, recorta líneas y deja como mucho una línea en blanco seguida.
fn tidy_text(s: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in s.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = if line == "-" { String::new() } else { line };
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(&line);
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Un enlace sólo se muestra si es (o se resuelve a) http(s) absoluto.
fn absolute_link(href: &str, base: Option<&Url>) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let url = match base {
        Some(b) => b.join(href).ok()?,
        None => Url::parse(href).ok()?,
    };
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

struct Tag {
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: String,
}

impl Tag {
    /// Valor de un atributo (entidades decodificadas).
    fn attr(&self, name: &str) -> Option<String> {
        let bytes = self.attrs.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
                i += 1;
            }
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
                i += 1;
            }
            let key = &self.attrs[start..i];
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut value = None;
            if i < bytes.len() && bytes[i] == b'=' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                    let q = bytes[i];
                    let vstart = i + 1;
                    i = vstart;
                    while i < bytes.len() && bytes[i] != q {
                        i += 1;
                    }
                    value = Some(&self.attrs[vstart..i]);
                    i += 1;
                } else {
                    let vstart = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    value = Some(&self.attrs[vstart..i]);
                }
            }
            if key.eq_ignore_ascii_case(name) {
                return Some(decode_entities(value.unwrap_or_default()));
            }
            if start == i {
                i += 1;
            }
        }
        None
    }
}

/// Lee una etiqueta que empieza en `start` (`<`). Devuelve la etiqueta y dónde termina.
fn parse_tag(html: &str, start: usize) -> Option<(Tag, usize)> {
    let bytes = html.as_bytes();
    let mut i = start + 1;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let first = *bytes.get(i)?;
    if !(first.is_ascii_alphabetic() || (!closing && (first == b'!' || first == b'?'))) {
        return None;
    }
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
    let name = html[name_start..i].to_ascii_lowercase();
    let attrs_start = i;
    let mut quote = None;
    while i < bytes.len() {
        match (quote, bytes[i]) {
            (None, b'"' | b'\'') => quote = Some(bytes[i]),
            (Some(q), c) if c == q => quote = None,
            (None, b'>') => break,
            _ => {}
        }
        i += 1;
    }
    let attrs = html[attrs_start..i.min(html.len())].to_string();
    let self_closing =
        attrs.trim_end().ends_with('/') || matches!(name.as_str(), "br" | "hr" | "img" | "meta" | "link" | "input");
    Some((Tag { name, closing, self_closing, attrs }, (i + 1).min(html.len())))
}

/// Decodifica las entidades HTML más comunes y las numéricas.
fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|p| p + 1);
        let decoded = end.filter(|&e| e > 1 && e <= 12).and_then(|e| {
            let name = &rest[1..e];
            let ch = if let Some(num) = name.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse::<u32>().ok(),
                };
                n.map(|n| char::from_u32(n).filter(|c| *c != '\0').unwrap_or('\u{FFFD}'))
            } else {
                named_entity(name)
            }?;
            let consumed = if rest[e..].starts_with(';') { e + 1 } else { e };
            Some((ch, consumed))
        });
        match decoded {
            Some((ch, consumed)) => {
                out.push(ch);
                rest = &rest[consumed..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "euro" => '€',
        "times" => '×',
        "iexcl" => '¡',
        "iquest" => '¿',
        "aacute" => 'á',
        "eacute" => 'é',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "Aacute" => 'Á',
        "Eacute" => 'É',
        "Iacute" => 'Í',
        "Oacute" => 'Ó',
        "Uacute" => 'Ú',
        "ntilde" => 'ñ',
        "Ntilde" => 'Ñ',
        "uuml" => 'ü',
        "Uuml" => 'Ü',
        "ccedil" => 'ç',
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Herramientas para el modelo
// ---------------------------------------------------------------------------

/// Definición de `web_search` y `read_page` (formato OpenAI).
pub fn tools() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Search the web and get a list of results (title, URL and snippet). Use it for current \
                                information or anything you don't know; then use read_page on the most relevant URLs \
                                to read them before answering.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "What to search for, as you would type it in a search engine." },
                        "limit": { "type": "integer", "description": "How many results to return (1-10, default 5)." }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_page",
                "description": "Fetch a public web page (http/https) and get its readable text, without scripts, menus \
                                or styling. Long pages are truncated. Local network addresses are not allowed.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "description": "Absolute http(s) URL of the page." }
                    },
                    "required": ["url"]
                }
            }
        }
    ])
}

/// Texto que recibe el modelo con los resultados de `web_search`.
pub fn format_results(query: &str, results: &[WebSearchResult]) -> String {
    if results.is_empty() {
        return format!("No results for \"{query}\".");
    }
    let mut out = format!("Results for \"{query}\":\n");
    for (i, r) in results.iter().enumerate() {
        out.push_str(&format!("\n{}. {}\n   {}", i + 1, r.title, r.url));
        if !r.snippet.is_empty() {
            out.push_str(&format!("\n   {}", r.snippet));
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// Texto que recibe el modelo con una página leída por `read_page`.
pub fn format_page(page: &Page) -> String {
    let mut out = String::new();
    if let Some(title) = &page.title {
        out.push_str(&format!("Title: {title}\n"));
    }
    out.push_str(&format!("URL: {}\n\n", page.url));
    if page.text.is_empty() {
        out.push_str("(The page has no readable text; it may need JavaScript.)");
    } else {
        out.push_str(&page.text);
    }
    if page.truncated {
        out.push_str("\n\n[Page truncated.]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn public_ips() {
        for s in [
            "1.1.1.1",
            "8.8.8.8",
            "151.101.1.140",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1111",
            "2a00:1450::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            assert!(is_public_ip(ip(s)), "{s} debería ser pública");
        }
    }

    #[test]
    fn non_public_ips() {
        for s in [
            "127.0.0.1",
            "127.8.9.1",
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.100",
            "100.127.255.255",
            "224.0.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "240.0.0.1",
            "192.0.2.1",
            "198.51.100.7",
            "203.0.113.9",
            "198.18.0.1",
            "192.0.0.8",
            "::",
            "::1",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:100.64.1.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
            "2002:c0a8:0101::1",
            "2001::1",
            "3fff::1",
            "100::1",
            "fec0::1",
        ] {
            assert!(!is_public_ip(ip(s)), "{s} no debería ser pública");
        }
    }

    #[tokio::test]
    async fn rejects_local_targets() {
        for u in [
            "http://127.0.0.1/",
            "http://[::1]:8080/",
            "http://2130706433/",
            "http://localhost/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "http://100.101.102.103/",
        ] {
            let url = Url::parse(u).unwrap();
            assert!(validate_target(&url).await.is_err(), "{u} debería rechazarse");
        }
        let err = read_page(&reqwest::Client::new(), "http://192.168.0.1/admin", 100).await.unwrap_err();
        assert!(err.to_string().contains("red local"), "{err}");
    }

    #[test]
    fn uddg_decoding() {
        assert_eq!(
            decode_ddg_href(
                "//duckduckgo.com/l/?uddg=https%3A%2F%2Fes.wikipedia.org%2Fwiki%2FCaf%C3%A9_(bebida)&amp;rut=abc"
            ),
            "https://es.wikipedia.org/wiki/Café_(bebida)"
        );
        assert_eq!(decode_ddg_href("https://example.com/a?b=1&amp;c=2"), "https://example.com/a?b=1&c=2");
        assert_eq!(decode_ddg_href("//example.com/x"), "https://example.com/x");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("100%25%20ok%zz"), "100% ok%zz");
    }

    #[test]
    fn ddg_parsing() {
        let html = r##"
<div class="result results_links result--ad">
  <h2 class="result__title"><a rel="nofollow" class="result__a" href="https://duckduckgo.com/y.js?ad_domain=x.com&amp;u3=1">Anuncio</a></h2>
  <a class="result__snippet" href="#">Comprá ya</a>
</div>
<div class="result results_links results_links_deep web-result ">
  <h2 class="result__title">
    <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.debian.org%2F&amp;rut=1">Debian -- The <b>Universal</b> Operating System</a>
  </h2>
  <a class="result__url" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.debian.org%2F">www.debian.org</a>
  <a class="result__snippet" href="//duckduckgo.com/l/?uddg=x"><b>Debian</b> is a free &amp; open   operating system.</a>
</div>
<div class="result results_links web-result">
  <h2 class="result__title"><a class="result__a" rel="nofollow" href="https://en.wikipedia.org/wiki/Debian">Debian - Wikipedia</a></h2>
</div>"##;
        let mut results = parse_ddg(html);
        assert_eq!(results.len(), 2);
        for r in &mut results {
            r.title = clean_snippet(&r.title, 300);
            r.snippet = clean_snippet(&r.snippet, MAX_SNIPPET);
        }
        assert_eq!(results[0].title, "Debian -- The Universal Operating System");
        assert_eq!(results[0].url, "https://www.debian.org/");
        assert_eq!(results[0].snippet, "Debian is a free & open operating system.");
        assert_eq!(results[1].url, "https://en.wikipedia.org/wiki/Debian");
        assert_eq!(results[1].snippet, "");
    }

    #[test]
    fn brave_and_tavily_parsing() {
        let brave = json!({"web": {"results": [{"title": "T", "url": "https://a.com", "description": "<strong>hola</strong> mundo", "extra": 1}]}});
        let r = parse_brave(&brave);
        assert_eq!(r.len(), 1);
        assert_eq!(clean_snippet(&r[0].snippet, 100), "hola mundo");
        let tavily =
            json!({"query": "q", "results": [{"title": "T2", "url": "https://b.com", "content": "c", "score": 0.9}]});
        let r = parse_tavily(&tavily);
        assert_eq!(r[0].url, "https://b.com");
        assert_eq!(r[0].snippet, "c");
        assert!(parse_brave(&json!({})).is_empty());
    }

    #[test]
    fn entities() {
        assert_eq!(decode_entities("a &amp; b &lt;c&gt; &quot;d&quot; &#39;e&#39;"), "a & b <c> \"d\" 'e'");
        assert_eq!(decode_entities("&#241;and&#xFA; &#X1F600; caf&eacute;&nbsp;ok"), "ñandú 😀 café ok");
        assert_eq!(decode_entities("AT&T &unknown; & fin &"), "AT&T &unknown; & fin &");
        assert_eq!(decode_entities("&amp;amp;"), "&amp;");
        assert_eq!(decode_entities("&#0; &#xD800;"), "\u{FFFD} \u{FFFD}");
    }

    #[test]
    fn html_to_text_basic() {
        let html = r#"<!DOCTYPE html><html><head><title>Mi  página &amp; más</title>
<style>body { color: red }</style><script>var x = "<p>no</p>";</script></head>
<body><nav><ul><li><a href="/">Inicio</a></li></ul></nav>
<h1>Hola   mundo</h1><p>Primer <b>párrafo</b> con <a href="https://example.com/x">un enlace</a>
y <a href="https://example.com/">https://example.com/</a>.</p>
<!-- comentario <p>oculto</p> -->
<ul><li>uno</li><li>dos &lt;3</li></ul>
<h2>Sub</h2><div>a<br>b</div><a href="/rel">relativo</a> <a href="javascript:void(0)">js</a>
<pre>  código
  indentado</pre>
<footer>pie</footer><form><input name=q><button>Buscar</button></form><noscript>activá JS</noscript></body></html>"#;
        let base = Url::parse("https://site.com/dir/page").unwrap();
        let (title, text) = html_to_text(html, Some(&base));
        assert_eq!(title.as_deref(), Some("Mi página & más"));
        let expected = "# Hola mundo\n\n\
Primer párrafo con un enlace (https://example.com/x) y https://example.com/.\n\n\
- uno\n- dos <3\n\n\
## Sub\n\n\
a\nb\nrelativo (https://site.com/rel) js\n\
código\nindentado";
        assert_eq!(text, expected);
        for bad in ["color", "var x", "Inicio", "pie", "Buscar", "oculto", "activá JS"] {
            assert!(!text.contains(bad), "no debería contener {bad:?}: {text}");
        }
    }

    #[test]
    fn html_to_text_quirks() {
        // `<head>` sin cerrar, svg anidado, `<` suelto, atributos con `>` entre comillas.
        let html = r#"<head><title>T</title><meta charset=utf-8><body><p data-x="a>b">1 < 2</p><svg><g><text>no</text></g></svg><p>fin</p>"#;
        let (title, text) = html_to_text(html, None);
        assert_eq!(title.as_deref(), Some("T"));
        assert_eq!(text, "1 < 2\n\nfin");
    }

    #[test]
    fn content_kinds_and_charset() {
        assert_eq!(content_kind("text/html; charset=utf-8").unwrap(), ContentKind::Html);
        assert_eq!(content_kind("application/json").unwrap(), ContentKind::Text);
        assert_eq!(content_kind("").unwrap(), ContentKind::Sniff);
        let err = content_kind("image/png").unwrap_err().to_string();
        assert_eq!(err, "no es una página de texto (image/png)");
        assert_eq!(decode_body(&[0x63, 0x61, 0x66, 0xe9], "text/html; charset=ISO-8859-1"), "café");
        assert_eq!(decode_body("café".as_bytes(), "text/html"), "café");
    }

    #[test]
    fn clipping_counts_chars() {
        let (s, cut) = clip_chars("ñañañaña", 4);
        assert_eq!(s, "ñaña…");
        assert!(cut);
        assert_eq!(clip_chars("hola", 4), ("hola".to_string(), false));
    }

    #[test]
    fn formatting() {
        let results = vec![WebSearchResult { title: "T".into(), url: "https://a.com".into(), snippet: "s".into() }];
        assert_eq!(format_results("q", &results), "Results for \"q\":\n\n1. T\n   https://a.com\n   s");
        assert_eq!(format_results("q", &[]), "No results for \"q\".");
        let page = Page { url: "https://a.com/".into(), title: Some("A".into()), text: "hola".into(), truncated: true };
        assert_eq!(format_page(&page), "Title: A\nURL: https://a.com/\n\nhola\n\n[Page truncated.]");
        assert_eq!(tools().as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    #[ignore = "usa la red"]
    async fn live_duckduckgo() {
        let http = reqwest::Client::new();
        let r = search(&http, WebSearchProvider::DuckDuckGo, None, "debian linux", 5).await.unwrap();
        println!("{}", format_results("debian linux", &r));
        assert!(!r.is_empty());
    }

    #[tokio::test]
    #[ignore = "usa la red"]
    async fn live_read_page() {
        let page = read_page(&reqwest::Client::new(), "https://www.debian.org/", 3000).await.unwrap();
        println!("{}", format_page(&page));
        assert!(page.text.contains("Debian"));
    }
}
