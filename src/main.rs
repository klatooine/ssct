mod audio;
mod config;
mod headset;
mod i18n;
mod tray;
mod ui;
mod worker;

use std::sync::mpsc;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "SteelSeries headset companion: autoswitch, ChatMix, battery, EQ, sidetone, auto-off")]
struct Cli {
    /// Start without showing the window (tray only).
    #[arg(long)]
    background: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run headless (autoswitch + ChatMix only, no window or tray).
    Daemon,
    /// Print the headset status and exit.
    Status {
        #[arg(long)]
        json: bool,
    },
}

/// Messages for the GTK main thread.
pub enum UiMsg {
    State(worker::State),
    Show,
    Quit,
}

fn main() -> anyhow::Result<std::process::ExitCode> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "ssct=info".into())).init();
    let cli = Cli::parse();

    match cli.command {
        Some(Cmd::Status { json }) => return status(json),
        Some(Cmd::Daemon) => {
            let (_tx, rx) = mpsc::channel();
            let _ = worker::spawn(rx, |_| {}).join();
            return Ok(std::process::ExitCode::SUCCESS);
        }
        None => {}
    }

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ui_tx, ui_rx) = async_channel::unbounded();

    let tray = tray::spawn(cmd_tx.clone(), ui_tx.clone());
    let publish_tx = ui_tx.clone();
    worker::spawn(cmd_rx, move |state| {
        if let Some(tray) = &tray {
            let s = state.clone();
            tray.update(move |t| t.state = Some(s));
        }
        let _ = publish_tx.send_blocking(UiMsg::State(state));
    });

    Ok(ui::run(cmd_tx, ui_rx, cli.background))
}

fn status(json: bool) -> anyhow::Result<std::process::ExitCode> {
    use std::process::ExitCode;
    match headset::query() {
        Ok(Some(i)) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"name": i.name, "online": i.online, "charging": i.charging, "battery": i.battery, "chatmix": i.chatmix})
                );
            } else {
                println!("{}", i.name);
                println!("  power:   {}", if i.online { "on" } else { "off" });
                if let Some(b) = i.battery {
                    println!("  battery: {b}%{}", if i.charging { " (charging)" } else { "" });
                }
                if let Some(c) = i.chatmix {
                    println!("  chatmix: {c}/128");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Ok(None) => {
            eprintln!("no supported headset found");
            Ok(ExitCode::FAILURE)
        }
        Err(headset::QueryError::ToolMissing) => {
            eprintln!("`headsetcontrol` is not installed");
            Ok(ExitCode::FAILURE)
        }
        Err(headset::QueryError::Other(e)) => anyhow::bail!(e),
    }
}

