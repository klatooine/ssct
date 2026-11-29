//! Thin wrapper around the `headsetcontrol` CLI (https://github.com/Sapd/HeadsetControl).

use std::process::Command;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub bands: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub name: String,
    /// Headset is powered on and talking to the dongle.
    pub online: bool,
    pub charging: bool,
    pub battery: Option<u8>,
    /// 0 = full chat, 64 = centered, 128 = full game.
    pub chatmix: Option<u8>,
    pub presets: Vec<Preset>,
}

#[derive(Debug)]
pub enum QueryError {
    ToolMissing,
    Other(String),
}

/// Query the first supported device. `Ok(None)` means no dongle/device found.
pub fn query() -> Result<Option<Info>, QueryError> {
    let out = Command::new("headsetcontrol")
        .args(["-b", "-m", "-o", "json"])
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => QueryError::ToolMissing,
            _ => QueryError::Other(e.to_string()),
        })?;
    let v: Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let Some(dev) = v["devices"].as_array().and_then(|d| d.first()) else {
        return Ok(None);
    };

    let status = dev["battery"]["status"].as_str().unwrap_or("BATTERY_UNAVAILABLE");
    let online = status == "BATTERY_AVAILABLE" || status == "BATTERY_CHARGING";
    let presets = dev["equalizer_presets"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(name, bands)| Preset {
                    name: name.clone(),
                    bands: bands
                        .as_array()
                        .map(|b| b.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Some(Info {
        name: dev["device"].as_str().unwrap_or("SteelSeries headset").to_string(),
        online,
        charging: status == "BATTERY_CHARGING",
        battery: if online { dev["battery"]["level"].as_u64().map(|l| l.min(100) as u8) } else { None },
        chatmix: if online { dev["chatmix"].as_u64().map(|c| c.min(128) as u8) } else { None },
        presets,
    }))
}

fn run(args: &[&str]) {
    match Command::new("headsetcontrol").args(args).output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => tracing::warn!("headsetcontrol {args:?} failed: {}", String::from_utf8_lossy(&o.stdout).trim()),
        Err(e) => tracing::warn!("headsetcontrol {args:?}: {e}"),
    }
}

pub fn set_sidetone(level: u8) {
    run(&["-s", &level.min(128).to_string()]);
}

pub fn set_eq_preset(index: u8) {
    run(&["-p", &index.to_string()]);
}

pub fn set_inactive_minutes(minutes: u32) {
    run(&["-i", &minutes.min(90).to_string()]);
}
