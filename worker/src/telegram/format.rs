//! Markdown del agente → HTML de Telegram.
//!
//! Telegram acepta un HTML muy chico (b, i, u, s, code, pre, a, blockquote) y
//! rechaza el mensaje entero si una etiqueta queda abierta o mal anidada. Por
//! eso el formato en línea se arma por recursión: cada etiqueta se abre sólo
//! cuando ya se encontró su cierre, así la salida siempre queda bien formada.
//! Ante la duda (un `*` suelto, snake_case…) el texto queda literal.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

/// Hasta cuántos niveles de formato anidado se interpretan.
const MAX_DEPTH: u8 = 12;
const RULE: &str = "——————";

/// Markdown (estilo GitHub, como lo escriben los modelos) → HTML de Telegram.
pub fn to_html(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut blank = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            blank = true;
            i += 1;
            continue;
        }
        let block = if let Some(fence) = Fence::open(line) {
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !fence.closes(lines[i]) {
                code.push(strip_indent(lines[i], fence.indent));
                i += 1;
            }
            i += 1; // el cierre (si no había, ya se terminó el texto)
            code_block(&fence.lang, &code.join("\n"))
        } else if is_table_start(&lines, i) {
            let mut rows = vec![lines[i]];
            i += 2; // encabezado y separador
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(lines[i]);
                i += 1;
            }
            table(&rows)
        } else if is_quote(line) {
            let mut quoted = Vec::new();
            while i < lines.len() && is_quote(lines[i]) {
                quoted.push(lines[i]);
                i += 1;
            }
            quote(&quoted)
        } else {
            i += 1;
            render_line(line, Ctx::default())
        };
        if blank && !out.is_empty() {
            out.push(String::new());
        }
        blank = false;
        out.push(block);
    }
    out.join("\n")
}

