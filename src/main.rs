mod audio;
mod mixer;

use audio::{Decision, Device, Group, Prefs, Process, Route, APP_DEFAULT, APP_MAX, DEVICE_MAX};
use eframe::egui::{
    self as e, Align2, Color32 as C, FontFamily, FontId, Key, Pos2, Rect, RichText, Sense, Stroke,
    Vec2,
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{Duration, Instant},
};

const TITLE: &str = "Звуковой пульт";
const W: f32 = 340.;
const H: f32 = 412.;
const BLUE: C = C::from_rgb(0, 122, 255);
const BG: C = C::from_rgb(21, 21, 22);
const ROW: C = C::from_rgb(30, 30, 31);
const TEXT: C = C::from_rgb(232, 232, 233);
const MUTED: C = C::from_rgb(155, 155, 158);
const LINE: C = C::from_rgb(58, 58, 60);
const ERR: C = C::from_rgb(255, 111, 105);
const BOLD: &str = "panel-bold";
const POLL_INTERVAL: Duration = Duration::from_millis(650);
const DEVICE_FALLBACK: Duration = Duration::from_secs(5);
const SAVE_DELAY: Duration = Duration::from_millis(350);
const SAVE_RETRY: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Input,
    Output,
    Mixer,
}
impl Tab {
    fn input(self) -> bool {
        self == Self::Input
    }
}
struct Shot {
    path: PathBuf,
    frames: u32,
}
enum Dialog {
    Create {
        input: bool,
        name: String,
        members: Vec<String>,
    },
    Rename {
        input: bool,
        dev: Device,
        name: String,
    },
    Delete {
        input: bool,
        dev: Device,
    },
    Help,
}

struct Panel {
    prefs: Prefs,
    devs: Vec<Device>,
    procs: Vec<Process>,
    current: [u32; 2],
    tab: Tab,
    shot: Option<Shot>,
    last_devices_scan: Instant,
    last_mixer_scan: Option<Instant>,
    device_generation: u32,
    prefs_path: Option<PathBuf>,
    save_at: Option<Instant>,
    mixer: mixer::Mixer,
    auto_retry: [Option<(u32, Instant)>; 2],
    errors: Option<String>,
    ignored: [bool; 2],
    expanded: BTreeSet<String>,
    dragging: Option<String>,
    deleting_groups: BTreeSet<String>,
    dialog: Option<Dialog>,
    tray: bool,
    visible: bool,
    quitting: bool,
    meter_device: u32,
}
fn index(input: bool) -> usize {
    usize::from(!input)
}
fn font(n: f32, bold: bool) -> FontId {
    FontId::new(
        n,
        if bold {
            FontFamily::Name(BOLD.into())
        } else {
            FontFamily::Proportional
        },
    )
}
fn p(x: f32, y: f32) -> Pos2 {
    e::pos2(x, y)
}
fn v(x: f32, y: f32) -> Vec2 {
    e::vec2(x, y)
}
fn rr(r: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(r.min + v(x, y), v(w, h))
}
fn color(n: u8) -> C {
    C::from_gray(n)
}
fn txt(ui: &e::Ui, pos: Pos2, text: impl AsRef<str>, size: f32, bold: bool, c: C) {
    ui.painter()
        .text(pos, Align2::LEFT_CENTER, text.as_ref(), font(size, bold), c);
}
fn centered(ui: &e::Ui, pos: Pos2, text: &str, size: f32, bold: bool, c: C) {
    ui.painter()
        .text(pos, Align2::CENTER_CENTER, text, font(size, bold), c);
}
fn fitting(ui: &e::Ui, text: &str, max: f32, size: f32, bold: bool) -> String {
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font(size, bold), TEXT)
            .size()
            .x
    };
    if width(text) <= max {
        return text.to_owned();
    }
    let mut s = String::new();
    for c in text.chars() {
        s.push(c);
        if width(&format!("{s}…")) > max {
            s.pop();
            break;
        }
    }
    s.push('…');
    s
}
fn fonts(ctx: &e::Context) {
    let mut f = e::FontDefinitions::default();
    for (name, file) in [
        ("panel", "/System/Library/Fonts/Supplemental/Arial.ttf"),
        (BOLD, "/System/Library/Fonts/Supplemental/Arial Bold.ttf"),
    ] {
        if let Ok(b) = std::fs::read(file) {
            f.font_data
                .insert(name.into(), std::sync::Arc::new(e::FontData::from_owned(b)));
        }
    }
    let mut base = f.families[&FontFamily::Proportional].clone();
    if f.font_data.contains_key("panel") {
        base.insert(0, "panel".into());
    }
    let mut bold = base.clone();
    if f.font_data.contains_key(BOLD) {
        bold.insert(0, BOLD.into());
    }
    f.families.insert(FontFamily::Proportional, base);
    f.families.insert(FontFamily::Name(BOLD.into()), bold);
    ctx.set_fonts(f);
    let mut vis = e::Visuals::dark();
    vis.override_text_color = Some(TEXT);
    vis.panel_fill = BG;
    vis.window_fill = ROW;
    vis.extreme_bg_color = color(22);
    vis.selection.bg_fill = BLUE;
    ctx.set_visuals(vis);
}
impl Panel {
    fn new(ctx: &e::Context, shot: Option<PathBuf>, tab: Tab) -> Self {
        fonts(ctx);
        let shot = shot.map(|path| Shot { path, frames: 0 });
        let (mut prefs, prefs_path, errors) = if shot.is_some() {
            (Prefs::default(), None, None)
        } else {
            match Prefs::location().and_then(|path| Prefs::load(&path).map(|prefs| (prefs, path))) {
                Ok((prefs, path)) => (prefs, Some(path), None),
                Err(error) => (
                    Prefs::default(),
                    None,
                    Some(format!("Ошибка чтения настроек: {error}")),
                ),
            }
        };
        prefs.apps.retain(|_, pref| pref.needs_mixer());
        let mut a = Self {
            prefs,
            devs: vec![],
            procs: vec![],
            current: [0, 0],
            tab,
            shot,
            last_devices_scan: Instant::now(),
            last_mixer_scan: None,
            device_generation: audio::device_generation(),
            prefs_path,
            save_at: None,
            mixer: mixer::Mixer::default(),
            auto_retry: [None, None],
            errors,
            ignored: [false, false],
            expanded: BTreeSet::new(),
            dragging: None,
            deleting_groups: BTreeSet::new(),
            dialog: None,
            tray: false,
            visible: true,
            quitting: false,
            meter_device: 0,
        };
        if a.shot.is_none() {
            audio::watch_devices(ctx);
            a.restore_groups();
        }
        a.scan_devices();
        if a.tab == Tab::Mixer || !a.prefs.apps.is_empty() {
            a.scan_mixer(false);
        }
        a
    }
    fn restore_groups(&mut self) {
        for input in [true, false] {
            for (uid, config) in &self.prefs.list(input).groups {
                if !config.members.is_empty() {
                    if let Err(status) = audio::configure(uid, config, input, false) {
                        self.errors = Some(format!(
                            "Не удалось восстановить «{}» ({status})",
                            config.name
                        ));
                    }
                }
            }
        }
    }
    fn edit_group(&mut self, input: bool, d: &Device, name: String, members: Vec<String>) -> i32 {
        let group = Group { name, members };
        let code = if group.members.is_empty() {
            audio::remove(&d.uid)
        } else {
            audio::configure(&d.uid, &group, input, true)
                .err()
                .unwrap_or(0)
        };
        if code == 0 {
            self.prefs.list_mut(input).save_group(d.uid.clone(), group);
            self.change();
            self.scan_devices();
        }
        code
    }
    fn change(&mut self) {
        if self.prefs_path.is_some() {
            self.save_at = Some(Instant::now() + SAVE_DELAY);
        }
    }
    fn save_preferences(&mut self) -> bool {
        let Some(path) = self
            .prefs_path
            .as_deref()
            .filter(|_| self.save_at.is_some())
        else {
            return true;
        };
        match self.prefs.save(path) {
            Ok(()) => {
                self.save_at = None;
                true
            }
            Err(error) => {
                self.errors = Some(format!("Не удалось сохранить настройки: {error}"));
                self.save_at = Some(Instant::now() + SAVE_RETRY);
                false
            }
        }
    }
    fn report(&mut self, operation: &str, status: i32) {
        self.errors = (status != 0).then(|| format!("{operation} ({status})"));
    }
    fn scan_devices(&mut self) {
        self.last_devices_scan = Instant::now();
        let generation = audio::device_generation();
        let hardware_changed = self.device_generation != generation;
        self.device_generation = generation;
        let previous = self.current;
        let previous_devices = std::mem::replace(&mut self.devs, audio::devices());
        // CoreAudio may keep publishing a group for a moment after deletion.
        self.deleting_groups
            .retain(|uid| self.devs.iter().any(|device| device.uid == *uid));
        self.devs.retain(|device| {
            !self.deleting_groups.contains(&device.uid)
                && ![&self.prefs.input, &self.prefs.output]
                    .into_iter()
                    .any(|list| {
                        list.groups
                            .get(&device.uid)
                            .is_some_and(|group| group.members.is_empty())
                    })
        });
        for input in [true, false] {
            let i = index(input);
            self.current[i] = audio::default(input);
            let l = self.prefs.list_mut(input);
            if l.observe(&self.devs, input) {
                self.change();
            }
        }
        if self.shot.is_some() {
            return;
        }
        if hardware_changed
            || previous != self.current
            || !previous_devices
                .iter()
                .map(|d| (d.id, d.input, d.output))
                .eq(self.devs.iter().map(|d| (d.id, d.input, d.output)))
        {
            self.auto_retry = [None, None];
        }
        self.recheck_auto();
        if self.prefs.visualizer {
            if self.meter_device != self.current[0] {
                audio::meter(false);
                self.meter_device = self.current[0];
                if self.meter_device != 0 {
                    audio::meter(true);
                }
            }
            audio::meter_refresh();
        }
    }
    fn scan_mixer(&mut self, force: bool) {
        self.last_mixer_scan = Some(Instant::now());
        self.procs = audio::processes();
        self.mixer.retain(&self.procs);
        if self.shot.is_none() {
            for row in &self.procs {
                if let Some(prefs) = self.prefs.apps.get(&row.key) {
                    self.mixer.update(
                        row,
                        prefs,
                        &self.devs,
                        self.current[1],
                        self.device_generation,
                        force,
                    );
                }
            }
        }
    }
    fn recheck_auto(&mut self) {
        for input in [true, false] {
            let i = index(input);
            let l = self.prefs.list(input);
            if !l.auto {
                continue;
            }
            if let Some(target) = l.best(&self.devs, input) {
                if target != self.current[i]
                    && !self.auto_retry[i]
                        .is_some_and(|(id, at)| id == target && Instant::now() < at)
                {
                    let code = audio::select(target, input);
                    if code == 0 {
                        self.current[i] = audio::default(input);
                        self.auto_retry[i] = None;
                    } else {
                        self.auto_retry[i] = Some((target, Instant::now() + DEVICE_FALLBACK));
                        self.report("Не удалось выбрать устройство", code);
                    }
                } else if target == self.current[i] {
                    self.auto_retry[i] = None;
                }
            }
        }
    }
    fn choose(&mut self, d: &Device, input: bool) {
        if self.shot.is_some() {
            return;
        }
        let code = self
            .prefs
            .list_mut(input)
            .manual_selection(|| audio::select(d.id, input));
        self.auto_retry[index(input)] = None;
        self.change();
        self.report("Не удалось выбрать устройство", code);
        if code == 0 {
            self.current[index(input)] = audio::default(input);
        }
    }
    fn refresh_all(&mut self) {
        self.auto_retry = [None, None];
        self.scan_devices();
        self.scan_mixer(true);
    }

