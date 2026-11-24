use serde_json::{json, Value};

pub const MAX_LINES: usize = 20_000;
pub const MAX_TEXT_BYTES: usize = 2_500_000;
pub const MAX_INDENT: u32 = 48;
pub const MAX_SPANS: usize = 1024;
pub const MAX_DEPTH: u32 = 64;

pub struct Span {
    pub text: String,
    pub kind: &'static str,
    pub depth: u32,
}

pub struct Sink {
    pub blocks: Vec<Value>,
    bytes: usize,
    pub truncated: bool,
}

impl Sink {
    pub fn new() -> Self {
        Self { blocks: Vec::new(), bytes: 0, truncated: false }
    }

    pub fn full(&self) -> bool {
        self.truncated
    }

    pub fn line(&mut self, indent: u32, text: &str) {
        self.push(indent, text, None);
    }

    pub fn line_spans(&mut self, indent: u32, spans: Vec<Span>) {
        let text: String = spans.iter().map(|span| span.text.as_str()).collect();
        let payload = if spans.len() > MAX_SPANS {
            None
        } else {
            Some(Value::Array(
                spans
                    .iter()
                    .map(|span| {
                        json!({ "text": span.text, "kind": span.kind, "depth": span.depth.min(MAX_DEPTH) })
                    })
                    .collect(),
            ))
        };
        self.push(indent, &text, payload);
    }

    fn push(&mut self, indent: u32, text: &str, spans: Option<Value>) {
        if self.full() {
            return;
        }
        if self.blocks.len() >= MAX_LINES || self.bytes + text.len() > MAX_TEXT_BYTES {
            self.truncated = true;
            return;
        }
        self.bytes += text.len();
        let mut block = json!({ "kind": "line", "text": text, "indent": indent });
        if let Some(spans) = spans {
            block["spans"] = spans;
        }
        self.blocks.push(block);
    }
}