/// Texto plano de respaldo: saca las marcas de Markdown más visibles.
pub fn to_plain(markdown: &str) -> String {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}#{1,6}\s+").unwrap());
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)[-*+]\s+").unwrap());
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"!?\[([^\]\n]*)\]\(\s*<?([^)\s>]*)>?(?:\s+"[^"]*")?\s*\)"#).unwrap());
    static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(\S(?:.*?\S)?)\*\*").unwrap());
    static STRIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"~~(\S(?:.*?\S)?)~~").unwrap());
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]+)`").unwrap());

    let mut out = Vec::new();
    let mut fence: Option<Fence> = None;
    for line in markdown.lines() {
        if let Some(f) = &fence {
            if f.closes(line) {
                fence = None;
            } else {
                out.push(line.to_string());
            }
            continue;
        }
        if let Some(f) = Fence::open(line) {
            fence = Some(f);
            continue;
        }
        if is_rule(line) {
            out.push(RULE.to_string());
            continue;
        }
        let line = HEADING.replace(line, "");
        let line = BULLET.replace(&line, "$1• ");
        let line = LINK.replace_all(&line, |c: &regex::Captures| {
            let (text, url) = (&c[1], &c[2]);
            if text.is_empty() || text == url {
                url.to_string()
            } else if url.is_empty() {
                text.to_string()
            } else {
                format!("{text} ({url})")
            }
        });
        let line = BOLD.replace_all(&line, "$1");
        let line = STRIKE.replace_all(&line, "$1");
        let line = CODE.replace_all(&line, "$1");
        out.push(line.trim_end().to_string());
    }
    out.join("\n").trim().to_string()
}

/// Corta el Markdown en pedazos cuyo HTML entra en `max_html` (medido en
/// unidades UTF-16, como cuenta Telegram: nunca en bytes). Corta en líneas en
/// blanco, después en saltos de línea, y nunca adentro de un bloque de código
/// salvo que el bloque solo no entre (entonces lo parte y repite las vallas).
pub fn split_markdown(markdown: &str, max_html: usize) -> Vec<String> {
    let max = max_html.max(64);
    let mut units: Vec<(String, usize)> = Vec::new();
    for block in blocks(markdown) {
        let len = html_len(&block.text);
        if len <= max {
            units.push((block.text, len));
            continue;
        }
        let pieces = match &block.fence {
            Some((open, close, body)) => split_code(open, close, body, max),
            None => split_lines(&block.text, max),
        };
        units.extend(pieces.into_iter().map(|p| {
            let len = html_len(&p);
            (p, len)
        }));
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0;
    for (text, len) in units {
        if current.is_empty() {
            (current, current_len) = (text, len);
        } else if current_len + 2 + len <= max {
            current.push_str("\n\n");
            current.push_str(&text);
            current_len += 2 + len;
        } else {
            chunks.push(std::mem::replace(&mut current, text));
            current_len = len;
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Largo del HTML como lo cuenta Telegram (UTF-16).
fn html_len(markdown: &str) -> usize {
    to_html(markdown).encode_utf16().count()
}

// ---------------------------------------------------------------------------
// Bloques
// ---------------------------------------------------------------------------

struct Fence {
    ch: char,
    len: usize,
    indent: usize,
    lang: String,
}

impl Fence {
    fn open(line: &str) -> Option<Fence> {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 3 {
            return None;
        }
        let rest = &line[indent..];
        let ch = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let len = rest.chars().take_while(|c| *c == ch).count();
        if len < 3 {
            return None;
        }
        let info = rest[len..].trim();
        if ch == '`' && info.contains('`') {
            return None;
        }
        let lang: String = info
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "+-_#.".contains(*c))
            .take(32)
            .collect();
        Some(Fence { ch, len, indent, lang })
    }

    fn closes(&self, line: &str) -> bool {
        let t = line.trim();
        line.len() - line.trim_start_matches(' ').len() <= 3
            && t.chars().count() >= self.len
            && t.chars().all(|c| c == self.ch)
    }
}

fn strip_indent(line: &str, indent: usize) -> &str {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    &line[spaces.min(indent)..]
}

fn code_block(lang: &str, code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    if lang.is_empty() {
        format!("<pre>{}</pre>", escape(code))
    } else {
        format!("<pre><code class=\"language-{}\">{}</code></pre>", escape_attr(lang), escape(code))
    }
}

fn is_quote(line: &str) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    indent <= 3 && line[indent..].starts_with('>')
}

fn quote(lines: &[&str]) -> String {
    let rendered: Vec<String> = lines
        .iter()
        .map(|line| {
            // Las citas anidadas se aplanan: Telegram no permite blockquote adentro de otro.
            let mut rest = line.trim_start();
            while let Some(r) = rest.strip_prefix('>') {
                rest = r.strip_prefix(' ').unwrap_or(r).trim_start_matches(' ');
            }
            if rest.trim().is_empty() { String::new() } else { render_line(rest, Ctx::default()) }
        })
        .collect();
    let start = rendered.iter().position(|l| !l.is_empty());
    let end = rendered.iter().rposition(|l| !l.is_empty());
    match (start, end) {
        (Some(s), Some(e)) => format!("<blockquote>{}</blockquote>", rendered[s..=e].join("\n")),
        _ => String::new(),
    }
}

static TABLE_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\|?(\s*:?-+:?\s*\|)+\s*(:?-+:?)?\s*$").unwrap());

fn is_table_start(lines: &[&str], i: usize) -> bool {
    lines[i].contains('|') && lines.get(i + 1).is_some_and(|l| TABLE_SEP.is_match(l))
}

/// Las tablas van en monoespaciado, con las columnas alineadas.
fn table(rows: &[&str]) -> String {
    let rows: Vec<Vec<String>> = rows.iter().map(|r| table_cells(r)).collect();
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; cols];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let fmt_row = |row: &Vec<String>| {
        let cells: Vec<String> = (0..cols)
            .map(|c| {
                let cell = row.get(c).map(String::as_str).unwrap_or_default();
                format!("{cell}{}", " ".repeat(widths[c] - cell.chars().count()))
            })
            .collect();
        cells.join(" | ").trim_end().to_string()
    };
    let mut lines = vec![fmt_row(&rows[0])];
    lines.push(widths.iter().map(|w| "-".repeat((*w).max(1))).collect::<Vec<_>>().join("-+-"));
    lines.extend(rows[1..].iter().map(fmt_row));
    format!("<pre>{}</pre>", escape(&lines.join("\n")))
}

fn table_cells(row: &str) -> Vec<String> {
    let mut t = row.trim();
    t = t.strip_prefix('|').unwrap_or(t);
    if t.ends_with('|') && !t.ends_with("\\|") {
        t = &t[..t.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    cells.push(cell);
    cells.iter().map(|c| to_plain(c.trim())).collect()
}

fn is_rule(line: &str) -> bool {
    static RULE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}([-*_])(\s*[-*_]){2,}\s*$").unwrap());
    let t: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    RULE_RE.is_match(line) && t.iter().all(|c| *c == t[0])
}

/// Una línea suelta: título, regla, ítem de lista o párrafo.
fn render_line(line: &str, ctx: Ctx) -> String {
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}#{1,6}(?:\s+(.*?))?(?:\s+#+)?\s*$").unwrap());
    static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)[-*+]\s+\[([ xX])\]\s+(.*)$").unwrap());
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)[-*+]\s+(.*)$").unwrap());
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)(\d{1,9})([.)])\s+(.*)$").unwrap());

    if let Some(c) = HEADING.captures(line) {
        let text = c.get(1).map_or("", |m| m.as_str());
        if text.is_empty() {
            return String::new();
        }
        return format!("<b>{}</b>", inline(text, Ctx { bold: true, ..ctx }));
    }
    if is_rule(line) {
        return RULE.to_string();
    }
    if let Some(c) = TASK.captures(line) {
        let mark = if &c[2] == " " { "☐" } else { "☑" };
        return format!("{}{mark} {}", indent(&c[1]), inline(&c[3], ctx));
    }
    if let Some(c) = BULLET.captures(line) {
        return format!("{}• {}", indent(&c[1]), inline(&c[2], ctx));
    }
    if let Some(c) = NUMBERED.captures(line) {
        return format!("{}{}{} {}", indent(&c[1]), &c[2], &c[3], inline(&c[4], ctx));
    }
    inline(line.trim_end(), ctx)
}

fn indent(ws: &str) -> String {
    let cols: usize = ws.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    " ".repeat(cols.min(12))
}

// ---------------------------------------------------------------------------
// Formato en línea
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Ctx {
    bold: bool,
    italic: bool,
    strike: bool,
    link: bool,
    depth: u8,
}

fn inline(text: &str, ctx: Ctx) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut r =
        Inline { c: &chars, memo: HashMap::new(), budget: 200_000, out: String::with_capacity(text.len() + 16) };
    r.render(0, chars.len(), ctx);
    r.out
}

/// (desde, hasta, delimitador, largo).
type MemoKey = (usize, usize, char, usize);

struct Inline<'a> {
    c: &'a [char],
    /// (desde, hasta, delimitador, largo) → tira de cierre encontrada (inicio, largo).
    memo: HashMap<MemoKey, Option<(usize, usize)>>,
    /// Pasos de búsqueda que quedan: con texto patológico se corta y queda literal.
    budget: usize,
    out: String,
}

impl Inline<'_> {
    fn render(&mut self, start: usize, end: usize, ctx: Ctx) {
        let c = self.c;
        let mut i = start;
        while i < end {
            let ch = c[i];
            match ch {
                '\\' if i + 1 < end && c[i + 1].is_ascii_punctuation() => {
                    push_escaped(&mut self.out, c[i + 1]);
                    i += 2;
                }
                '`' => match code_span(c, i, end) {
                    Some((a, b, next)) => {
                        self.out.push_str("<code>");
                        for &ch in &c[a..b] {
                            push_escaped(&mut self.out, ch);
                        }
                        self.out.push_str("</code>");
                        i = next;
                    }
                    None => {
                        let r = run_len(c, i, end, '`');
                        self.out.extend(std::iter::repeat_n('`', r));
                        i += r;
                    }
                },
                '[' | '!' if !ctx.link && parse_link(c, i, end).is_some() => {
                    let link = parse_link(c, i, end).unwrap();
                    self.link(&link, ctx);
                    i = link.end;
                }
                '<' if !ctx.link && autolink(c, i, end).is_some() => {
                    let (url, next) = autolink(c, i, end).unwrap();
                    self.out.push_str(&format!("<a href=\"{}\">{}</a>", escape_attr(&url), escape(&url)));
                    i = next;
                }
                'h' if url_start(c, i, end) => {
                    let next = url_end(c, i, end);
                    for &ch in &c[i..next] {
                        push_escaped(&mut self.out, ch);
                    }
                    i = next;
                }
                '*' | '_' | '~' => i = self.emphasis(i, end, ctx),
                _ => {
                    push_escaped(&mut self.out, ch);
                    i += 1;
                }
            }
        }
    }

    fn link(&mut self, link: &Link, ctx: Ctx) {
        let inner = Ctx { link: true, depth: ctx.depth + 1, ..ctx };
        let text_empty = self.c[link.text.0..link.text.1].iter().all(|c| c.is_whitespace());
        if allowed_url(&link.url) {
            self.out.push_str(&format!("<a href=\"{}\">", escape_attr(&link.url)));
            if text_empty {
                self.out.push_str(&escape(&link.url));
            } else {
                self.render(link.text.0, link.text.1, inner);
            }
            self.out.push_str("</a>");
        } else {
            let text: String = self.c[link.text.0..link.text.1].iter().collect();
            if !text_empty {
                self.render(link.text.0, link.text.1, inner);
            }
            if !link.url.is_empty() && text.trim() != link.url {
                if !text_empty {
                    self.out.push(' ');
                }
                self.out.push('(');
                self.out.push_str(&escape(&link.url));
                self.out.push(')');
            }
        }
    }

    /// Intenta abrir un énfasis en `i`; devuelve dónde seguir.
    fn emphasis(&mut self, i: usize, end: usize, ctx: Ctx) -> usize {
        let c = self.c;
        let d = c[i];
        let r = run_len(c, i, end, d);
        let prev = if i > 0 { Some(c[i - 1]) } else { None };
        let next = c.get(i + r).copied().filter(|_| i + r < end);
        let n = delim_size(d, r);
        if let Some(n) = n
            && ctx.depth < MAX_DEPTH
            && can_open(d, prev, next, n)
            && let Some((run, run_len)) = self.find_close(i + n, end, d, n, 0)
        {
            // Si el cierre es una tira más larga (`***`), se usan sus últimos `n`.
            let close = run + run_len - n;
            let (tag, active) = match (d, n) {
                ('~', _) => ("s", ctx.strike),
                (_, 2) => ("b", ctx.bold),
                _ => ("i", ctx.italic),
            };
            let inner = Ctx {
                bold: ctx.bold || tag == "b",
                italic: ctx.italic || tag == "i",
                strike: ctx.strike || tag == "s",
                depth: ctx.depth + 1,
                ..ctx
            };
            // Si la misma etiqueta ya está abierta, no se repite (las marcas se consumen igual).
            if !active {
                self.out.push_str(&format!("<{tag}>"));
            }
            self.render(i + n, close, inner);
            if !active {
                self.out.push_str(&format!("</{tag}>"));
            }
            return close + n;
        }
        self.out.extend(std::iter::repeat_n(d, r));
        i + r
    }

    /// Busca el cierre de un delimitador `d` de largo `n` entre `from` y `end`,
    /// salteando código, enlaces, URLs y otros énfasis completos.
    fn find_close(&mut self, from: usize, end: usize, d: char, n: usize, depth: u8) -> Option<(usize, usize)> {
        let key = (from, end, d, n);
        if let Some(hit) = self.memo.get(&key) {
            return *hit;
        }
        let found = self.scan_close(from, end, d, n, depth);
        self.memo.insert(key, found);
        found
    }

    fn scan_close(&mut self, from: usize, end: usize, d: char, n: usize, depth: u8) -> Option<(usize, usize)> {
        let c = self.c;
        let mut j = from;
        while j < end {
            if self.budget == 0 {
                return None;
            }
            self.budget -= 1;
            let ch = c[j];
            match ch {
                '\\' => j += 2,
                '`' => j = code_span(c, j, end).map_or(j + run_len(c, j, end, '`'), |(_, _, next)| next),
                '[' | '!' if parse_link(c, j, end).is_some() => j = parse_link(c, j, end).unwrap().end,
                'h' if url_start(c, j, end) => j = url_end(c, j, end),
                '*' | '_' | '~' => {
                    let r = run_len(c, j, end, ch);
                    let prev = if j > 0 { Some(c[j - 1]) } else { None };
                    let next = c.get(j + r).copied().filter(|_| j + r < end);
                    if ch == d && j > from && r >= n && delim_size(ch, r).is_some() && can_close(ch, prev, next, n) {
                        return Some((j, r));
                    }
                    if let Some(n2) = delim_size(ch, r)
                        && depth < MAX_DEPTH
                        && can_open(ch, prev, next, n2)
                        && let Some((close, _)) = self.find_close(j + n2, end, ch, n2, depth + 1)
                    {
                        // El énfasis anidado usa los primeros caracteres de su tira de cierre.
                        j = close + n2;
                        continue;
                    }
                    j += r;
                }
                _ => j += 1,
            }
        }
        None
    }
}

