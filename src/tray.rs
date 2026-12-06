//! StatusNotifierItem tray icon (works with waybar, KDE, GNOME + AppIndicator, ...).

use std::sync::mpsc::Sender;

use ksni::{
    MenuItem, ToolTip,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem},
};

use crate::{UiMsg, worker::{Command, State}};

pub struct Tray {
    pub state: Option<State>,
    cmd: Sender<Command>,
    ui: async_channel::Sender<UiMsg>,
}

pub fn spawn(cmd: Sender<Command>, ui: async_channel::Sender<UiMsg>) -> Option<Handle<Tray>> {
    // When started at login (systemd user service, exec-once) ssct usually comes up before the
    // panel (waybar, ...) has registered org.kde.StatusNotifierWatcher. Don't give up on the tray
    // then: ksni keeps watching and registers the icon as soon as the watcher appears.
    match (Tray { state: None, cmd, ui }).assume_sni_available(true).spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!("tray unavailable: {e}");
            None
        }
    }
}

impl Tray {
    fn summary(&self) -> String {
        match &self.state {
            Some(s) if s.online => {
                let mut t = s.name.clone();
                if let Some(b) = s.battery {
                    t.push_str(&format!(" · {b}%"));
                    if s.charging {
                        t.push_str(" ⚡");
                    }
                }
                t
            }
            Some(s) if s.connected => crate::i18n::trf("{name} · off", &[("name", &s.name)]),
            _ => crate::i18n::tr("No headset found").into(),
        }
    }

    fn edit(&self, f: impl FnOnce(&mut crate::config::Config) + Send + 'static) {
        let _ = self.cmd.send(Command::Edit(Box::new(f)));
    }
}

impl ksni::Tray for Tray {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "ssct".into()
    }

    fn title(&self) -> String {
        "ssct".into()
    }

    fn icon_name(&self) -> String {
        match &self.state {
            Some(s) if s.online => "audio-headset",
            _ => "audio-headset-symbolic",
        }
        .into()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: self.summary(), description: String::new(), icon_name: String::new(), icon_pixmap: vec![] }
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        tracing::info!("no tray host yet ({reason:?}); the icon appears once the panel starts");
        true
    }

    fn watcher_online(&self) {
        tracing::info!("tray host is up, showing the tray icon");
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.ui.send_blocking(UiMsg::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem { label: self.summary(), enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem {
                label: crate::i18n::tr("Open ssct").into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.ui.send_blocking(UiMsg::Show);
                }),
                ..Default::default()
            }
            .into(),
        ];

        if let Some(s) = &self.state {
            if !s.presets.is_empty() {
                items.push(MenuItem::Separator);
                items.push(
                    RadioGroup {
                        selected: s.config.eq_preset.map(usize::from).unwrap_or(usize::MAX),
                        select: Box::new(|t: &mut Self, i| t.edit(move |c| c.eq_preset = Some(i as u8))),
                        options: s
                            .presets
                            .iter()
                            .map(|p| RadioItem { label: format!("EQ: {}", capitalize(&p.name)), ..Default::default() })
                            .collect(),
                    }
                    .into(),
                );
            }
            items.push(MenuItem::Separator);
            items.push(
                CheckmarkItem {
                    label: crate::i18n::tr("Switch output on power-on").into(),
                    checked: s.config.autoswitch,
                    activate: Box::new(|t: &mut Self| t.edit(|c| c.autoswitch = !c.autoswitch)),
                    ..Default::default()
                }
                .into(),
            );
            items.push(
                CheckmarkItem {
                    label: crate::i18n::tr("ChatMix balance").into(),
                    checked: s.config.chatmix,
                    activate: Box::new(|t: &mut Self| t.edit(|c| c.chatmix = !c.chatmix)),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: crate::i18n::tr("Quit").into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.ui.send_blocking(UiMsg::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