pub fn leading_cols(line: &str) -> u32 {
    let mut cols = 0u32;
    for ch in line.chars() {
        match ch {
            ' ' => cols += 1,
            '\t' => cols += 2,
            _ => break,
        }
    }
    cols.min(MAX_INDENT)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Syntax {
    Json,
    Toml,
    Xml,
}

/// Structural colouring that works on any content: bracket/tag pairs share a
/// depth (cycled palette in the reader), keys take their nesting depth, values
/// are coloured by type. Depth persists across lines of one document.
pub struct Highlighter {
    syntax: Syntax,
    depth: u32,
    table_depth: u32,
}

impl Highlighter {
    pub fn new(syntax: Syntax) -> Self {
        Self { syntax, depth: 0, table_depth: 0 }
    }

    pub fn reset(&mut self) {
        self.depth = 0;
        self.table_depth = 0;
    }

    pub fn spans(&mut self, line: &str) -> Vec<Span> {
        let chars: Vec<char> = line.chars().collect();
        let mut out = Vec::new();
        match self.syntax {
            Syntax::Json => self.scan_json(&chars, &mut out),
            Syntax::Toml => self.toml_line(&chars, &mut out),
            Syntax::Xml => self.scan_xml(&chars, &mut out),
        }
        merge(out)
    }

    fn toml_line(&mut self, chars: &[char], out: &mut Vec<Span>) {
        let line: String = chars.iter().collect();
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            out.push(Span { text: line, kind: "comment", depth: 0 });
            return;
        }
        if trimmed.starts_with('[') {
            let double = trimmed.starts_with("[[");
            let open = if double { "[[" } else { "[" };
            let close = if double { "]]" } else { "]" };
            let inner = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string();
            let depth = inner.chars().filter(|c| *c == '.').count() as u32;
            out.push(Span { text: open.to_string(), kind: "bracket", depth });
            out.push(Span { text: inner, kind: "key", depth });
            out.push(Span { text: close.to_string(), kind: "bracket", depth });
            self.table_depth = depth + 1;
            return;
        }
        if let Some(eq) = unquoted_eq(chars) {
            let key_raw: String = chars[..eq].iter().collect();
            let key = key_raw.trim_end();
            out.push(Span { text: key.to_string(), kind: "key", depth: self.table_depth });
            if key_raw.len() > key.len() {
                out.push(Span { text: key_raw[key.len()..].to_string(), kind: "plain", depth: self.table_depth });
            }
            out.push(Span { text: "=".to_string(), kind: "punct", depth: self.table_depth });
            self.depth = self.table_depth;
            self.scan_json(&chars[eq + 1..], out);
            return;
        }
        self.scan_json(chars, out);
    }

    fn scan_json(&mut self, chars: &[char], out: &mut Vec<Span>) {
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            match c {
                '{' | '[' | '(' => {
                    out.push(Span { text: c.to_string(), kind: "bracket", depth: self.depth });
                    self.depth += 1;
                    i += 1;
                }
                '}' | ']' | ')' => {
                    self.depth = self.depth.saturating_sub(1);
                    out.push(Span { text: c.to_string(), kind: "bracket", depth: self.depth });
                    i += 1;
                }
                '"' => {
                    let (text, next) = read_string(chars, i);
                    let mut look = next;
                    while look < chars.len() && chars[look] == ' ' {
                        look += 1;
                    }
                    let kind = if look < chars.len() && chars[look] == ':' { "key" } else { "string" };
                    out.push(Span { text, kind, depth: self.depth });
                    i = next;
                }
                '-' | '0'..='9' => {
                    let next = scan_while(chars, i, |c| {
                        c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')
                    });
                    out.push(Span { text: chars[i..next].iter().collect(), kind: "number", depth: self.depth });
                    i = next;
                }
                't' | 'f' | 'n' => {
                    let next = scan_while(chars, i, |c| c.is_ascii_alphabetic());
                    let word: String = chars[i..next].iter().collect();
                    let kind = match word.as_str() {
                        "true" | "false" => "boolean",
                        "null" => "null",
                        _ => "plain",
                    };
                    out.push(Span { text: word, kind, depth: self.depth });
                    i = next;
                }
                ',' | ':' => {
                    out.push(Span { text: c.to_string(), kind: "punct", depth: self.depth });
                    i += 1;
                }
                '#' if self.syntax == Syntax::Toml => {
                    out.push(Span { text: chars[i..].iter().collect(), kind: "comment", depth: self.depth });
                    break;
                }
                ' ' | '\t' => {
                    let next = scan_while(chars, i, |c| c == ' ' || c == '\t');
                    out.push(Span { text: chars[i..next].iter().collect(), kind: "plain", depth: self.depth });
                    i = next;
                }
                _ => {
                    out.push(Span { text: c.to_string(), kind: "plain", depth: self.depth });
                    i += 1;
                }
            }
        }
    }

    fn scan_xml(&mut self, chars: &[char], out: &mut Vec<Span>) {
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '<' {
                let next = scan_while(chars, i, |c| c != '<');
                out.push(Span { text: chars[i..next].iter().collect(), kind: "plain", depth: self.depth });
                i = next;
                continue;
            }
            let rest: String = chars[i..].iter().collect();
            if rest.starts_with("<?") || rest.starts_with("<!") {
                let end = rest.find("?>").or_else(|| rest.find("-->")).map(|p| p + 2).unwrap_or(rest.len());
                out.push(Span { text: rest[..end].to_string(), kind: "comment", depth: self.depth });
                i += end;
                continue;
            }
            if rest.starts_with("</") {
                let end = rest.find('>').map(|p| p + 1).unwrap_or(rest.len());
                self.depth = self.depth.saturating_sub(1);
                out.push(Span { text: rest[..end].to_string(), kind: "tag", depth: self.depth });
                i += end;
                continue;
            }
            let name_end = scan_while(chars, i + 1, |c| !matches!(c, ' ' | '\t' | '>' | '/'));
            out.push(Span { text: chars[i..name_end].iter().collect(), kind: "tag", depth: self.depth });
            i = name_end;
            while i < chars.len() {
                match chars[i] {
                    ' ' | '\t' => {
                        let next = scan_while(chars, i, |c| c == ' ' || c == '\t');
                        out.push(Span { text: chars[i..next].iter().collect(), kind: "plain", depth: self.depth });
                        i = next;
                    }
                    '/' if i + 1 < chars.len() && chars[i + 1] == '>' => {
                        out.push(Span { text: "/>".to_string(), kind: "tag", depth: self.depth });
                        i += 2;
                        break;
                    }
                    '>' => {
                        out.push(Span { text: ">".to_string(), kind: "tag", depth: self.depth });
                        self.depth += 1;
                        i += 1;
                        break;
                    }
                    '"' => {
                        let (text, next) = read_string(chars, i);
                        out.push(Span { text, kind: "string", depth: self.depth });
                        i = next;
                    }
                    '=' => {
                        out.push(Span { text: "=".to_string(), kind: "punct", depth: self.depth });
                        i += 1;
                    }
                    _ => {
                        let next = scan_while(chars, i, |c| !matches!(c, ' ' | '\t' | '>' | '/' | '=' | '"'));
                        out.push(Span { text: chars[i..next].iter().collect(), kind: "key", depth: self.depth + 1 });
                        i = next;
                    }
                }
            }
        }
    }
}