/// Cuántos caracteres del delimitador se usan (`None`: no es delimitador).
fn delim_size(d: char, run: usize) -> Option<usize> {
    match (d, run) {
        ('~', 2) => Some(2),
        ('~', _) => None,
        (_, 1) => Some(1),
        _ => Some(2),
    }
}

/// `_` y `*` simple no abren adentro de una palabra (snake_case, 2*3*4).
fn can_open(d: char, prev: Option<char>, next: Option<char>, n: usize) -> bool {
    let Some(next) = next else { return false };
    if next.is_whitespace() {
        return false;
    }
    let intraword = prev.is_some_and(|p| p.is_alphanumeric());
    !(intraword && (d == '_' || n == 1))
}

fn can_close(d: char, prev: Option<char>, next: Option<char>, n: usize) -> bool {
    let Some(prev) = prev else { return false };
    if prev.is_whitespace() {
        return false;
    }
    let intraword = next.is_some_and(|c| c.is_alphanumeric());
    !(intraword && (d == '_' || n == 1))
}

fn run_len(c: &[char], i: usize, end: usize, ch: char) -> usize {
    c[i..end].iter().take_while(|x| **x == ch).count()
}

/// Código en línea: (inicio del contenido, fin del contenido, siguiente índice).
fn code_span(c: &[char], i: usize, end: usize) -> Option<(usize, usize, usize)> {
    let r = run_len(c, i, end, '`');
    let mut j = i + r;
    while j < end {
        if c[j] == '`' {
            let r2 = run_len(c, j, end, '`');
            if r2 == r {
                let (mut a, mut b) = (i + r, j);
                if b - a >= 2 && c[a] == ' ' && c[b - 1] == ' ' && c[a..b].iter().any(|x| *x != ' ') {
                    a += 1;
                    b -= 1;
                }
                if a == b {
                    return None;
                }
                return Some((a, b, j + r2));
            }
            j += r2;
        } else {
            j += 1;
        }
    }
    None
}

