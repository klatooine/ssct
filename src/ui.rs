//! libadwaita window.

use std::{
    cell::{Cell, RefCell},
    process::ExitCode,
    rc::Rc,
    sync::mpsc::Sender,
    time::Duration,
};

use adw::prelude::*;
use gtk::glib;

use crate::{
    i18n::{tr, trf},
    UiMsg,
    config::Config,
    tray::capitalize,
    worker::{Command, State},
};

const APP_ID: &str = "io.github.ssct";
/// Selectable auto power-off values in minutes (0 = never).
const AUTO_OFF: [u32; 7] = [0, 5, 10, 15, 30, 60, 90];

pub fn run(cmd: Sender<Command>, rx: async_channel::Receiver<UiMsg>, background: bool) -> ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    let skip_first_activate = Cell::new(background);
    let ui: Rc<RefCell<Option<Rc<Ui>>>> = Rc::default();

    {
        let ui = ui.clone();
        let app2 = app.clone();
        app.connect_startup(move |app| {
            // Keep running when the window is closed: we live in the tray.
            std::mem::forget(app.hold());
            let built = Ui::build(app, cmd.clone());
            *ui.borrow_mut() = Some(built.clone());

            let rx = rx.clone();
            let app = app2.clone();
            glib::spawn_future_local(async move {
                while let Ok(msg) = rx.recv().await {
                    match msg {
                        UiMsg::State(s) => built.update(&s),
                        UiMsg::Show => built.window.present(),
                        UiMsg::Quit => app.quit(),
                    }
                }
            });
        });
    }
    {
        let ui = ui.clone();
        app.connect_activate(move |_| {
            if skip_first_activate.replace(false) {
                return;
            }
            if let Some(ui) = ui.borrow().as_ref() {
                ui.window.present();
            }
        });
    }

    // Our own CLI flags are already parsed by clap; don't let GApplication see them.
    let code: glib::ExitCode = app.run_with_args::<&str>(&[]);
    ExitCode::from(u8::from(code))
}

struct Ui {
    window: adw::ApplicationWindow,
    guard: Rc<Cell<bool>>,
    banner: adw::Banner,
    name: gtk::Label,
    status: gtk::Label,
    battery_bar: gtk::LevelBar,
    battery_label: gtk::Label,
    chatmix: gtk::Scale,
    eq_group: adw::PreferencesGroup,
    eq_rows: RefCell<Vec<(adw::ActionRow, gtk::CheckButton)>>,
    eq_bands: Rc<RefCell<Vec<f32>>>,
    eq_plot: gtk::DrawingArea,
    shown_presets: RefCell<Vec<String>>,
    sidetone: gtk::Scale,
    auto_off: adw::ComboRow,
    autoswitch: adw::SwitchRow,
    restore: adw::SwitchRow,
    mix_on: adw::SwitchRow,
    mix_invert: adw::SwitchRow,
    chat_apps: adw::EntryRow,
    cmd: Sender<Command>,
}

fn edit(cmd: &Sender<Command>, f: impl FnOnce(&mut Config) + Send + 'static) {
    let _ = cmd.send(Command::Edit(Box::new(f)));
}

impl Ui {
    fn build(app: &adw::Application, cmd: Sender<Command>) -> Rc<Self> {
        let guard = Rc::new(Cell::new(false));

        // ── Headset status ────────────────────────────────────────────────
        let name = gtk::Label::builder().label(tr("Headset")).halign(gtk::Align::Start).css_classes(["title-2"]).build();
        let status = gtk::Label::builder().label(tr("Looking for headset…")).halign(gtk::Align::Start).css_classes(["dim-label"]).build();
        let battery_bar = gtk::LevelBar::builder().min_value(0.0).max_value(1.0).hexpand(true).valign(gtk::Align::Center).build();
        let battery_label = gtk::Label::builder().label("–").css_classes(["title-3", "numeric"]).width_chars(5).xalign(1.0).build();
        let battery_row = gtk::Box::builder().spacing(12).build();
        battery_row.append(&battery_bar);
        battery_row.append(&battery_label);

        let chatmix = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 128.0, 1.0);
        chatmix.set_draw_value(false);
        chatmix.set_can_target(false);
        chatmix.set_focusable(false);
        chatmix.add_mark(0.0, gtk::PositionType::Bottom, Some(tr("Chat")));
        chatmix.add_mark(64.0, gtk::PositionType::Bottom, None);
        chatmix.add_mark(128.0, gtk::PositionType::Bottom, Some(tr("Game")));
        chatmix.set_value(64.0);
        let chatmix_title = gtk::Label::builder().label("ChatMix").halign(gtk::Align::Start).css_classes(["heading"]).build();

        let hero = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(6).margin_bottom(6).build();
        hero.append(&name);
        hero.append(&status);
        hero.append(&battery_row);
        hero.append(&chatmix_title);
        hero.append(&chatmix);
        let status_group = adw::PreferencesGroup::new();
        status_group.add(&hero);