    fn update_audio(&mut self, ctx: &e::Context) {
        if !self.tray {
            self.tray = audio::tray_install();
            if !self.tray {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let close = ctx.input(|i| i.viewport().close_requested());
        if close {
            ctx.send_viewport_cmd(e::ViewportCommand::CancelClose);
        }
        if close
            || (self.dialog.is_none()
                && ctx.input(|i| i.key_pressed(Key::Escape) && i.modifiers.is_none()))
        {
            audio::tray_hide();
        }
        let visible = audio::tray_visible();
        let reopened = visible && !self.visible;
        self.visible = visible;

        let active_mixer = !self.prefs.apps.is_empty();
        let device_interval = if visible && self.tab != Tab::Mixer {
            Some(POLL_INTERVAL)
        } else if visible
            || active_mixer
            || self.prefs.visualizer
            || self.prefs.input.auto
            || self.prefs.output.auto
        {
            Some(DEVICE_FALLBACK)
        } else {
            None
        };
        let device_changed = self.device_generation != audio::device_generation();
        if reopened
            || device_changed
            || device_interval.is_some_and(|delay| self.last_devices_scan.elapsed() >= delay)
        {
            self.scan_devices();
        }
        if let Some(delay) = device_interval {
            ctx.request_repaint_after(delay.saturating_sub(self.last_devices_scan.elapsed()));
        }

        if audio::supported() && (active_mixer || (visible && self.tab == Tab::Mixer)) {
            if reopened
                || device_changed
                || self
                    .last_mixer_scan
                    .is_none_or(|last| last.elapsed() >= POLL_INTERVAL)
            {
                self.scan_mixer(false);
            }
            if let Some(last) = self.last_mixer_scan {
                ctx.request_repaint_after(POLL_INTERVAL.saturating_sub(last.elapsed()));
            }
        } else {
            self.last_mixer_scan = None;
        }

        if self
            .save_at
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            self.save_preferences();
        }
        if let Some(deadline) = self.save_at {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        if visible
            && self.tab == Tab::Input
            && self.prefs.visualizer
            && self.meter_device != 0
            && audio::meter_status() == 0
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    fn settings(&mut self, ui: &mut e::Ui) {
        let active = audio::login_enabled();
        if ui
            .button(if active {
                "Не запускать при входе"
            } else {
                "Запускать при входе"
            })
            .clicked()
        {
            let code = audio::login(!active);
            self.report(
                if code == -2 {
                    "Автозапуск доступен из установленного приложения"
                } else {
                    "Не удалось изменить запуск при входе"
                },
                code,
            );
            ui.close();
        }
        if ui
            .button(if self.prefs.visualizer {
                "Выключить индикатор микрофона"
            } else {
                "Включить индикатор микрофона"
            })
            .clicked()
        {
            self.prefs.visualizer = !self.prefs.visualizer;
            self.meter_device = self.current[0];
            audio::meter(self.prefs.visualizer && self.meter_device != 0);
            self.change();
            ui.close();
        }
        if ui.button("Удалить отключённые из списков").clicked() {
            for input in [true, false] {
                let off: Vec<_> =
                    self.prefs
                        .list(input)
                        .keys
                        .iter()
                        .filter(|k| {
                            !self.prefs.list(input).groups.contains_key(k.as_str())
                                && !self.devs.iter().any(|d| {
                                    d.priority_key(input) == k.as_str() && d.supports(input)
                                })
                        })
                        .cloned()
                        .collect();
                for k in off {
                    self.prefs.list_mut(input).forget(&k);
                }
            }
            self.change();
            ui.close();
        }
        if ui.button("Настройки звука macOS").clicked() {
            open_url("x-apple.systempreferences:com.apple.Sound-Settings.extension");
            ui.close();
        }
        ui.separator();
        if ui.button("Закрыть панель").clicked() {
            ui.close();
            audio::tray_hide();
        }
        if ui.button("Выйти").clicked() {
            ui.close();
            if self.save_preferences() {
                self.quitting = true;
                ui.ctx().send_viewport_cmd(e::ViewportCommand::Close);
            }
        }
    }
    fn header(&mut self, ui: &mut e::Ui, r: Rect) {
        txt(ui, r.min + v(14., 25.), TITLE, 14.4, true, TEXT);
        let help = rr(r, r.width() - 66., 12., 24., 25.);
        if icon_button(ui, help, "help", "Как пользоваться", MUTED).clicked() {
            self.dialog = Some(Dialog::Help);
        }
        let gear = rr(r, r.width() - 38., 12., 24., 25.);
        let response = icon_button(ui, gear, "gear", "Настройки", MUTED);
        e::Popup::menu(&response).show(|ui| self.settings(ui));
        let handle = rr(r, 10., 8., (r.width() - 86.).max(40.), 30.);
        if ui
            .interact(handle, ui.id().with("window drag"), Sense::drag())
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(e::ViewportCommand::StartDrag);
        }
        let seg = rr(r, 16., 53., r.width() - 32., 34.);
        ui.painter().rect_filled(seg, 10, color(30));
        let tabs = [
            (Tab::Input, "Вход", "mic"),
            (Tab::Output, "Выход", "speaker"),
            (Tab::Mixer, "Микшер", "mixer"),
        ];
        let sw = (seg.width() - 8.) / 3.;
        for (i, (tab, label, glyph)) in tabs.into_iter().enumerate() {
            let piece = rr(seg, 4. + sw * i as f32, 4., sw, 26.);
            let res = ui
                .interact(piece, ui.id().with(label), Sense::click())
                .on_hover_cursor(e::CursorIcon::PointingHand);
            if res.clicked() {
                self.tab = tab;
                ui.ctx().request_repaint();
            }
            let active = self.tab == tab;
            if active || res.hovered() {
                ui.painter()
                    .rect_filled(piece, 7, if active { BLUE } else { color(42) });
            }
            let width = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font(13.5, true), TEXT)
                .size()
                .x;
            let x = piece.center().x - (width + 22.) / 2.;
            icon(ui, p(x + 7., piece.center().y), glyph, TEXT, 13.);
            txt(ui, p(x + 22., piece.center().y), label, 13.5, true, TEXT);
        }
    }
    fn device_body(&mut self, ui: &mut e::Ui, r: Rect) {
        let input = self.tab.input();
        let idx = index(input);
        let current = self.current[idx];
        let device = self.devs.iter().find(|x| x.id == current).cloned();
        let volume = device.as_ref().and_then(|d| d.level(input));
        let muted = device.as_ref().and_then(|d| d.mute(input));
        let button = icon_button(
            ui,
            rr(r, 15., 93., 32., 26.),
            if muted == Some(true) {
                "muted"
            } else if input {
                "mic"
            } else {
                "speaker"
            },
            if input {
                "Выключить или включить микрофон"
            } else {
                "Выключить или включить звук"
            },
            if muted.is_some() { TEXT } else { color(79) },
        );
        if button.clicked() {
            if let Some(m) = muted {
                let code = audio::control(current, input, true, if m { 0. } else { 1. });
                self.report("Не удалось изменить звук", code);
                self.scan_devices();
            }
        }
        let mut a = volume.unwrap_or(0.);
        if slider(
            ui,
            rr(r, 52., 95., r.width() - 72., 22.),
            "device volume",
            &mut a,
            DEVICE_MAX,
            22.,
            volume.is_some(),
        )
        .changed()
        {
            let code = audio::control(current, input, false, a);
            self.report("Не удалось изменить громкость", code);
            if code == 0 {
                if let Some(d) = self.devs.iter_mut().find(|d| d.id == current) {
                    if input {
                        d.in_level = Some(a)
                    } else {
                        d.out_level = Some(a)
                    }
                }
            }
        }
        let bottom = r.height() - 44.;
        let area = rr(r, 1., 126., r.width() - 2., (bottom - 126.).max(44.));
        ui.painter().rect_filled(area, 0, ROW);
        let list = self.prefs.list(input).clone();
        ui.scope_builder(e::UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            ui.spacing_mut().item_spacing.y = 0.;
            e::ScrollArea::vertical()
                .id_salt(("devices", idx))
                .max_height(area.height())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let shown = list.keys.iter().filter(|k| !list.ignored.contains(*k));
                    let mut count = 0;
                    for key in shown {
                        self.device_row(ui, key, &list, input, current, false);
                        count += 1;
                    }
                    if !list.ignored.is_empty() {
                        let (a, res) =
                            ui.allocate_exact_size(v(ui.available_width(), 34.), Sense::click());
                        if res.clicked() {
                            self.ignored[idx] = !self.ignored[idx];
                        }
                        icon(
                            ui,
                            a.min + v(23., 17.),
                            if self.ignored[idx] { "down" } else { "right" },
                            MUTED,
                            11.,
                        );
                        icon(ui, a.min + v(41., 17.), "hidden", MUTED, 13.);
                        txt(
                            ui,
                            a.min + v(58., 17.),
                            format!("Скрытые: {}", list.ignored.len()),
                            12.5,
                            false,
                            MUTED,
                        );
                        if self.ignored[idx] {
                            for key in &list.ignored {
                                self.device_row(ui, key, &list, input, current, true);
                            }
                        }
                        count += 1;
                    }
                    if count == 0 {
                        ui.add_space(16.);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("Нет доступных устройств").color(MUTED));
                        });
                    }
                });
        });
        let add = rr(r, r.width() - 39., bottom + 9., 26., 26.);
        let toggle = rr(r, 16., bottom + 14., 36., 16.);
        let auto = list.auto;
        let switch = ui
            .interact(
                rr(r, 14., bottom + 4., r.width() - 58., 33.),
                ui.id().with("automatic"),
                Sense::click(),
            )
            .on_hover_cursor(e::CursorIcon::PointingHand)
            .on_hover_text("macOS будет использовать первое доступное устройство в списке");
        ui.painter()
            .rect_filled(toggle, 8, if auto { BLUE } else { color(51) });
        ui.painter().rect_filled(
            rr(toggle, if auto { 13. } else { 2. }, 2., 21., 12.),
            6,
            C::WHITE,
        );
        txt(
            ui,
            r.min + v(58., bottom + 22.),
            if auto {
                "Автопереключение включено"
            } else {
                "Автопереключение выключено"
            },
            11.7,
            true,
            if auto { TEXT } else { MUTED },
        );
        if switch.clicked() {
            self.prefs.list_mut(input).auto = !auto;
            self.auto_retry[idx] = None;
            self.change();
            self.recheck_auto();
        }
        if icon_button(ui, add, "plus", "Объединить устройства", MUTED).clicked()
        {
            self.dialog = Some(Dialog::Create {
                input,
                name: String::new(),
                members: vec![],
            });
        }
        if self.prefs.visualizer && input {
            let status = audio::meter_status();
            let x = if status != 0 {
                0.
            } else {
                audio::meter_level().clamp(0., 1.)
            };
            let meter = rr(r, 53., 119., r.width() - 74., 3.);
            ui.painter().rect_filled(meter, 1, color(51));
            ui.painter().rect_filled(
                rr(meter, 0., 0., meter.width() * x, 3.),
                1,
                C::from_rgb(60, 211, 116),
            );
            if status < 0 {
                let a = ui
                    .interact(
                        meter.expand(2.),
                        ui.id().with("mic permission"),
                        if status == -1 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    )
                    .on_hover_text(if status == -1 {
                        "Разрешите микрофон в настройках macOS"
                    } else {
                        "Не удалось запустить индикатор микрофона"
                    });
                if a.clicked() {
                    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone");
                }
            }
        }
    }
    fn device_row(
        &mut self,
        ui: &mut e::Ui,
        key: &str,
        list: &audio::List,
        input: bool,
        current: u32,
        ignored: bool,
    ) {
        let live = self
            .devs
            .iter()
            .find(|d| d.priority_key(input) == key && d.supports(input))
            .cloned();
        let config = list.groups.get(key);
        let online = live.is_some();
        let active = live.as_ref().is_some_and(|d| d.id == current);
        let d = if let Some(config) = config {
            let mut d = live.unwrap_or_else(|| Device {
                uid: key.to_owned(),
                ..Default::default()
            });
            d.members.clone_from(&config.members);
            d.name.clone_from(&config.name);
            Some(d)
        } else {
            live
        };
        let own = config.is_some()
            || (!self.prefs.list(!input).groups.contains_key(key)
                && d.as_ref().is_some_and(Device::own_group));
        let group = own || d.as_ref().is_some_and(|d| !d.members.is_empty());
        let (r, res) = ui.allocate_exact_size(v(ui.available_width(), 36.), Sense::click());
        let drag_rect = rr(r, r.width() - 35., 0., 32., 36.);
        let drag = ui
            .interact(drag_rect, ui.id().with((key, "drag")), Sense::drag())
            .on_hover_cursor(e::CursorIcon::Grab)
            .on_hover_text("Перетащите, чтобы изменить приоритет");
        if !ignored && drag.drag_started() {
            self.dragging = Some(key.to_owned());
        }
        if !ignored
            && ui.input(|i| i.pointer.any_released())
            && ui
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| r.contains(p))
        {
            if let Some(from) = self.dragging.take() {
                self.prefs.list_mut(input).move_to(&from, key);
                self.change();
                self.recheck_auto();
            }
        }
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| r.contains(p));
        if hover || self.dragging.as_deref() == Some(key) {
            ui.painter().rect_filled(r, 0, color(40));
        }
        let circle = r.min + v(27., 18.);
        ui.painter().circle_filled(
            circle,
            12.,
            if active {
                C::from_rgb(9, 148, 244)
            } else {
                color(65)
            },
        );
        let transport = d.as_ref().map_or(0, |x| x.transport);
        icon(
            ui,
            circle,
            if group {
                "layers"
            } else if transport == u32::from_be_bytes(*b"blue")
                || transport == u32::from_be_bytes(*b"blea")
            {
                "phones"
            } else if input {
                "mic"
            } else {
                "speaker"
            },
            if online { TEXT } else { MUTED },
            14.,
        );
        let name = d
            .as_ref()
            .map(|d| d.name.as_str())
            .or_else(|| list.names.get(key).map(|s| s.as_str()))
            .unwrap_or(key);
        txt(
            ui,
            r.min + v(47., 18.),
            fitting(
                ui,
                name,
                r.width() - if group { 104. } else { 86. },
                13.2,
                active,
            ),
            13.2,
            active,
            if online && !ignored { TEXT } else { MUTED },
        );
        ui.painter().hline(
            (r.left() + 47.)..=r.right(),
            r.bottom() - 0.5,
            Stroke::new(1_f32, LINE),
        );
        if !ignored {
            icon(
                ui,
                drag_rect.center(),
                "drag",
                if online { MUTED } else { color(86) },
                14.,
            );
        }
        if group {
            let grp = rr(r, r.width() - 58., 5., 25., 26.);
            if icon_button(ui, grp, "gear", "Состав устройства", MUTED).clicked() {
                if !self.expanded.remove(key) {
                    self.expanded.insert(key.to_owned());
                }
            }
        }
        if res.clicked()
            && online
            && !ignored
            && res
                .interact_pointer_pos()
                .is_none_or(|p| p.x < r.right() - if group { 58. } else { 35. })
        {
            self.choose(d.as_ref().unwrap(), input);
        }
        res.context_menu(|ui| {
            if !ignored && ui.button("Поднять в начало").clicked() {
                self.prefs.list_mut(input).top(key);
                self.change();
                self.recheck_auto();
                ui.close();
            }
            if !ignored {
                ui.horizontal(|ui| {
                    if ui.button("↑ Выше").clicked() {
                        self.prefs.list_mut(input).step(key, -1);
                        self.change();
                        self.recheck_auto();
                        ui.close();
                    }
                    if ui.button("↓ Ниже").clicked() {
                        self.prefs.list_mut(input).step(key, 1);
                        self.change();
                        self.recheck_auto();
                        ui.close();
                    }
                });
            }
            if let Some(selected) = d.as_ref().filter(|_| online && !group && !ignored) {
                ui.menu_button("Объединить с…", |ui| {
                    let candidates = self.devs.clone();
                    for x in candidates
                        .iter()
                        .filter(|x| x.supports(input) && x.uid != selected.uid && !x.own_group())
                    {
                        if ui.button(&x.name).clicked() {
                            self.dialog = Some(Dialog::Create {
                                input,
                                name: format!("{} + {}", name, x.name),
                                members: vec![selected.uid.clone(), x.uid.clone()],
                            });
                            ui.close();
                        }
                    }
                });
            }
            if ui
                .button(if ignored {
                    "Показать устройство"
                } else {
                    "Скрыть устройство"
                })
                .clicked()
            {
                let l = self.prefs.list_mut(input);
                if ignored {
                    l.unignore(key)
                } else {
                    l.ignore(key)
                }
                self.change();
                self.recheck_auto();
                ui.close();
            }
            if !online && !own && ui.button("Забыть устройство").clicked() {
                self.prefs.list_mut(input).forget(key);
                self.change();
                ui.close();
            }
            if own {
                let x = d.as_ref().unwrap();
                if ui.button("Переименовать…").clicked() {
                    self.dialog = Some(Dialog::Rename {
                        input,
                        dev: x.clone(),
                        name: x.name.clone(),
                    });
                    ui.close();
                }
                if ui.button("Удалить…").clicked() {
                    self.dialog = Some(Dialog::Delete {
                        input,
                        dev: x.clone(),
                    });
                    ui.close();
                }
            }
        });
        if group && self.expanded.contains(key) {
            let d = d.unwrap();
            let candidates = self.devs.clone();
            let mut edit = None;
            e::Frame::new()
                .fill(color(36))
                .inner_margin(e::Margin {
                    left: 16,
                    right: 12,
                    top: 4,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    for x in candidates
                        .iter()
                        .filter(|x| x.supports(input) && !x.own_group())
                    {
                        let mut selected = d.members.contains(&x.uid);
                        if ui
                            .add_enabled(own, e::Checkbox::new(&mut selected, &x.name))
                            .changed()
                        {
                            let mut m = d.members.clone();
                            if selected {
                                m.push(x.uid.clone())
                            } else {
                                m.retain(|u| u != &x.uid)
                            }
                            edit = Some(m);
                        }
                    }
                    if own {
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Переименовать").clicked() {
                                self.dialog = Some(Dialog::Rename {
                                    input,
                                    dev: d.clone(),
                                    name: d.name.clone(),
                                });
                            }
                            if ui.button("Удалить").clicked() {
                                self.dialog = Some(Dialog::Delete {
                                    input,
                                    dev: d.clone(),
                                });
                            }
                        });
                    }
                });
            if let Some(m) = edit {
                let c = self.edit_group(input, &d, d.name.clone(), m);
                self.report("Не удалось изменить состав", c);
            }
        }
    }
    fn mixer(&mut self, ui: &mut e::Ui, r: Rect) {
        let area = rr(r, 16., 94., r.width() - 28., r.height() - 132.);
        if !audio::supported() {
            txt(
                ui,
                area.min + v(0., 30.),
                "Для микшера нужна macOS 14.4 или новее",
                12.,
                false,
                MUTED,
            );
        } else if self.procs.is_empty() {
            txt(
                ui,
                area.min + v(0., 30.),
                "Нет открытых приложений со звуком",
                12.,
                false,
                MUTED,
            );
        } else {
            let rows = std::mem::take(&mut self.procs);
            ui.scope_builder(e::UiBuilder::new().max_rect(area), |ui| {
                ui.set_clip_rect(area);
                ui.spacing_mut().item_spacing.y = 0.;
                e::ScrollArea::vertical()
                    .id_salt("mix scroll")
                    .max_height(area.height())
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in &rows {
                            self.process_row(ui, row);
                        }
                    });
            });
            self.procs = rows;
        }
        let reload = rr(r, 12., r.height() - 33., 92., 26.);
        let response = ui
            .interact(reload, ui.id().with("refresh"), Sense::click())
            .on_hover_cursor(e::CursorIcon::PointingHand);
        if response.clicked() {
            self.refresh_all();
        }
        icon(ui, reload.min + v(10., 13.), "refresh", MUTED, 13.);
        txt(
            ui,
            reload.min + v(22., 13.),
            "Обновить",
            11.5,
            false,
            if response.hovered() { TEXT } else { MUTED },
        );
        if self.mixer.has_errors() {
            let a = rr(r, 120., r.height() - 33., r.width() - 133., 26.);
            if ui
                .interact(a, ui.id().with("permission shortcut"), Sense::click())
                .on_hover_cursor(e::CursorIcon::PointingHand)
                .clicked()
            {
                open_url(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                );
            }
            txt(
                ui,
                a.min + v(2., 13.),
                "Доступ к системному звуку…",
                11.,
                false,
                ERR,
            );
        }
    }
    fn process_row(&mut self, ui: &mut e::Ui, row: &Process) {
        let mut prefs = self.prefs.apps.get(&row.key).cloned().unwrap_or_default();
        let decision = prefs.decision(row, &self.devs, self.current[1]);
        let fail = self.mixer.error(&row.key);
        let error_message;
        let warning = if let Some(code) = fail {
            error_message = format!("Не удалось применить настройки звука ({code})");
            Some(error_message.as_str())
        } else {
            match decision {
                Decision::Fallback(_) => Some("Выбранный выход отключён; используется системный."),
                Decision::Choose => Some("Выберите выход, чтобы изменить громкость."),
                Decision::Unavailable => Some("Подключите устройство вывода."),
                _ => None,
            }
        };
        let (r, card) = ui.allocate_exact_size(
            v(
                ui.available_width().min(300.),
                if warning.is_some() { 95. } else { 79. },
            ),
            Sense::click(),
        );
        let first = row
            .name
            .chars()
            .find(|c| c.is_alphabetic())
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or("•".into());
        let t = row
            .key
            .bytes()
            .fold(0u8, |a, b| a.wrapping_mul(31).wrapping_add(b));
        let palette = [
            C::from_rgb(63, 88, 123),
            C::from_rgb(101, 65, 123),
            C::from_rgb(51, 106, 98),
            C::from_rgb(133, 85, 54),
            C::from_rgb(70, 87, 139),
        ];
        let symbol = rr(r, 2., 12., 18., 18.);
        ui.painter()
            .rect_filled(symbol, 4, palette[t as usize % palette.len()]);
        centered(ui, symbol.center(), &first, 12., true, TEXT);
        txt(
            ui,
            r.min + v(30., 21.),
            fitting(ui, &row.name, r.width() - 101., 13.4, true),
            13.4,
            true,
            TEXT,
        );
        let status = rr(r, r.width() - 65., 10., 20., 22.);
        let mut changed = false;
        if icon_button(
            ui,
            status,
            if prefs.mute {
                "muted"
            } else if row.playing {
                "playing"
            } else {
                "pause"
            },
            if prefs.mute {
                "Включить звук"
            } else {
                "Выключить звук"
            },
            if prefs.mute {
                ERR
            } else if row.playing {
                C::from_rgb(68, 210, 120)
            } else {
                MUTED
            },
        )
        .clicked()
        {
            prefs.mute = !prefs.mute;
            changed = true;
        }
        ui.painter().text(
            r.min + v(r.width() - 1., 21.),
            Align2::RIGHT_CENTER,
            format!("{}%", (prefs.gain * 100.).round() as u32),
            font(13.2, false),
            TEXT,
        );
        let route_width = 132.;
        let s = slider(
            ui,
            rr(r, 0., 39., r.width() - route_width - 8., 26.),
            (&row.key, "gain"),
            &mut prefs.gain,
            APP_MAX,
            6.,
            true,
        );
        if s.changed() {
            changed = true;
        }
        let ar = rr(r, r.width() - route_width, 40., route_width, 24.);
        let response = ui
            .interact(ar, ui.id().with((&row.key, "route")), Sense::click())
            .on_hover_cursor(e::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            ar,
            6,
            if response.hovered() {
                color(49)
            } else {
                color(41)
            },
        );
        let route = match &prefs.route {
            Route::App => "Как в приложении".into(),
            Route::System => "Системный выход".into(),
            Route::Device(u) => self.devs.iter().find(|d| &d.uid == u).map_or_else(
                || {
                    self.prefs
                        .output
                        .names
                        .get(u)
                        .cloned()
                        .unwrap_or("Выход отключён".into())
                },
                |d| d.name.clone(),
            ),
        };
        txt(
            ui,
            ar.min + v(10., 12.),
            fitting(ui, &route, route_width - 26., 12.2, false),
            12.2,
            false,
            TEXT,
        );
        icon(ui, ar.right_center() - v(12., 0.), "chevrons", TEXT, 11.);
        e::Popup::menu(&response).show(|ui| {
            for (route, label) in [
                (Route::App, "Выход приложения"),
                (Route::System, "Системный выход"),
            ] {
                if ui.selectable_label(prefs.route == route, label).clicked() {
                    prefs.route = route;
                    changed = true;
                    ui.close();
                }
            }
            ui.separator();
            for d in self.devs.iter().filter(|d| d.output) {
                let route = Route::Device(d.uid.clone());
                if ui.selectable_label(prefs.route == route, &d.name).clicked() {
                    prefs.route = route;
                    changed = true;
                    ui.close();
                }
            }
        });
        card.context_menu(|ui| {
            if ui
                .button(if prefs.mute {
                    "Включить звук"
                } else {
                    "Выключить звук"
                })
                .clicked()
            {
                prefs.mute = !prefs.mute;
                changed = true;
                ui.close();
            }
            if ui.button("Сбросить громкость до 100 %").clicked() {
                prefs.gain = APP_DEFAULT;
                prefs.mute = false;
                changed = true;
                ui.close();
            }
        });
        if let Some(s) = warning {
            txt(
                ui,
                r.min + v(0., 76.),
                fitting(ui, s, r.width(), 11.2, false),
                11.2,
                false,
                if fail.is_some() { ERR } else { MUTED },
            );
        }
        ui.painter()
            .hline(r.x_range(), r.bottom() - 1., Stroke::new(1_f32, LINE));
        if changed {
            if self.shot.is_some() {
                return;
            }
            self.mixer.update(
                row,
                &prefs,
                &self.devs,
                self.current[1],
                self.device_generation,
                true,
            );
            if prefs.needs_mixer() {
                self.prefs.apps.insert(row.key.clone(), prefs);
            } else {
                self.prefs.apps.remove(&row.key);
            }
            self.change();
        }
    }
    fn show_dialog(&mut self, ctx: &e::Context) {
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        let title = match d {
            Dialog::Create { .. } => "Объединить устройства",
            Dialog::Rename { .. } => "Переименовать",
            Dialog::Delete { .. } => "Удалить устройство?",
            Dialog::Help => TITLE,
        };
        let modal = e::Modal::new(e::Id::new("panel modal")).show(ctx, |ui| {
            ui.set_max_width(265.);
            ui.heading(title);
            ui.add_space(3.);
            match &mut d {
                Dialog::Help => {
                    ui.label("Расположите устройства по приоритету. При включённом автопереключении macOS выбирает первое доступное устройство в каждом списке.");
                    ui.add_space(8.);
                    ui.label("Микшер запоминает громкость и выход для каждого приложения. Если выход отключён, звук временно идёт на системный.");
                    if ui.button("Закрыть").clicked() {
                        keep = false;
                    }
                }
                Dialog::Create { input, name, members } => {
                    ui.add(e::TextEdit::singleline(name).hint_text("Имя устройства"));
                    e::ScrollArea::vertical().max_height(155.).show(ui, |ui| {
                        for device in self.devs.iter().filter(|d| d.supports(*input) && !d.own_group()) {
                            let mut selected = members.contains(&device.uid);
                            if ui.checkbox(&mut selected, &device.name).changed() {
                                if selected {
                                    members.push(device.uid.clone());
                                } else {
                                    members.retain(|uid| *uid != device.uid);
                                }
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            keep = false;
                        }
                        if ui.add_enabled(!members.is_empty(), e::Button::new("Создать")).clicked() {
                            let name = match name.trim() {
                                "" => members.iter().map(|uid| {
                                    self.devs.iter().find(|device| device.uid == *uid).map(|d| d.name.as_str())
                                        .or_else(|| self.prefs.list(*input).names.get(uid).map(String::as_str))
                                        .unwrap_or(uid.as_str())
                                }).collect::<Vec<_>>().join(" + "),
                                name => name.to_owned(),
                            };
                            let config = Group { name, members: members.clone() };
                            match audio::group_uid().and_then(|uid| {
                                audio::configure(&uid, &config, *input, false).map(|_| uid)
                            }) {
                                Ok(uid) => {
                                    self.prefs.list_mut(*input).save_group(uid, config);
                                    self.errors = None;
                                    self.scan_devices();
                                    self.change();
                                    keep = false;
                                }
                                Err(code) => self.report("Не удалось объединить устройства", code),
                            }
                        }
                    });
                }
                Dialog::Rename { input, dev, name } => {
                    ui.text_edit_singleline(name);
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            keep = false;
                        }
                        if ui.add_enabled(!name.trim().is_empty(), e::Button::new("Сохранить")).clicked() {
                            let code = self.edit_group(*input, dev, name.trim().to_owned(), dev.members.clone());
                            self.report("Не удалось переименовать", code);
                            keep = code != 0;
                        }
                    });
                }
                Dialog::Delete { input, dev } => {
                    ui.label(format!("«{}» исчезнет из списка устройств macOS.", dev.name));
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            keep = false;
                        }
                        if ui.button(RichText::new("Удалить").color(ERR)).clicked() {
                            let code = audio::remove(&dev.uid);
                            self.report("Не удалось удалить устройство", code);
                            if code == 0 {
                                self.deleting_groups.insert(dev.uid.clone());
                                self.prefs.list_mut(*input).groups.remove(&dev.uid);
                                for input in [true, false] {
                                    self.prefs.list_mut(input).forget(&dev.uid);
                                }
                                self.scan_devices();
                                self.change();
                                keep = false;
                            }
                        }
                    });
                }
            }
            if let Some(msg) = self.errors.as_ref() {
                ui.label(RichText::new(msg).color(ERR));
            }
        });
        if keep && !modal.should_close() {
            self.dialog = Some(d);
        }
    }
    fn screenshot(&mut self, ctx: &e::Context) {
        let Some(s) = &mut self.shot else { return };
        s.frames += 1;
        if s.frames == 120 {
            ctx.send_viewport_cmd(e::ViewportCommand::Screenshot(e::UserData::default()));
        }
        if let Some(img) = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let e::Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        }) {
            let saved = (|| -> Result<(), Box<dyn std::error::Error>> {
                if img.pixels.len() < 100 || img.pixels.iter().all(|p| p == &img.pixels[0]) {
                    return Err("Одноцветный снимок".into());
                }
                if let Some(parent) = s.path.parent().filter(|x| !x.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)?;
                }
                let data = img
                    .pixels
                    .iter()
                    .flat_map(|x| x.to_srgba_unmultiplied())
                    .collect::<Vec<_>>();
                image::save_buffer_with_format(
                    &s.path,
                    &data,
                    img.size[0] as u32,
                    img.size[1] as u32,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )?;
                Ok(())
            })();
            if let Err(e) = saved {
                eprintln!("{e}");
                std::process::exit(1);
            }
            ctx.send_viewport_cmd(e::ViewportCommand::Close);
        } else if s.frames == 360 {
            eprintln!("Окно не вернуло снимок");
            std::process::exit(1);
        }
        ctx.request_repaint();
    }
}
impl eframe::App for Panel {
    fn clear_color(&self, _: &e::Visuals) -> [f32; 4] {
        [0., 0., 0., 0.]
    }
    fn save(&mut self, _: &mut dyn eframe::Storage) {
        self.save_preferences();
    }
    fn update(&mut self, ctx: &e::Context, _: &mut eframe::Frame) {
        if self.quitting {
            return;
        }
        if self.shot.is_none() {
            self.update_audio(ctx);
            if !self.visible {
                return;
            }
        }
        e::CentralPanel::default()
            .frame(e::Frame::NONE)
            .show(ctx, |ui| {
                let frame = ui.max_rect();
                let r = Rect::from_min_max(frame.min + v(0.7, 11.), frame.max - v(0.7, 0.7));
                ui.painter().add(e::Shape::convex_polygon(
                    vec![
                        p(r.center().x - 11., r.top() + 2.),
                        p(r.center().x - 2., r.top() - 9.),
                        p(r.center().x + 2., r.top() - 9.),
                        p(r.center().x + 11., r.top() + 2.),
                    ],
                    BG,
                    Stroke::new(1_f32, color(77)),
                ));
                ui.painter().rect(
                    r,
                    20.,
                    BG,
                    Stroke::new(1_f32, color(69)),
                    e::StrokeKind::Inside,
                );
                self.header(ui, r);
                match self.tab {
                    Tab::Mixer => self.mixer(ui, r),
                    _ => self.device_body(ui, r),
                }
                if self.dialog.is_none() {
                    if let Some(msg) = self.errors.clone() {
                        let a = rr(r, 12., r.height() - 74., r.width() - 24., 24.);
                        ui.painter().rect_filled(a, 5, color(48));
                        txt(
                            ui,
                            a.min + v(7., 12.),
                            fitting(ui, &msg, a.width() - 28., 10.5, false),
                            10.5,
                            false,
                            ERR,
                        );
                        if icon_button(
                            ui,
                            rr(a, a.width() - 22., 0., 21., 24.),
                            "close",
                            "Закрыть сообщение",
                            MUTED,
                        )
                        .clicked()
                        {
                            self.errors = None;
                        }
                    }
                }
            });
        if ctx.input(|i| i.pointer.any_released()) {
            self.dragging = None;
        }
        self.show_dialog(ctx);
        self.screenshot(ctx);
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        if self.shot.is_none() {
            self.save_preferences();
            audio::shutdown();
        }
    }
}

