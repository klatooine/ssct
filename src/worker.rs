//! Background loop: polls the headset, drives autoswitch / ChatMix, applies settings
//! and publishes [`State`] snapshots to whoever is listening (window, tray).

use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread::JoinHandle,
    time::Duration,
};

use crate::{
    audio,
    config::{previous_sink, Config},
    headset::{self, Preset, QueryError},
};

const POLL: Duration = Duration::from_millis(400);
/// After startup, keep trying to move the output off a headset that is not on for
/// this many polls (~30 s), since sinks and the dongle can show up late at boot.
const STARTUP_POLLS: u32 = 75;
/// Dial positions this close to the centre (64) leave both groups at 100 %.
const DEADZONE: i32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// A supported dongle/headset was found.
    pub connected: bool,
    /// `headsetcontrol` is not installed.
    pub tool_missing: bool,
    pub name: String,
    pub online: bool,
    pub charging: bool,
    pub battery: Option<u8>,
    pub chatmix: Option<u8>,
    pub presets: Vec<Preset>,
    pub config: Config,
}

pub enum Command {
    /// Mutate the configuration; it is saved and applied by the worker.
    Edit(Box<dyn FnOnce(&mut Config) + Send>),
}

/// Settings last pushed to the headset, so we only talk to it on change.
#[derive(Default)]
struct Applied {
    sidetone: Option<u8>,
    inactive: Option<u32>,
    eq: Option<u8>,
}

pub fn spawn(rx: Receiver<Command>, publish: impl Fn(State) + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("ssct-worker".into())
        .spawn(move || run(rx, publish))
        .expect("spawn worker thread")
}