        // ── Equalizer ─────────────────────────────────────────────────────
        let eq_bands: Rc<RefCell<Vec<f32>>> = Rc::default();
        let eq_plot = gtk::DrawingArea::builder().content_height(56).margin_top(12).build();
        {
            let bands = eq_bands.clone();
            eq_plot.set_draw_func(move |area, cr, w, h| {
                let bands = bands.borrow();
                if bands.is_empty() {
                    return;
                }
                let (w, h) = (w as f64, h as f64);
                let fg = area.color();
                let accent = adw::StyleManager::default().accent_color_rgba();
                cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.25);
                cr.set_line_width(1.0);
                cr.move_to(0.0, h / 2.0);
                cr.line_to(w, h / 2.0);
                let _ = cr.stroke();
                let slot = w / bands.len() as f64;
                let bar = slot * 0.55;
                cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 1.0);
                for (i, b) in bands.iter().enumerate() {
                    let v = (*b as f64 / 10.0).clamp(-1.0, 1.0);
                    let bh = (v.abs() * (h / 2.0 - 4.0)).max(2.0);
                    let x = i as f64 * slot + (slot - bar) / 2.0;
                    let y = if v >= 0.0 { h / 2.0 - bh } else { h / 2.0 };
                    cr.rectangle(x, y, bar, bh);
                }
                let _ = cr.fill();
            });
        }
        let eq_group = adw::PreferencesGroup::builder().title(tr("Equalizer")).description(tr("Preset stored on the headset")).build();
        eq_group.add(&eq_plot);

        // ── Microphone ────────────────────────────────────────────────────
        let sidetone = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 128.0, 1.0);
        sidetone.set_draw_value(false);
        sidetone.set_width_request(220);
        sidetone.set_valign(gtk::Align::Center);
        let sidetone_row = adw::ActionRow::builder().title(tr("Sidetone")).subtitle(tr("Hear your own voice while talking")).build();
        sidetone_row.add_suffix(&sidetone);
        let auto_off = adw::ComboRow::builder().title(tr("Auto power-off")).subtitle(tr("Turn the headset off after being idle")).build();
        let labels: Vec<String> = AUTO_OFF.iter().map(|m| if *m == 0 { tr("Never").to_string() } else { trf("{n} minutes", &[("n", m)]) }).collect();
        auto_off.set_model(Some(&gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>())));
        let device_group = adw::PreferencesGroup::builder().title(tr("Headset")).build();
        device_group.add(&sidetone_row);
        device_group.add(&auto_off);

        // ── Automation ────────────────────────────────────────────────────
        let autoswitch = adw::SwitchRow::builder().title(tr("Switch output on power-on")).subtitle(tr("Make the headset the default sound output")).build();
        let restore = adw::SwitchRow::builder().title(tr("Switch back on power-off")).subtitle(tr("Return to the previous output")).build();
        let mix_on = adw::SwitchRow::builder().title(tr("ChatMix balance")).subtitle(tr("Dial turns chat apps up and everything else down")).build();
        let mix_invert = adw::SwitchRow::builder().title(tr("Invert ChatMix dial")).build();
        let chat_apps = adw::EntryRow::builder().title(tr("Chat apps (comma separated)")).show_apply_button(true).build();
        let auto_group = adw::PreferencesGroup::builder().title(tr("Automation")).build();
        for r in [&autoswitch, &restore, &mix_on, &mix_invert] {
            auto_group.add(r);
        }
        auto_group.add(&chat_apps);

        let page = adw::PreferencesPage::new();
        page.add(&status_group);
        page.add(&eq_group);
        page.add(&device_group);
        page.add(&auto_group);

        let banner = adw::Banner::builder().revealed(false).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(&banner);
        content.append(&page);
        page.set_vexpand(true);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));

        let window = adw::ApplicationWindow::builder().application(app).title("ssct").default_width(480).default_height(760).content(&toolbar).build();
        window.connect_close_request(|w| {
            w.set_visible(false);
            glib::Propagation::Stop
        });

        let ui = Rc::new(Self {
            window,
            guard,
            banner,
            name,
            status,
            battery_bar,
            battery_label,
            chatmix,
            eq_group,
            eq_rows: RefCell::default(),
            eq_bands,
            eq_plot,
            shown_presets: RefCell::default(),
            sidetone,
            auto_off,
            autoswitch,
            restore,
            mix_on,
            mix_invert,
            chat_apps,
            cmd,
        });
        ui.connect_handlers();
        ui
    }

    fn connect_handlers(self: &Rc<Self>) {
        macro_rules! switch {
            ($row:ident, $field:ident) => {{
                let (guard, cmd) = (self.guard.clone(), self.cmd.clone());
                self.$row.connect_active_notify(move |r| {
                    if guard.get() {
                        return;
                    }
                    let v = r.is_active();
                    edit(&cmd, move |c| c.$field = v);
                });
            }};
        }
        switch!(autoswitch, autoswitch);
        switch!(restore, restore_output);
        switch!(mix_on, chatmix);
        switch!(mix_invert, chatmix_invert);

        let cmd = self.cmd.clone();
        self.chat_apps.connect_apply(move |row| {
            let apps: Vec<String> = row.text().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            edit(&cmd, move |c| c.chat_apps = apps);
        });

        let (guard, cmd) = (self.guard.clone(), self.cmd.clone());
        self.auto_off.connect_selected_notify(move |row| {
            if guard.get() {
                return;
            }
            if let Some(m) = AUTO_OFF.get(row.selected() as usize).copied() {
                edit(&cmd, move |c| c.inactive_minutes = Some(m));
            }
        });

        // Debounce the sidetone slider so we don't spam the headset while dragging.
        let (guard, cmd) = (self.guard.clone(), self.cmd.clone());
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        self.sidetone.connect_value_changed(move |s| {
            if guard.get() {
                return;
            }
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
            }
            let v = s.value() as u8;
            let (cmd, slot) = (cmd.clone(), pending.clone());
            let id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
                slot.borrow_mut().take();
                edit(&cmd, move |c| c.sidetone = Some(v));
            });
            *pending.borrow_mut() = Some(id);
        });
    }

    fn rebuild_presets(self: &Rc<Self>, state: &State) {
        let names: Vec<String> = state.presets.iter().map(|p| p.name.clone()).collect();
        if *self.shown_presets.borrow() == names {
            return;
        }
        for (row, _) in self.eq_rows.borrow_mut().drain(..) {
            self.eq_group.remove(&row);
        }
        let mut first: Option<gtk::CheckButton> = None;
        for (i, p) in state.presets.iter().enumerate() {
            let check = gtk::CheckButton::new();
            check.set_valign(gtk::Align::Center);
            match &first {
                Some(f) => check.set_group(Some(f)),
                None => first = Some(check.clone()),
            }
            let row = adw::ActionRow::builder().title(capitalize(&p.name)).activatable_widget(&check).build();
            row.add_prefix(&check);
            let (guard, cmd) = (self.guard.clone(), self.cmd.clone());
            check.connect_toggled(move |c| {
                if c.is_active() && !guard.get() {
                    edit(&cmd, move |cfg| cfg.eq_preset = Some(i as u8));
                }
            });
            self.eq_group.add(&row);
            self.eq_rows.borrow_mut().push((row, check));
        }
        *self.shown_presets.borrow_mut() = names;
    }

    fn update(self: &Rc<Self>, s: &State) {
        self.guard.set(true);
        self.rebuild_presets(s);

        // Banner
        if s.tool_missing {
            self.banner.set_title(tr("`headsetcontrol` is not installed"));
            self.banner.set_revealed(true);
        } else if !s.connected {
            self.banner.set_title(tr("No SteelSeries headset found. Is the USB dongle plugged in?"));
            self.banner.set_revealed(true);
        } else {
            self.banner.set_revealed(false);
        }

        // Status
        self.name.set_label(if s.name.is_empty() { tr("Headset") } else { &s.name });
        self.status.set_label(if !s.connected {
            tr("Not connected")
        } else if !s.online {
            tr("Powered off")
        } else if s.charging {
            tr("Connected · charging")
        } else {
            tr("Connected")
        });
        match s.battery {
            Some(b) => {
                self.battery_bar.set_value(b as f64 / 100.0);
                self.battery_label.set_label(&format!("{b}%"));
            }
            None => {
                self.battery_bar.set_value(0.0);
                self.battery_label.set_label("–");
            }
        }
        self.chatmix.set_value(s.chatmix.unwrap_or(64) as f64);
        self.chatmix.set_sensitive(s.online);

        // EQ
        let active = s.config.eq_preset.map(usize::from);
        for (i, (_, check)) in self.eq_rows.borrow().iter().enumerate() {
            check.set_active(Some(i) == active);
        }
        let shown = active.and_then(|i| s.presets.get(i)).or(s.presets.first());
        *self.eq_bands.borrow_mut() = shown.map(|p| p.bands.clone()).unwrap_or_default();
        self.eq_plot.queue_draw();

        // Settings
        if let Some(v) = s.config.sidetone {
            self.sidetone.set_value(v as f64);
        }
        if let Some(m) = s.config.inactive_minutes {
            if let Some(pos) = AUTO_OFF.iter().position(|x| *x == m) {
                self.auto_off.set_selected(pos as u32);
            }
        }
        self.autoswitch.set_active(s.config.autoswitch);
        self.restore.set_active(s.config.restore_output);
        self.mix_on.set_active(s.config.chatmix);
        self.mix_invert.set_active(s.config.chatmix_invert);
        let apps = s.config.chat_apps.join(", ");
        if !self.chat_apps.has_focus() && self.chat_apps.text() != apps {
            self.chat_apps.set_text(&apps);
        }

        self.guard.set(false);
    }
}
