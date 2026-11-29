//! PipeWire/PulseAudio control through `pactl`.

use std::process::Command;

fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn default_sink() -> Option<String> {
    pactl(&["get-default-sink"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn sink_names() -> Vec<String> {
    pactl(&["list", "short", "sinks"])
        .map(|s| s.lines().filter_map(|l| l.split('\t').nth(1)).map(String::from).collect())
        .unwrap_or_default()
}

/// First sink whose name contains `needle` (case-insensitive).
pub fn find_sink(needle: &str) -> Option<String> {
    let needle = needle.to_lowercase();
    sink_names().into_iter().find(|n| n.to_lowercase().contains(&needle))
}

pub fn set_default_sink(name: &str) {
    pactl(&["set-default-sink", name]);
}

pub struct SinkInput {
    pub index: u32,
    /// Lower-cased "application.name application.process.binary".
    pub app: String,
}

pub fn sink_inputs() -> Vec<SinkInput> {
    let Some(text) = pactl(&["-f", "json", "list", "sink-inputs"]) else { return vec![] };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let p = &s["properties"];
                    let name = p["application.name"].as_str().unwrap_or("");
                    let bin = p["application.process.binary"].as_str().unwrap_or("");
                    Some(SinkInput { index: s["index"].as_u64()? as u32, app: format!("{name} {bin}").to_lowercase() })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn set_input_volume(index: u32, percent: u32) {
    pactl(&["set-sink-input-volume", &index.to_string(), &format!("{percent}%")]);
}
