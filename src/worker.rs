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
    config::Config,
    headset::{self, Preset, QueryError},
};

const POLL: Duration = Duration::from_millis(400);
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
    let mut prev_sink: Option<String> = None;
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
                restore_output(&cfg, &mut prev_sink);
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
        *prev = current;
        tracing::info!("default output -> {sink}");
        audio::set_default_sink(&sink);
    }
}

fn restore_output(cfg: &Config, prev: &mut Option<String>) {
    let Some(target) = prev.take() else { return };
    let headset_sink = audio::find_sink(&cfg.sink_match);
    // Only restore if the user hasn't moved the default somewhere else meanwhile.
    if audio::default_sink() == headset_sink && audio::sink_names().contains(&target) {
        tracing::info!("default output -> {target}");
        audio::set_default_sink(&target);
    }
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
    use super::mix_gains;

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