struct Link {
    text: (usize, usize),
    url: String,
    end: usize,
}

/// `[texto](url "título")` o `![alt](url)`.
fn parse_link(c: &[char], i: usize, end: usize) -> Option<Link> {
    let open = if c[i] == '!' { i + 1 } else { i };
    if c.get(open) != Some(&'[') || open >= end {
        return None;
    }
    let mut depth = 0;
    let mut j = open;
    let close = loop {
        if j >= end {
            return None;
        }
        match c[j] {
            '\\' => j += 1,
            '`' => {
                if let Some((_, _, next)) = code_span(c, j, end) {
                    j = next;
                    continue;
                }
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if c.get(close + 1) != Some(&'(') || close + 1 >= end {
        return None;
    }
    let mut depth = 0;
    let mut k = close + 1;
    let paren = loop {
        if k >= end {
            return None;
        }
        match c[k] {
            '\\' => k += 1,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break k;
                }
            }
            _ => {}
        }
        k += 1;
    };
    let raw: String = c[close + 2..paren].iter().collect();
    let raw = raw.trim();
    let url = if let Some(rest) = raw.strip_prefix('<') {
        rest.split('>').next().unwrap_or_default()
    } else {
        raw.split_whitespace().next().unwrap_or_default()
    };
    if url.contains('\n') {
        return None;
    }
    Some(Link { text: (open + 1, close), url: url.to_string(), end: paren + 1 })
}

/// `<https://…>`.
fn autolink(c: &[char], i: usize, end: usize) -> Option<(String, usize)> {
    let close = (i + 1..end).find(|&j| c[j] == '>' || c[j] == '<' || c[j].is_whitespace())?;
    if c[close] != '>' {
        return None;
    }
    let url: String = c[i + 1..close].iter().collect();
    allowed_url(&url).then_some((url, close + 1))
}

fn allowed_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "tg://"].iter().any(|p| lower.starts_with(p) && lower.len() > p.len())
}