fn run(rx: Receiver<Command>, publish: impl Fn(State)) {
    let mut cfg = Config::load();
    let mut state = State {
        connected: false,
        tool_missing: false,
        name: String::new(),
        online: false,
        charging: false,
        battery: None,
        chatmix: None,
        presets: vec![],
        config: cfg.clone(),
    };
    let mut last_published: Option<State> = None;
    let mut was_online = false;
    // Survives restarts: ssct may have switched to the headset before a reboot.
    let mut prev_sink: Option<String> = previous_sink::load();
    let mut startup_polls = STARTUP_POLLS;
    let mut applied = Applied::default();
    let mut volumes: HashMap<u32, u32> = HashMap::new();
    let mut last_mix: Option<u8> = None;

    loop {
        // Wait for a command or the next poll tick.
        let mut commands = vec![];
        match rx.recv_timeout(POLL) {
            Ok(c) => {
                commands.push(c);
                commands.extend(rx.try_iter());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !commands.is_empty() {
            for Command::Edit(f) in commands {
                f(&mut cfg);
            }
            cfg.save();
            volumes.clear();
            last_mix = None;
        }

        // Poll the headset.
        match headset::query() {
            Ok(Some(info)) => {
                state.connected = true;
                state.tool_missing = false;
                state.name = info.name;
                state.online = info.online;
                state.charging = info.charging;
                state.battery = info.battery;
                state.chatmix = info.chatmix;
                if !info.presets.is_empty() {
                    state.presets = info.presets;
                }
            }
            Ok(None) => {
                state.connected = false;
                state.online = false;
                state.battery = None;
                state.chatmix = None;
            }
            Err(QueryError::ToolMissing) => {
                state.tool_missing = true;
                state.connected = false;
                state.online = false;
            }
            Err(QueryError::Other(e)) => tracing::warn!("headsetcontrol: {e}"),
        }
        state.config = cfg.clone();

        // The headset may have been switched off (or the machine shut down) while ssct
        // was not running, and PipeWire remembers the headset as the default output.
        // Right after startup, treat "not on" as a power-off until the output is fixed.
        // Only once headsetcontrol sees the dongle, so a slow USB start at boot is not
        // mistaken for a headset that is off.
        if startup_polls > 0 && !state.tool_missing {
            startup_polls -= 1;
            let settled = state.online
                || !cfg.restore_output
                || (state.connected && restore_output(&cfg, &mut prev_sink, true));
            if settled {
                startup_polls = 0;
            }
        }

        // Power transitions.
        if state.online && !was_online {
            tracing::info!("headset powered on");
            applied = Applied::default();
            if cfg.autoswitch {
                switch_to_headset(&cfg, &mut prev_sink);
            }
        } else if !state.online && was_online {
            tracing::info!("headset powered off");
            if cfg.restore_output {
                restore_output(&cfg, &mut prev_sink, false);
            }
            reset_volumes(&mut volumes);
            last_mix = None;
        }
        was_online = state.online;

        if state.online {
            apply_settings(&cfg, &mut applied);
            if cfg.chatmix {
                if let Some(mix) = state.chatmix {
                    apply_chatmix(&cfg, mix, &mut volumes, &mut last_mix);
                }
            } else if !volumes.is_empty() {
                reset_volumes(&mut volumes);
                last_mix = None;
            }
        }

        if last_published.as_ref() != Some(&state) {
            publish(state.clone());
            last_published = Some(state.clone());
        }
    }
}

fn switch_to_headset(cfg: &Config, prev: &mut Option<String>) {
    let Some(sink) = audio::find_sink(&cfg.sink_match) else {
        tracing::warn!("no sink matching {:?} found", cfg.sink_match);
        return;
    };
    let current = audio::default_sink();
    if current.as_deref() != Some(sink.as_str()) {
        if current.is_some() {
            previous_sink::store(current.as_deref());
            *prev = current;
        }
        tracing::info!("default output -> {sink}");
        audio::set_default_sink(&sink);
    }
}

/// Moves the default output off the headset. Returns `true` when there is nothing
/// left to do (output moved, or the default is not the headset), `false` when it
/// should be tried again later (sinks not there yet). With `fallback`, a missing
/// remembered output is replaced by another sink, as happens at boot.
fn restore_output(cfg: &Config, prev: &mut Option<String>, fallback: bool) -> bool {
    let sinks = audio::sink_names();
    let Some(headset_sink) = audio::find_sink(&cfg.sink_match) else { return !fallback };
    let current = audio::default_sink();
    // Only restore if the user hasn't moved the default somewhere else meanwhile.
    if current.as_deref() != Some(headset_sink.as_str()) {
        if !fallback {
            forget(prev);
        }
        return true;
    }
    let Some(target) = restore_target(prev.as_deref(), &sinks, &cfg.sink_match, fallback) else { return false };
    tracing::info!("default output -> {target}");
    audio::set_default_sink(&target);
    forget(prev);
    true
}

fn forget(prev: &mut Option<String>) {
    if prev.take().is_some() {
        previous_sink::store(None);
    }
}

/// Where to send the output when the headset goes away: the remembered output if
/// it still exists, else (with `fallback`) the first sink that is not the headset,
/// preferring analog/USB outputs over HDMI and S/PDIF.
fn restore_target(prev: Option<&str>, sinks: &[String], headset_match: &str, fallback: bool) -> Option<String> {
    let needle = headset_match.to_lowercase();
    let not_headset = |s: &&String| !s.to_lowercase().contains(&needle);
    if let Some(p) = prev {
        if sinks.iter().filter(not_headset).any(|s| s == p) {
            return Some(p.to_string());
        }
    }
    if !fallback {
        return None;
    }
    let digital = |s: &&String| ["hdmi", "iec958", "displayport"].iter().any(|d| s.to_lowercase().contains(d));
    sinks
        .iter()
        .filter(not_headset)
        .find(|s| !digital(s))
        .or_else(|| sinks.iter().find(not_headset))
        .cloned()
}

fn apply_settings(cfg: &Config, applied: &mut Applied) {
    if let Some(level) = cfg.sidetone {
        if applied.sidetone != Some(level) {
            headset::set_sidetone(level);
            applied.sidetone = Some(level);
        }
    }
    if let Some(minutes) = cfg.inactive_minutes {
        if applied.inactive != Some(minutes) {
            headset::set_inactive_minutes(minutes);
            applied.inactive = Some(minutes);
        }
    }
    if let Some(preset) = cfg.eq_preset {
        if applied.eq != Some(preset) {
            headset::set_eq_preset(preset);
            applied.eq = Some(preset);
        }
    }
}

/// Returns `(game, chat)` gain in 0.0..=1.0 for a dial position.
pub fn mix_gains(mix: u8, invert: bool) -> (f32, f32) {
    let delta = mix as i32 - 64;
    let mut x = if delta.abs() <= DEADZONE { 0.0 } else { delta as f32 / 64.0 };
    if invert {
        x = -x;
    }
    if x > 0.0 { (1.0, (1.0 - x).max(0.0)) } else { ((1.0 + x).max(0.0), 1.0) }
}

fn apply_chatmix(cfg: &Config, mix: u8, volumes: &mut HashMap<u32, u32>, last_mix: &mut Option<u8>) {
    if *last_mix != Some(mix) {
        volumes.clear(); // dial moved: re-apply to every stream
        *last_mix = Some(mix);
    }
    let (game, chat) = mix_gains(mix, cfg.chatmix_invert);
    let inputs = audio::sink_inputs();
    for input in &inputs {
        let is_chat = cfg.chat_apps.iter().any(|a| !a.is_empty() && input.app.contains(&a.to_lowercase()));
        let pct = ((if is_chat { chat } else { game }) * 100.0).round() as u32;
        if volumes.get(&input.index) != Some(&pct) {
            audio::set_input_volume(input.index, pct);
            volumes.insert(input.index, pct);
        }
    }
    volumes.retain(|k, _| inputs.iter().any(|i| i.index == *k));
}

/// Put every stream we touched back to 100 %.
fn reset_volumes(volumes: &mut HashMap<u32, u32>) {
    let live: Vec<u32> = audio::sink_inputs().into_iter().map(|i| i.index).collect();
    for (index, pct) in volumes.drain() {
        if pct != 100 && live.contains(&index) {
            audio::set_input_volume(index, 100);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{mix_gains, restore_target};

    fn sinks() -> Vec<String> {
        [
            "alsa_output.usb-SteelSeries_Arctis_Nova_7-00.analog-stereo",
            "alsa_output.pci-0000_02_00.1.hdmi-stereo",
            "alsa_output.usb-ACTIONS_Pebble_V3-00.analog-stereo",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn restores_remembered_output() {
        let s = sinks();
        assert_eq!(restore_target(Some(&s[1]), &s, "SteelSeries", false).as_ref(), Some(&s[1]));
    }

    #[test]
    fn falls_back_to_non_digital_output_at_boot() {
        let s = sinks();
        assert_eq!(restore_target(None, &s, "SteelSeries", true).as_ref(), Some(&s[2]));
        assert_eq!(restore_target(Some("gone"), &s, "SteelSeries", true).as_ref(), Some(&s[2]));
        assert_eq!(restore_target(None, &s, "SteelSeries", false), None);
    }

    #[test]
    fn never_restores_to_the_headset() {
        let s = sinks();
        assert_eq!(restore_target(Some(&s[0]), &s, "steelseries", false), None);
        assert_eq!(restore_target(None, &s[..1], "SteelSeries", true), None);
    }

    #[test]
    fn centre_keeps_both_at_full() {
        assert_eq!(mix_gains(64, false), (1.0, 1.0));
        assert_eq!(mix_gains(66, false), (1.0, 1.0));
    }

    #[test]
    fn game_end_silences_chat() {
        assert_eq!(mix_gains(128, false), (1.0, 0.0));
        assert_eq!(mix_gains(0, false), (0.0, 1.0));
    }

    #[test]
    fn invert_swaps_direction() {
        assert_eq!(mix_gains(128, true), (0.0, 1.0));
    }
}
