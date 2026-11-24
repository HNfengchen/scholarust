use serde_json::Value;

// The wasm glue links extism host imports, so tests compile the pure
// formatting module directly instead of linking the cdylib.
#[path = "../src/format.rs"]
mod format;
use format::{
    format_json, format_jsonl, format_toml, format_xml, leading_cols, pretty_lines, raw_lines,
    Highlighter, Sink, Syntax, MAX_INDENT, MAX_LINES, MAX_SPANS,
};

fn texts(sink: &Sink) -> Vec<(u32, String)> {
    sink.blocks
        .iter()
        .map(|b| (b["indent"].as_u64().unwrap() as u32, b["text"].as_str().unwrap().to_string()))
        .collect()
}

fn spans_of(sink: &Sink) -> Vec<Vec<(String, String, u32)>> {
    sink.blocks
        .iter()
        .map(|b| {
            b["spans"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|s| {
                            (
                                s["text"].as_str().unwrap_or("").to_string(),
                                s["kind"].as_str().unwrap_or("").to_string(),
                                s["depth"].as_u64().unwrap_or(0) as u32,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn json_pretty_lines_carry_level_indent() {
    let mut sink = Sink::new();
    pretty_lines(
        &format_json(br#"{"a":{"b":[1,2]}}"#).unwrap(),
        &mut sink,
        &mut Highlighter::new(Syntax::Json),
    );
    assert_eq!(
        texts(&sink),
        vec![
            (0, "{".into()),
            (2, "\"a\": {".into()),
            (4, "\"b\": [".into()),
            (6, "1,".into()),
            (6, "2".into()),
            (4, "]".into()),
            (2, "}".into()),
            (0, "}".into()),
        ]
    );
}

#[test]
fn indent_is_clamped_for_deep_nesting() {
    assert_eq!(leading_cols(&" ".repeat(200)), MAX_INDENT);
    assert_eq!(leading_cols("\t\t x"), 5);
    assert_eq!(leading_cols("x"), 0);
}

#[test]
fn jsonl_keeps_record_order_and_reports_bad_lines() {
    let mut sink = Sink::new();
    let bad = format_jsonl("{\"a\":1}\nnot json\n{\"b\":2}\n", &mut sink);
    assert_eq!(bad, vec![2]);
    let rows = texts(&sink);
    assert_eq!(rows[0], (0, "{".into()));
    assert!(rows.iter().any(|(i, t)| *i == 0 && t == "not json"));
    assert_eq!(*rows.last().unwrap(), (0, "}".into()));
    assert!(rows.iter().any(|(_, t)| t.is_empty()));
}

#[test]
fn toml_tables_format_with_indent() {
    let mut sink = Sink::new();
    let pretty = format_toml("title = \"x\"\n[owner]\nname = \"y\"\n").unwrap();
    pretty_lines(&pretty, &mut sink, &mut Highlighter::new(Syntax::Toml));
    let rows = texts(&sink);
    assert!(rows.iter().any(|(_, t)| t == "[owner]"));
    assert!(rows.iter().any(|(_, t)| t.starts_with("name = ")));
}

#[test]
fn xml_attributes_stay_inline_and_children_indent() {
    let mut sink = Sink::new();
    let pretty = format_xml(br#"<root a="1"><child>text</child></root>"#).unwrap();
    pretty_lines(&pretty, &mut sink, &mut Highlighter::new(Syntax::Xml));
    let rows = texts(&sink);
    assert_eq!(rows[0], (0, "<root a=\"1\">".into()));
    assert_eq!(rows[1].0, 2);
    assert!(rows[1].1.starts_with("<child>"));
    assert!(rows.iter().any(|(i, t)| *i == 0 && t == "</root>"));
}

#[test]
fn broken_input_falls_back_to_raw_lines() {
    let mut sink = Sink::new();
    assert!(format_json(b"{oops").is_err());
    assert!(format_toml("= nope").is_err());
    assert!(format_xml(b"<a><b></a>").is_err());
    raw_lines("{oops\n  raw line", &mut sink);
    assert_eq!(texts(&sink), vec![(0, "{oops".into()), (2, "raw line".into())]);
}

#[test]
fn sink_truncates_over_long_content() {
    let mut sink = Sink::new();
    for _ in 0..(MAX_LINES + 10) {
        sink.line(0, "x");
    }
    assert!(sink.truncated);
    assert_eq!(sink.blocks.len(), MAX_LINES);
    sink.line(0, "y");
    assert_eq!(sink.blocks.len(), MAX_LINES);
}

#[test]
fn every_block_is_a_line_with_indent_and_joinable_spans() {
    let mut sink = Sink::new();
    pretty_lines(
        &format_json(br#"{"k":"v","n":[true,null]}"#).unwrap(),
        &mut sink,
        &mut Highlighter::new(Syntax::Json),
    );
    for block in &sink.blocks {
        let value: Value = block.clone();
        assert_eq!(value["kind"], "line");
        assert!(value["indent"].as_u64().unwrap() <= MAX_INDENT as u64);
        let joined: String = value["spans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["text"].as_str().unwrap())
            .collect();
        assert_eq!(joined, value["text"].as_str().unwrap());
    }
}

#[test]
fn json_bracket_pairs_share_depth_and_keys_follow_level() {
    let mut hl = Highlighter::new(Syntax::Json);
    let mut sink = Sink::new();
    pretty_lines(&format_json(br#"{"a":{"b":[1,2]}}"#).unwrap(), &mut sink, &mut hl);
    let all = spans_of(&sink);
    let brackets: Vec<(String, u32)> = all
        .iter()
        .flat_map(|row| row.iter())
        .filter(|(_, kind, _)| kind == "bracket")
        .map(|(text, _, depth)| (text.clone(), *depth))
        .collect();
    assert_eq!(
        brackets,
        vec![
            ("{".into(), 0),
            ("{".into(), 1),
            ("[".into(), 2),
            ("]".into(), 2),
            ("}".into(), 1),
            ("}".into(), 0),
        ]
    );
    let keys: Vec<(String, u32)> = all
        .iter()
        .flat_map(|row| row.iter())
        .filter(|(_, kind, _)| kind == "key")
        .map(|(text, _, depth)| (text.clone(), *depth))
        .collect();
    assert_eq!(keys, vec![("\"a\"".into(), 1), ("\"b\"".into(), 2)]);
    let values: Vec<(String, String)> = all
        .iter()
        .flat_map(|row| row.iter())
        .filter(|(_, kind, _)| kind == "number")
        .map(|(text, kind, _)| (text.clone(), kind.clone()))
        .collect();
    assert_eq!(values, vec![("1".into(), "number".into()), ("2".into(), "number".into())]);
}

#[test]
fn json_value_types_and_escaped_strings() {
    let mut hl = Highlighter::new(Syntax::Json);
    let spans = hl.spans(r#""k": "a\"b", "ok": true, "x": null"#);
    let kinds: Vec<(&str, &str)> = spans.iter().map(|s| (s.text.as_str(), s.kind)).collect();
    assert_eq!(
        kinds,
        vec![
            ("\"k\"", "key"),
            (":", "punct"),
            (" ", "plain"),
            ("\"a\\\"b\"", "string"),
            (",", "punct"),
            (" ", "plain"),
            ("\"ok\"", "key"),
            (":", "punct"),
            (" ", "plain"),
            ("true", "boolean"),
            (",", "punct"),
            (" ", "plain"),
            ("\"x\"", "key"),
            (":", "punct"),
            (" ", "plain"),
            ("null", "null"),
        ]
    );
}

#[test]
fn jsonl_resets_depth_per_record() {
    let mut sink = Sink::new();
    format_jsonl("{\"a\":[1]}\n{\"b\":[2]}\n", &mut sink);
    let all = spans_of(&sink);
    let depths: Vec<u32> = all
        .iter()
        .flat_map(|row| row.iter())
        .filter(|(_, kind, _)| kind == "bracket")
        .map(|(_, _, depth)| *depth)
        .collect();
    assert_eq!(depths, vec![0, 1, 1, 0, 0, 1, 1, 0]);
}

#[test]
fn toml_header_depth_and_table_keys() {
    let mut hl = Highlighter::new(Syntax::Toml);
    let header = hl.spans("[a.b]");
    assert_eq!(
        header.iter().map(|s| (s.text.as_str(), s.kind, s.depth)).collect::<Vec<_>>(),
        vec![("[", "bracket", 1), ("a.b", "key", 1), ("]", "bracket", 1)]
    );
    let row = hl.spans("name = \"y\"");
    assert_eq!(
        row.iter().map(|s| (s.text.as_str(), s.kind, s.depth)).collect::<Vec<_>>(),
        vec![
            ("name", "key", 2),
            (" ", "plain", 2),
            ("=", "punct", 2),
            (" ", "plain", 2),
            ("\"y\"", "string", 2),
        ]
    );
    let comment = hl.spans("# note");
    assert_eq!(comment[0].kind, "comment");
    let inline = hl.spans("list = [1, 2]");
    let brackets: Vec<u32> = inline.iter().filter(|s| s.kind == "bracket").map(|s| s.depth).collect();
    assert_eq!(brackets, vec![2, 2]);
}

#[test]
fn xml_tag_pairs_share_depth_and_attrs_are_keys() {
    let mut hl = Highlighter::new(Syntax::Xml);
    let open = hl.spans("<root a=\"1\">");
    assert_eq!(
        open.iter().map(|s| (s.text.as_str(), s.kind, s.depth)).collect::<Vec<_>>(),
        vec![
            ("<root", "tag", 0),
            (" ", "plain", 0),
            ("a", "key", 1),
            ("=", "punct", 0),
            ("\"1\"", "string", 0),
            (">", "tag", 0),
        ]
    );
    let child = hl.spans("<child>text</child>");
    let tags: Vec<(String, u32)> = child
        .iter()
        .filter(|s| s.kind == "tag")
        .map(|s| (s.text.clone(), s.depth))
        .collect();
    assert_eq!(tags, vec![("<child>".into(), 1), ("</child>".into(), 1)]);
    let close = hl.spans("</root>");
    assert_eq!(close[0].depth, 0);
    let self_close = hl.spans("<flag important=\"false\"/>");
    let tags: Vec<(String, u32)> = self_close
        .iter()
        .filter(|s| s.kind == "tag")
        .map(|s| (s.text.clone(), s.depth))
        .collect();
    assert_eq!(tags, vec![("<flag".into(), 0), ("/>".into(), 0)]);
    let after = hl.spans("<next/>");
    assert_eq!(after[0].depth, 0);
    let comment = hl.spans("<!-- note -->");
    assert_eq!(comment[0].kind, "comment");
}

#[test]
fn over_long_span_lines_fall_back_to_plain() {
    let mut sink = Sink::new();
    let line = (0..(MAX_SPANS + 10)).map(|i| format!("{i},")).collect::<Vec<_>>().join("");
    let mut hl = Highlighter::new(Syntax::Json);
    let spans = hl.spans(&line);
    assert!(spans.len() > MAX_SPANS);
    sink.line_spans(0, spans);
    let block = &sink.blocks[0];
    assert_eq!(block["text"].as_str().unwrap(), line);
    assert!(block.get("spans").is_none());
}