fn url_start(c: &[char], i: usize, end: usize) -> bool {
    let at = |p: &str| p.chars().enumerate().all(|(k, ch)| i + k < end && c[i + k] == ch);
    (i == 0 || !c[i - 1].is_alphanumeric()) && (at("http://") || at("https://"))
}

/// Las URLs sueltas se dejan literales (Telegram las detecta solo) para que
/// sus `_` no se tomen como cursiva.
fn url_end(c: &[char], i: usize, end: usize) -> usize {
    let mut j = i;
    while j < end && !c[j].is_whitespace() && !matches!(c[j], '<' | '>' | '`' | '"' | '*') {
        j += 1;
    }
    j
}

fn push_escaped(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        _ => out.push(ch),
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        push_escaped(&mut out, ch);
    }
    out
}

fn escape_attr(s: &str) -> String {
    escape(s).replace('"', "&quot;")
}

// ---------------------------------------------------------------------------
// Partido en mensajes
// ---------------------------------------------------------------------------

struct Block {
    text: String,
    /// Bloque de código: (valla de apertura, valla de cierre, líneas).
    fence: Option<(String, String, Vec<String>)>,
}

/// Bloques separados por líneas en blanco; cada bloque de código es uno aparte.
fn blocks(markdown: &str) -> Vec<Block> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block { text: para.join("\n"), fence: None });
            para.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(fence) = Fence::open(line) {
            flush(&mut para, &mut out);
            let mut body = Vec::new();
            i += 1;
            let mut close = None;
            while i < lines.len() {
                if fence.closes(lines[i]) {
                    close = Some(lines[i].to_string());
                    i += 1;
                    break;
                }
                body.push(lines[i].to_string());
                i += 1;
            }
            let close = close.unwrap_or_else(|| fence.ch.to_string().repeat(fence.len));
            let text = format!("{line}\n{}{}{close}", body.join("\n"), if body.is_empty() { "" } else { "\n" });
            out.push(Block { text, fence: Some((line.to_string(), close, body)) });
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut para, &mut out);
        } else {
            para.push(line);
        }
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

/// Largo escapado de una línea de código (UTF-16).
fn escaped_len(s: &str) -> usize {
    s.chars()
        .map(|c| match c {
            '&' => 5,
            '<' | '>' => 4,
            c => c.len_utf16(),
        })
        .sum()
}