fn slider(
    ui: &e::Ui,
    r: Rect,
    id: impl std::hash::Hash,
    value: &mut f32,
    max: f32,
    height: f32,
    enabled: bool,
) -> e::Response {
    let mut res = ui.interact(
        r,
        ui.id().with(id),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let knob = if height > 10. { 22. } else { 18. };
    let x0 = r.left() + knob * 0.5;
    let x1 = r.right() - knob * 0.5;
    if enabled {
        if res.clicked() || res.dragged() || res.drag_started() {
            if let Some(pos) = res.interact_pointer_pos() {
                let u = (((pos.x - x0) / (x1 - x0) * max).clamp(0., max) * 100.).round() / 100.;
                if u != *value {
                    *value = u;
                    res.mark_changed();
                }
                res.request_focus();
            }
        }
        if res.has_focus() {
            let d = ui.input(|i| {
                f32::from(i.key_pressed(Key::ArrowRight)) - f32::from(i.key_pressed(Key::ArrowLeft))
            });
            if d != 0. {
                *value = (*value + d * 0.01).clamp(0., max);
                res.mark_changed();
            }
        }
    }
    let x = e::lerp(x0..=x1, (*value / max).clamp(0., 1.));
    let track = Rect::from_center_size(r.center(), v(r.width(), height));
    ui.painter().rect_filled(
        track,
        height * 0.5,
        if enabled { color(53) } else { color(39) },
    );
    if enabled {
        ui.painter().rect_filled(
            Rect::from_min_max(track.min, p(x, track.bottom())),
            height * 0.5,
            if height > 10. { color(163) } else { color(87) },
        );
        ui.painter().rect_filled(
            Rect::from_center_size(
                p(x, r.center().y),
                v(knob, if height > 10. { 22. } else { 16. }),
            ),
            11.,
            if res.is_pointer_button_down_on() {
                C::WHITE
            } else {
                color(221)
            },
        );
    }
    if enabled {
        res = res.on_hover_text(format!("{}%", (*value * 100.).round() as u32));
    }
    res
}
fn icon_button(ui: &e::Ui, r: Rect, kind: &str, tip: &str, c: C) -> e::Response {
    let res = ui
        .interact(
            r,
            ui.id().with((kind, r.min.x.to_bits(), r.min.y.to_bits())),
            Sense::click(),
        )
        .on_hover_cursor(e::CursorIcon::PointingHand)
        .on_hover_text(tip);
    if res.hovered() {
        ui.painter().rect_filled(r, 5, color(38));
    }
    icon(ui, r.center(), kind, c, 14.);
    res
}
fn icon(ui: &e::Ui, m: Pos2, kind: &str, c: C, size: f32) {
    let pp = ui.painter();
    let k = size / 16.;
    let x = |a: f32, b: f32| m + v(a * k, b * k);
    let s = Stroke::new((1.45 * k).max(0.9), c);
    let l = |a, b, d, f| {
        pp.line_segment([x(a, b), x(d, f)], s);
    };
    let path = |pts: &[(f32, f32)]| {
        pp.add(e::Shape::line(
            pts.iter().map(|(a, b)| x(*a, *b)).collect(),
            s,
        ));
    };
    match kind {
        "speaker" | "muted" => {
            pp.add(e::Shape::convex_polygon(
                [
                    (-7., -2.7),
                    (-4., -2.7),
                    (0., -6.),
                    (0., 6.),
                    (-4., 2.7),
                    (-7., 2.7),
                ]
                .into_iter()
                .map(|(a, b)| x(a, b))
                .collect(),
                c,
                Stroke::NONE,
            ));
            if kind == "muted" {
                l(2., -3., 7., 3.);
                l(2., 3., 7., -3.);
            } else {
                path(&[(2.8, -3.5), (4., -1.6), (4., 1.6), (2.8, 3.5)]);
                path(&[(5.5, -5.5), (7.2, -2.5), (7.2, 2.5), (5.5, 5.5)]);
            }
        }
        "mic" => {
            pp.rect_filled(
                Rect::from_center_size(x(0., -2.4), v(5. * k, 10. * k)),
                3,
                c,
            );
            path(&[
                (-5., -1.),
                (-5., 2.),
                (-3., 4.7),
                (0., 5.7),
                (3., 4.7),
                (5., 2.),
                (5., -1.),
            ]);
            l(0., 5.5, 0., 7.5);
            l(-3.2, 7.5, 3.2, 7.5);
        }
        "mixer" => {
            for (y, b) in [(-5., 2.), (0., -3.), (5., 3.)] {
                l(-7., y, 7., y);
                pp.circle_filled(x(b, y), 2.1 * k, BG);
                pp.circle_stroke(x(b, y), 2.1 * k, s);
            }
        }
        "gear" => {
            let mut pts = vec![];
            for i in 0..32 {
                let a = i as f32 * std::f32::consts::TAU / 32.;
                let r = if i % 4 == 1 || i % 4 == 2 { 7.1 } else { 5.7 };
                pts.push(x(a.cos() * r, a.sin() * r));
            }
            pts.push(pts[0]);
            pp.add(e::Shape::line(pts, s));
            pp.circle_stroke(m, 2.4 * k, s);
        }
        "help" => {
            pp.circle_stroke(m, 7. * k, s);
            centered(ui, m, "?", 10.5, true, c);
        }
        "drag" => {
            for y in [-3., 0., 3.] {
                l(-6.5, y, 6.5, y);
            }
        }
        "plus" => {
            l(-5., 0., 5., 0.);
            l(0., -5., 0., 5.);
        }
        "close" => {
            l(-4., -4., 4., 4.);
            l(-4., 4., 4., -4.);
        }
        "layers" => {
            path(&[(-6., -2.), (0., -5.5), (6., -2.), (0., 1.5), (-6., -2.)]);
            path(&[(-6., 1.), (0., 4.5), (6., 1.)]);
            path(&[(-6., 4.), (0., 7.), (6., 4.)]);
        }
        "phones" => {
            path(&[
                (-6.5, 4.),
                (-6.5, -1.),
                (-4.8, -5.),
                (-2., -6.5),
                (2., -6.5),
                (4.8, -5.),
                (6.5, -1.),
                (6.5, 4.),
            ]);
            for m in [-5., 5.] {
                pp.rect_filled(Rect::from_center_size(x(m, 4.), v(4. * k, 6. * k)), 2, c);
            }
        }
        "playing" => {
            for (x1, y) in [(-4., 2.), (0., 5.), (4., 3.)] {
                l(x1, -y, x1, y);
            }
        }
        "pause" => {
            for x1 in [-2., 2.] {
                pp.rect_filled(Rect::from_center_size(x(x1, 0.), v(2.4 * k, 8. * k)), 1, c);
            }
        }
        "chevrons" => {
            path(&[(-4., -2.), (0., -5.), (4., -2.)]);
            path(&[(-4., 2.), (0., 5.), (4., 2.)]);
        }
        "right" => {
            path(&[(-2.5, -4.), (1.5, 0.), (-2.5, 4.)]);
        }
        "down" => {
            path(&[(-4., -2.), (0., 2.), (4., -2.)]);
        }
        "hidden" => {
            path(&[
                (-7., 0.),
                (-4., -3.5),
                (0., -4.5),
                (4., -3.5),
                (7., 0.),
                (4., 3.5),
                (0., 4.5),
                (-4., 3.5),
                (-7., 0.),
            ]);
            pp.circle_stroke(m, 2.1 * k, s);
            l(-6., -6., 6., 6.);
        }
        "refresh" => {
            let pts = (0..23)
                .map(|i| {
                    let a = (-40. + i as f32 * 14.) * std::f32::consts::PI / 180.;
                    x(5.5 * a.cos(), 5.5 * a.sin())
                })
                .collect();
            pp.add(e::Shape::line(pts, s));
            path(&[(0., -7.), (3.6, -5.8), (2., -2.4)]);
        }
        _ => {}
    }
}
fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}
fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let mut shot = None;
    let mut tab = Tab::Input;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--screenshot") => {
                let Some(file) = args.next() else {
                    eprintln!("После --screenshot укажите имя PNG");
                    std::process::exit(2);
                };
                shot = Some(PathBuf::from(file));
            }
            Some("--tab") => {
                tab = match args.next().as_deref().and_then(|x| x.to_str()) {
                    Some("output") => Tab::Output,
                    Some("mixer") => Tab::Mixer,
                    _ => Tab::Input,
                };
            }
            Some("--inspect-audio") => {
                let devices = audio::devices();
                let rows = audio::processes();
                println!("Входы: {}; выходы: {}; приложений со звуком или звуковым клиентом: {}; микшер доступен: {}",devices.iter().filter(|d|d.input).count(),devices.iter().filter(|d|d.output).count(),rows.len(),audio::supported());
                if devices.is_empty() {
                    std::process::exit(1);
                }
                return Ok(());
            }
            _ => {
                eprintln!("Неизвестный параметр: {}", arg.to_string_lossy());
                std::process::exit(2);
            }
        }
    }
    let capture = shot.is_some();
    let viewport = e::ViewportBuilder::default()
        .with_inner_size([W, H])
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_has_shadow(false)
        .with_active(!capture);
    #[cfg(target_os = "windows")]
    let viewport = if capture {
        viewport.with_window_level(e::WindowLevel::AlwaysOnBottom)
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        persist_window: false,
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(move |builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_activate_ignoring_other_apps(!capture);
        })),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(Panel::new(&cc.egui_ctx, shot, tab)))),
    )
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    fn panel() -> Panel {
        Panel::new(
            &e::Context::default(),
            Some("unused.png".into()),
            Tab::Input,
        )
    }

    #[test]
    fn failed_group_edit_keeps_the_working_configuration() {
        let mut panel = panel();
        let device = Device {
            uid: "invalid-group-uid".into(),
            ..Default::default()
        };
        let original = Group {
            name: "Existing group".into(),
            members: vec!["one".into()],
        };
        panel.prefs.output.save_group(device.uid.clone(), original);

        assert_ne!(
            panel.edit_group(false, &device, "New name".into(), vec!["two".into()]),
            0
        );
        assert_eq!(
            panel.prefs.output.groups[&device.uid].name,
            "Existing group"
        );
        assert_eq!(panel.prefs.output.groups[&device.uid].members, ["one"]);
    }

    #[test]
    fn failed_save_keeps_pending_settings_until_a_successful_retry() -> std::io::Result<()> {
        let mut panel = panel();
        let path = std::env::temp_dir().join(format!(
            "audio-priority-save-test-{}.json",
            std::process::id()
        ));
        std::fs::create_dir(&path)?;
        panel.prefs_path = Some(path.clone());
        panel.prefs.output.auto = true;
        panel.change();
        assert!(!panel.save_preferences());
        assert!(panel.save_at.is_some());

        std::fs::remove_dir(&path)?;
        assert!(panel.save_preferences());
        assert!(panel.save_at.is_none());
        assert!(Prefs::load(&path)?.output.auto);
        std::fs::remove_file(path)
    }
}