fn merge(spans: Vec<Span>) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for span in spans {
        if let Some(last) = out.last_mut() {
            if last.kind == span.kind && last.depth == span.depth {
                last.text.push_str(&span.text);
                continue;
            }
        }
        out.push(span);
    }
    out
}

fn scan_while(chars: &[char], start: usize, pred: impl Fn(char) -> bool) -> usize {
    let mut i = start;
    while i < chars.len() && pred(chars[i]) {
        i += 1;
    }
    i
}

fn read_string(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => {
                i += 1;
                break;
            }
            _ => i += 1,
        }
    }
    (chars[start..i.min(chars.len())].iter().collect(), i.min(chars.len()))
}

fn unquoted_eq(chars: &[char]) -> Option<usize> {
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if in_string => i += 1,
            '"' => in_string = !in_string,
            '=' if !in_string => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn pretty_lines(pretty: &str, sink: &mut Sink, hl: &mut Highlighter) {
    for line in pretty.lines() {
        if sink.full() {
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            sink.line(leading_cols(line), "");
        } else {
            sink.line_spans(leading_cols(line), hl.spans(trimmed));
        }
    }
}

pub fn raw_lines(source: &str, sink: &mut Sink) {
    for line in source.lines() {
        if sink.full() {
            return;
        }
        sink.line(leading_cols(line), line.trim());
    }
}

pub fn format_json(bytes: &[u8]) -> Result<String, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
    serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
}

pub fn format_toml(source: &str) -> Result<String, String> {
    let value: toml::Value = toml::from_str(source).map_err(|err| err.to_string())?;
    toml::to_string_pretty(&value).map_err(|err| err.to_string())
}

pub fn format_xml(bytes: &[u8]) -> Result<String, String> {
    use quick_xml::events::Event;
    use quick_xml::{Reader, Writer};
    let mut reader = Reader::from_reader(bytes);
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    loop {
        let event = reader.read_event().map_err(|err| err.to_string())?;
        match event {
            Event::Eof => break,
            Event::Text(ref text) if text.as_ref().trim().is_empty() => continue,
            other => {
                writer.write_event(other).map_err(|err| err.to_string())?;
            }
        }
    }
    String::from_utf8(writer.into_inner()).map_err(|err| err.to_string())
}

/// JSONL: one pretty record per source line, blank line between records.
/// Invalid lines stay visible verbatim and are reported by line number.
pub fn format_jsonl(source: &str, sink: &mut Sink) -> Vec<usize> {
    let mut bad = Vec::new();
    let mut hl = Highlighter::new(Syntax::Json);
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if sink.full() {
            break;
        }
        if !sink.blocks.is_empty() {
            sink.line(0, "");
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => match serde_json::to_string_pretty(&value) {
                Ok(pretty) => {
                    hl.reset();
                    pretty_lines(&pretty, sink, &mut hl);
                }
                Err(_) => sink.line(0, trimmed),
            },
            Err(_) => {
                bad.push(index + 1);
                sink.line(0, trimmed);
            }
        }
    }
    bad
}