/// Parte un bloque de código demasiado largo, repitiendo las vallas en cada pedazo.
fn split_code(open: &str, close: &str, body: &[String], max: usize) -> Vec<String> {
    let overhead = html_len(&format!("{open}\nx\n{close}")) - 1;
    let room = max.saturating_sub(overhead + 1).max(16);
    let mut lines: Vec<String> = Vec::new();
    for line in body {
        if escaped_len(line) <= room {
            lines.push(line.clone());
            continue;
        }
        let mut piece = String::new();
        let mut len = 0;
        for ch in line.chars() {
            let l = escaped_len(ch.encode_utf8(&mut [0; 4]));
            if len + l > room {
                lines.push(std::mem::take(&mut piece));
                len = 0;
            }
            piece.push(ch);
            len += l;
        }
        lines.push(piece);
    }
    let mut out = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut len = 0;
    for line in lines {
        let l = escaped_len(&line) + 1;
        if !current.is_empty() && len + l > room {
            out.push(format!("{open}\n{}\n{close}", current.join("\n")));
            current.clear();
            len = 0;
        }
        len += l;
        current.push(line);
    }
    if !current.is_empty() {
        out.push(format!("{open}\n{}\n{close}", current.join("\n")));
    }
    out
}

/// Parte un párrafo demasiado largo por líneas, y las líneas eternas por palabras.
fn split_lines(text: &str, max: usize) -> Vec<String> {
    let mut pieces: Vec<String> = Vec::new();
    for line in text.lines() {
        if html_len(line) <= max {
            pieces.push(line.to_string());
        } else {
            pieces.extend(split_words(line, max));
        }
    }
    let parts: Vec<&str> = pieces.iter().map(String::as_str).collect();
    pack(&parts, "\n", max)
}

fn split_words(line: &str, max: usize) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in line.split(' ') {
        if html_len(word) <= max {
            words.push(word.to_string());
        } else {
            // Una "palabra" que sola no entra: se corta por caracteres.
            let chars: Vec<&str> = word.char_indices().map(|(i, c)| &word[i..i + c.len_utf8()]).collect();
            words.extend(pack(&chars, "", max));
        }
    }
    let parts: Vec<&str> = words.iter().map(String::as_str).collect();
    pack(&parts, " ", max)
}

