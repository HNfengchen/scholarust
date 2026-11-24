use extism_pdk::*;
use serde_json::{json, Value};

mod format;
use format::{
    format_json, format_jsonl, format_toml, format_xml, pretty_lines, raw_lines, Highlighter,
    Sink, Syntax,
};

#[cfg(target_family = "wasm")]
#[host_fn]
extern "ExtismHost" {
    fn sr_file_read(request: String) -> String;
}

const MAX_RAW_BYTES: u64 = 4_000_000;

#[cfg(target_family = "wasm")]
fn read_all() -> FnResult<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let mut bytes = Vec::new();
    let mut offset = 0u64;
    loop {
        let raw = unsafe { sr_file_read(json!({ "offset": offset, "limit": 65536 }).to_string()) }?;
        let page: Value = serde_json::from_str(&raw)?;
        let chunk = STANDARD
            .decode(page["data"].as_str().unwrap_or(""))
            .map_err(|err| Error::msg(err.to_string()))?;
        if chunk.is_empty() {
            break;
        }
        offset += chunk.len() as u64;
        bytes.extend_from_slice(&chunk);
        let eof = page["eof"].as_bool().unwrap_or(true);
        if eof || bytes.len() as u64 >= MAX_RAW_BYTES {
            break;
        }
    }
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
fn read_all() -> FnResult<Vec<u8>> {
    Ok(Vec::new())
}

fn title_of(name: &str) -> String {
    name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name).trim().to_string()
}

#[cfg_attr(target_family = "wasm", plugin_fn)]
pub fn extract(input: String) -> FnResult<String> {
    let request: Value = serde_json::from_str(&input)?;
    let name = request["name"].as_str().unwrap_or("结构化文件").to_string();
    let extension = request["extension"].as_str().unwrap_or("json").to_ascii_lowercase();
    let size = request["size"].as_u64().unwrap_or(0);
    let title = title_of(&name);

    let bytes = read_all()?;
    let mut notices: Vec<String> = Vec::new();
    if size > MAX_RAW_BYTES {
        notices.push(format!("文件超过 {}MB，仅读取前部分内容的原文。", MAX_RAW_BYTES / 1_000_000));
    }
    let mut sink = Sink::new();
    if bytes.is_empty() {
        notices.push("文件为空。".to_string());
    } else {
        let source = String::from_utf8_lossy(&bytes).into_owned();
        if size > MAX_RAW_BYTES {
            raw_lines(&source, &mut sink);
        } else {
            match extension.as_str() {
                "jsonl" => {
                    let bad = format_jsonl(&source, &mut sink);
                    if !bad.is_empty() {
                        notices.push(format!(
                            "第 {} 行不是有效 JSON，已按原文显示。",
                            bad.iter().map(|n| n.to_string()).collect::<Vec<_>>().join("、")
                        ));
                    }
                }
                "json" | "toml" | "xml" => {
                    let formatted = match extension.as_str() {
                        "toml" => format_toml(&source),
                        "xml" => format_xml(&bytes),
                        _ => format_json(&bytes),
                    };
                    let syntax = match extension.as_str() {
                        "toml" => Syntax::Toml,
                        "xml" => Syntax::Xml,
                        _ => Syntax::Json,
                    };
                    match formatted {
                        Ok(pretty) => {
                            pretty_lines(&pretty, &mut sink, &mut Highlighter::new(syntax))
                        }
                        Err(message) => {
                            notices.push(format!("解析失败：{message}。已按原文显示。"));
                            raw_lines(&source, &mut sink);
                        }
                    }
                }
                _ => raw_lines(&source, &mut sink),
            }
        }
    }
    if sink.truncated {
        notices.push(format!("内容过长，仅显示前 {} 行。", sink.blocks.len()));
    }

    let mut output = json!({ "title": title, "blocks": sink.blocks });
    if !notices.is_empty() {
        output["notice"] = Value::String(notices.join(""));
    }
    Ok(output.to_string())
}