/// Agrupa `parts` (unidas con `sep`) en la menor cantidad de pedazos seguidos
/// cuyo HTML entra en `max`. Cada parte sola tiene que entrar. Busca el corte
/// galopando y después por bisección, así no es cuadrático.
fn pack(parts: &[&str], sep: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < parts.len() {
        let left = parts.len() - start;
        let fits = |k: usize| html_len(&parts[start..start + k].join(sep)) <= max;
        let (mut lo, mut hi) = (1, 2);
        while hi <= left && fits(hi) {
            lo = hi;
            hi *= 2;
        }
        let mut hi = hi.min(left + 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        out.push(parts[start..start + lo].join(sep));
        start += lo;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chequea que las etiquetas estén balanceadas y bien anidadas, y que no haya `<` sueltos.
    fn assert_well_formed(html: &str) {
        let re = Regex::new(r#"<(/?)([a-z]+)(?: [^>]*)?>"#).unwrap();
        let mut stack = Vec::new();
        let mut last = 0;
        for m in re.captures_iter(html) {
            let whole = m.get(0).unwrap();
            assert!(!html[last..whole.start()].contains(['<', '>']), "< o > sin escapar en {html:?}");
            last = whole.end();
            let name = m[2].to_string();
            assert!(
                ["b", "i", "u", "s", "code", "pre", "a", "blockquote"].contains(&name.as_str()),
                "etiqueta no permitida {name} en {html:?}"
            );
            if &m[1] == "/" {
                assert_eq!(stack.pop().as_deref(), Some(name.as_str()), "cierre mal anidado en {html:?}");
            } else {
                stack.push(name);
            }
        }
        assert!(!html[last..].contains(['<', '>']), "< o > sin escapar en {html:?}");
        assert!(stack.is_empty(), "etiquetas sin cerrar {stack:?} en {html:?}");
    }

    fn h(md: &str) -> String {
        let html = to_html(md);
        assert_well_formed(&html);
        html
    }

    #[test]
    fn basic_inline() {
        assert_eq!(
            h("**negrita** y *cursiva* y __también__ y _esta_"),
            "<b>negrita</b> y <i>cursiva</i> y <b>también</b> y <i>esta</i>"
        );
        assert_eq!(h("~~tachado~~ y `código`"), "<s>tachado</s> y <code>código</code>");
        assert_eq!(h("***las dos***"), "<b><i>las dos</i></b>");
    }

    #[test]
    fn nesting() {
        assert_eq!(h("**negrita con *cursiva* adentro**"), "<b>negrita con <i>cursiva</i> adentro</b>");
        assert_eq!(h("*cursiva con **negrita** adentro*"), "<i>cursiva con <b>negrita</b> adentro</i>");
        assert_eq!(h("**a `b*c` d**"), "<b>a <code>b*c</code> d</b>");
        assert_eq!(h("**[enlace](https://a.com)**"), "<b><a href=\"https://a.com\">enlace</a></b>");
        assert_eq!(h("[**fuerte**](https://a.com)"), "<a href=\"https://a.com\"><b>fuerte</b></a>");
        // Mal anidado: queda bien formado igual.
        h("**a *b** c*");
        h("*a **b* c**");
        h("~~a **b~~ c**");
    }

    #[test]
    fn escaping() {
        assert_eq!(h("<script>alert('x')</script> & <b>"), "&lt;script&gt;alert('x')&lt;/script&gt; &amp; &lt;b&gt;");
        assert_eq!(h("a < b > c && d"), "a &lt; b &gt; c &amp;&amp; d");
        assert_eq!(h("`<div class=\"x\">`"), "<code>&lt;div class=\"x\"&gt;</code>");
        assert_eq!(h("\\*no es cursiva\\*"), "*no es cursiva*");
    }

    #[test]
    fn code_blocks() {
        let md = "Mirá:\n\n```rust\nfn main() { let a_b = *x < 3 && y > _z_; }\n// **no** es negrita\n```\nfin";
        assert_eq!(
            h(md),
            "Mirá:\n\n<pre><code class=\"language-rust\">fn main() { let a_b = *x &lt; 3 &amp;&amp; y &gt; _z_; }\n// **no** es negrita</code></pre>\nfin"
        );
        assert_eq!(h("```\nplano\n```"), "<pre>plano</pre>");
        // Sin cerrar: el resto es código.
        assert_eq!(h("```py\nx = 1\n# no título"), "<pre><code class=\"language-py\">x = 1\n# no título</code></pre>");
        // Lenguaje con caracteres raros: se limpia.
        assert_eq!(h("```c\"><b>\nx\n```"), "<pre><code class=\"language-c\">x</code></pre>");
        assert_eq!(h("~~~~\n```\nadentro\n```\n~~~~"), "<pre>```\nadentro\n```</pre>");
    }

    #[test]
    fn links() {
        assert_eq!(
            h("[Café (bebida)](https://es.wikipedia.org/wiki/Café_(bebida))"),
            "<a href=\"https://es.wikipedia.org/wiki/Café_(bebida)\">Café (bebida)</a>"
        );
        assert_eq!(
            h("[x](https://a.com/?a=1&b=\"2\" \"título\")"),
            "<a href=\"https://a.com/?a=1&amp;b=&quot;2&quot;\">x</a>"
        );
        assert_eq!(h("[malo](javascript:alert(1))"), "malo (javascript:alert(1))");
        assert_eq!(h("[relativo](/docs)"), "relativo (/docs)");
        assert_eq!(h("[chat](tg://resolve?domain=x)"), "<a href=\"tg://resolve?domain=x\">chat</a>");
        assert_eq!(h("<https://a.com/x_y_z>"), "<a href=\"https://a.com/x_y_z\">https://a.com/x_y_z</a>");
        assert_eq!(h("ver https://a.com/_algo_ y _esto_"), "ver https://a.com/_algo_ y <i>esto</i>");
        assert_eq!(h("[sin cerrar](https://a.com"), "[sin cerrar](https://a.com");
        assert_eq!(h("![logo](https://a.com/l.png)"), "<a href=\"https://a.com/l.png\">logo</a>");
    }

    #[test]
    fn literal_when_in_doubt() {
        assert_eq!(h("mi_variable_larga y otra_mas"), "mi_variable_larga y otra_mas");
        assert_eq!(h("2 * 3 = 6 y 2*3*4"), "2 * 3 = 6 y 2*3*4");
        assert_eq!(h("**sin cerrar"), "**sin cerrar");
        assert_eq!(h("un * suelto"), "un * suelto");
        assert_eq!(h("** espacios **"), "** espacios **");
        assert_eq!(h("~tilde~ y ~~~tres~~~"), "~tilde~ y ~~~tres~~~");
        assert_eq!(h("`sin cerrar"), "`sin cerrar");
        assert_eq!(h("a **** b"), "a **** b");
    }

    #[test]
    fn blocks_render() {
        let md = "# Título **fuerte**\n\nTexto.\n\n- uno\n* dos\n  + tres\n1. primero\n2) segundo\n- [ ] tarea\n- [x] hecha\n\n---\n\n> cita *con* formato\n> - lista\n>> anidada\n\nfin";
        assert_eq!(
            h(md),
            "<b>Título fuerte</b>\n\nTexto.\n\n• uno\n• dos\n  • tres\n1. primero\n2) segundo\n☐ tarea\n☑ hecha\n\n——————\n\n<blockquote>cita <i>con</i> formato\n• lista\nanidada</blockquote>\n\nfin"
        );
        assert_eq!(h("***"), RULE);
        assert_eq!(h("## Paso 1 ##"), "<b>Paso 1</b>");
        assert_eq!(h("#hashtag"), "#hashtag");
    }

    #[test]
    fn tables() {
        let md = "| Nombre | Edad |\n|---|:---:|\n| **Ana** | 30 |\n| José María | 7 |\n\ndespués";
        assert_eq!(
            h(md),
            "<pre>Nombre     | Edad\n-----------+-----\nAna        | 30\nJosé María | 7</pre>\n\ndespués"
        );
        assert_eq!(h("a | b\n--|--\n1 | <2>"), "<pre>a | b\n--+----\n1 | &lt;2&gt;</pre>");
        // Una línea con | sin separador no es tabla.
        assert_eq!(h("a | b"), "a | b");
    }

    #[test]
    fn spanish_and_emoji() {
        assert_eq!(h("¡Hola! **Año nuevo** 🎉 _ñandú_ ✅"), "¡Hola! <b>Año nuevo</b> 🎉 <i>ñandú</i> ✅");
    }

    #[test]
    fn plain_fallback() {
        let md = "# Título\n\n**Hola** [mundo](https://a.com) y `x`\n- item\n\n```\n**literal**\n```\n~~no~~";
        assert_eq!(to_plain(md), "Título\n\nHola mundo (https://a.com) y x\n• item\n\n**literal**\nno");
    }

    fn check_chunks(md: &str, max: usize) -> Vec<String> {
        let chunks = split_markdown(md, max);
        for c in &chunks {
            let html = to_html(c);
            assert!(html.encode_utf16().count() <= max, "pedazo de {} > {max}", html.encode_utf16().count());
            assert_well_formed(&html);
        }
        chunks
    }

    #[test]
    fn split_short_is_one_chunk() {
        assert_eq!(check_chunks("hola\n\nmundo", 4000), vec!["hola\n\nmundo".to_string()]);
        assert!(split_markdown("  \n\n ", 4000).is_empty());
    }

    #[test]
    fn split_at_blank_lines() {
        let para = "palabra ".repeat(40); // ~320 caracteres
        let md = [para.trim(); 10].join("\n\n");
        let chunks = check_chunks(&md, 1000);
        assert_eq!(chunks.len(), 4);
        assert!(chunks.iter().all(|c| !c.starts_with('\n') && !c.ends_with('\n')));
        assert_eq!(chunks.join("\n\n"), md);
    }

    #[test]
    fn split_keeps_code_blocks_whole() {
        let code = format!("```js\n{}\n```", "let a = 1;\n".repeat(20).trim_end());
        let md = format!("{}\n\n{code}\n\n{}", "a ".repeat(300).trim(), "b ".repeat(100).trim());
        let chunks = check_chunks(&md, 700);
        assert!(chunks.iter().any(|c| c.contains(&code)), "{chunks:?}");
    }

    #[test]
    fn split_long_code_block() {
        let body: Vec<String> = (0..400).map(|i| format!("línea {i} <tag> && *x*")).collect();
        let md = format!("```rust\n{}\n```", body.join("\n"));
        let chunks = check_chunks(&md, 4000);
        assert!(chunks.len() > 1);
        let mut seen = Vec::new();
        for c in &chunks {
            assert!(c.starts_with("```rust\n") && c.ends_with("\n```"), "{c}");
            let html = to_html(c);
            assert!(html.starts_with("<pre><code class=\"language-rust\">"));
            seen.extend(c.lines().filter(|l| !l.starts_with("```")).map(String::from));
        }
        assert_eq!(seen, body);
    }

    #[test]
    fn split_giant_line_and_counts_chars_not_bytes() {
        // 3000 "ñ" son 6000 bytes pero 3000 caracteres: entran en un solo mensaje.
        let md = "ñ".repeat(3000);
        assert_eq!(check_chunks(&md, 4000).len(), 1);
        // Una línea sin espacios de 10000 caracteres se corta.
        let md = "á".repeat(10_000);
        let chunks = check_chunks(&md, 4000);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks.concat(), md);
        // Emojis: 2 unidades UTF-16 cada uno.
        let md = "😀".repeat(3000);
        assert_eq!(check_chunks(&md, 4000).len(), 2);
        // Una línea de código eterna.
        let md = format!("```\n{}\n```", "<".repeat(5000));
        check_chunks(&md, 4000);
    }

    #[test]
    fn split_long_lines_by_words() {
        let line = "**palabra** ".repeat(1000);
        check_chunks(&line, 4000);
    }

    #[test]
    fn pathological_input_is_fast() {
        let md = "*a _b ~~c **d ".repeat(2000);
        let start = std::time::Instant::now();
        h(&md);
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }
}
