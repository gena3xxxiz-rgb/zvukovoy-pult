use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::ffi::{c_char, CStr, CString};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const DEVICE_MAX: f32 = 1.0;
pub const APP_MAX: f32 = 2.0;
pub const APP_DEFAULT: f32 = 1.0;
const AIRPLAY_PRIORITY: &str = "me.kopiro.soundanchor.output.airplay";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Device {
    pub id: u32,
    pub uid: String,
    pub name: String,
    pub input: bool,
    pub output: bool,
    pub in_level: Option<f32>,
    pub out_level: Option<f32>,
    pub in_mute: Option<bool>,
    pub out_mute: Option<bool>,
    pub transport: u32,
    pub rate: f64,
    pub members: Vec<String>,
}
impl Device {
    pub fn priority_key(&self, input: bool) -> &str {
        if !input && self.transport == u32::from_be_bytes(*b"airp") {
            AIRPLAY_PRIORITY
        } else {
            &self.uid
        }
    }
    pub fn own_group(&self) -> bool {
        self.uid.starts_with("local.craft.audio-priority.multi.")
    }
    pub fn supports(&self, input: bool) -> bool {
        if input {
            self.input
        } else {
            self.output
        }
    }
    pub fn level(&self, input: bool) -> Option<f32> {
        if input {
            self.in_level
        } else {
            self.out_level
        }
    }
    pub fn mute(&self, input: bool) -> Option<bool> {
        if input {
            self.in_mute
        } else {
            self.out_mute
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
pub struct Process {
    pub key: String,
    pub name: String,
    pub playing: bool,
    pub outputs: Vec<u32>,
    #[serde(rename = "processes")]
    pub ids: Vec<u32>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Group {
    pub name: String,
    pub members: Vec<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct List {
    pub keys: Vec<String>,
    pub ignored: Vec<String>,
    pub names: BTreeMap<String, String>,
    pub auto: bool,
    pub groups: BTreeMap<String, Group>,
}
impl List {
    pub fn observe(&mut self, devices: &[Device], input: bool) -> bool {
        let mut changed = false;
        for d in devices.iter().filter(|d| d.supports(input)) {
            let key = d.priority_key(input);
            if key != d.uid {
                if let Some(i) = self.keys.iter().position(|old| *old == d.uid) {
                    if self.keys.iter().any(|old| old == key) {
                        self.keys.remove(i);
                    } else {
                        self.keys[i] = key.to_owned();
                    }
                    if self.ignored.contains(&d.uid) {
                        self.unignore(&d.uid);
                        self.ignore(key);
                    }
                    changed = true;
                }
            }
            if !self.keys.iter().any(|old| old == key) {
                self.keys.push(key.to_owned());
                changed = true;
            }
            if self.names.get(key) != Some(&d.name) {
                self.names.insert(key.to_owned(), d.name.clone());
                changed = true;
            }
        }
        changed
    }
    pub fn manual_selection(&mut self, select: impl FnOnce() -> i32) -> i32 {
        self.auto = false;
        select()
    }
    pub fn save_group(&mut self, uid: String, group: Group) {
        if !self.keys.contains(&uid) {
            self.keys.push(uid.clone());
        }
        self.names.insert(uid.clone(), group.name.clone());
        self.groups.insert(uid, group);
    }
    pub fn forget(&mut self, id: &str) {
        self.keys.retain(|k| k != id);
        self.ignored.retain(|k| k != id);
        self.names.remove(id);
    }
    pub fn top(&mut self, id: &str) {
        self.keys.retain(|k| k != id);
        self.keys.insert(0, id.to_owned());
    }
    pub fn step(&mut self, id: &str, d: i32) {
        let shown: Vec<_> = self
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| !self.ignored.contains(*k))
            .map(|(i, _)| i)
            .collect();
        if let Some(i) = shown.iter().position(|&i| self.keys[i] == id) {
            let j = (i as i32 + d).clamp(0, shown.len() as i32 - 1) as usize;
            self.keys.swap(shown[i], shown[j]);
        }
    }
    pub fn move_to(&mut self, id: &str, dest: &str) {
        if id == dest {
            return;
        }
        if let (Some(a), Some(b)) = (
            self.keys.iter().position(|k| k == id),
            self.keys.iter().position(|k| k == dest),
        ) {
            let key = self.keys.remove(a);
            self.keys.insert(b, key);
        }
    }
    pub fn best(&self, devices: &[Device], input: bool) -> Option<u32> {
        self.keys
            .iter()
            .filter(|k| !self.ignored.contains(k))
            .find_map(|k| {
                devices
                    .iter()
                    .find(|d| d.priority_key(input) == *k && d.supports(input))
                    .map(|d| d.id)
            })
    }
    pub fn ignore(&mut self, id: &str) {
        if !self.ignored.iter().any(|k| k == id) {
            self.ignored.push(id.to_owned());
        }
    }
    pub fn unignore(&mut self, id: &str) {
        self.ignored.retain(|k| k != id);
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Route {
    #[default]
    App,
    System,
    Device(String),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPrefs {
    pub gain: f32,
    pub mute: bool,
    pub route: Route,
}
impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            gain: APP_DEFAULT,
            mute: false,
            route: Route::App,
        }
    }
}
impl AppPrefs {
    pub fn needs_mixer(&self) -> bool {
        self.route != Route::App || self.mute || (self.gain - APP_DEFAULT).abs() > 0.0001
    }

    pub fn decision(&self, process: &Process, devices: &[Device], system: u32) -> Decision {
        match &self.route {
            Route::App if !self.needs_mixer() => Decision::Native,
            Route::App if process.outputs.len() > 1 => Decision::Choose,
            Route::App => process
                .outputs
                .first()
                .copied()
                .filter(|x| *x != 0)
                .or((system != 0).then_some(system))
                .map_or(Decision::Unavailable, Decision::Apply),
            Route::System => {
                if system == 0 {
                    Decision::Unavailable
                } else {
                    Decision::Apply(system)
                }
            }
            Route::Device(u) => devices
                .iter()
                .find(|x| x.uid == *u && x.output)
                .map(|d| Decision::Apply(d.id))
                .unwrap_or(if system == 0 {
                    Decision::Unavailable
                } else {
                    Decision::Fallback(system)
                }),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Native,
    Choose,
    Unavailable,
    Apply(u32),
    Fallback(u32),
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub input: List,
    pub output: List,
    pub apps: BTreeMap<String, AppPrefs>,
    pub visualizer: bool,
}
impl Prefs {
    pub fn list(&self, input: bool) -> &List {
        if input {
            &self.input
        } else {
            &self.output
        }
    }
    pub fn list_mut(&mut self, input: bool) -> &mut List {
        if input {
            &mut self.input
        } else {
            &mut self.output
        }
    }
    pub fn location() -> io::Result<PathBuf> {
        if let Some(path) = std::env::var_os("AUDIO_PRIORITY_PREFS_PATH") {
            return Ok(path.into());
        }
        std::env::home_dir()
            .map(|dir| dir.join("Library/Application Support/Audio Priority/preferences.json"))
            .ok_or_else(|| io::Error::other("Не найдена домашняя папка"))
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        static TEMP_ID: AtomicU64 = AtomicU64::new(0);
        let data = serde_json::to_vec_pretty(self)?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let (temp, mut file) = loop {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let temp = path.with_extension(format!("tmp.{}.{id}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => break (temp, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let result = file.write_all(&data).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use eframe::egui::Context;
    use std::sync::OnceLock;

    static REPAINT_CONTEXT: OnceLock<Context> = OnceLock::new();

    extern "C" fn wake() {
        if let Some(ctx) = REPAINT_CONTEXT.get() {
            ctx.request_repaint();
        }
    }

    extern "C" {
        fn sound_free(p: *mut c_char);
        fn sound_devices() -> *mut c_char;
        fn sound_watch_devices(start: bool, wake: extern "C" fn());
        fn sound_device_generation() -> u32;
        fn sound_default(input: bool) -> u32;
        fn sound_select(id: u32, input: bool) -> i32;
        fn sound_control(id: u32, input: bool, mute: bool, x: f32) -> i32;
        fn sound_group_uid() -> *mut c_char;
        fn sound_multi_configure(
            uid: *const c_char,
            n: *const c_char,
            m: *const c_char,
            input: bool,
            update: bool,
            out: *mut u32,
        ) -> i32;
        fn sound_multi_remove(uid: *const c_char) -> i32;
        fn sound_mix_supported() -> bool;
        fn sound_mix_snapshot() -> *mut c_char;
        fn sound_mix_apply(k: *const c_char, target: u32, gain: f32, mute: bool) -> i32;
        fn sound_mix_reset(k: *const c_char);
        fn sound_meter(on: bool) -> i32;
        fn sound_meter_refresh();
        fn sound_meter_level() -> f32;
        fn sound_meter_status() -> i32;
        fn sound_shutdown();
        fn sound_tray_install() -> bool;
        fn sound_tray_visible() -> bool;
        fn sound_tray_hide();
        fn sound_login(on: bool) -> i32;
        fn sound_login_enabled() -> bool;
        #[cfg(test)]
        fn sound_dsp_test() -> i32;
        #[cfg(test)]
        fn sound_meter_test() -> i32;
        #[cfg(test)]
        fn sound_group_test() -> i32;
    }
    fn decode<T: serde::de::DeserializeOwned + Default>(p: *mut c_char) -> T {
        if p.is_null() {
            return T::default();
        }
        unsafe {
            let r = serde_json::from_slice(CStr::from_ptr(p).to_bytes()).unwrap_or_else(|e| {
                eprintln!("CoreAudio: {e}");
                T::default()
            });
            sound_free(p);
            r
        }
    }
    pub fn devices() -> Vec<Device> {
        decode(unsafe { sound_devices() })
    }
    pub fn watch_devices(ctx: &Context) {
        let _ = REPAINT_CONTEXT.set(ctx.clone());
        unsafe { sound_watch_devices(true, wake) }
    }
    pub fn device_generation() -> u32 {
        unsafe { sound_device_generation() }
    }
    pub fn default(input: bool) -> u32 {
        unsafe { sound_default(input) }
    }
    pub fn select(id: u32, input: bool) -> i32 {
        unsafe { sound_select(id, input) }
    }
    pub fn control(id: u32, input: bool, m: bool, x: f32) -> i32 {
        unsafe { sound_control(id, input, m, x) }
    }
    pub fn group_uid() -> Result<String, i32> {
        unsafe {
            let p = sound_group_uid();
            if p.is_null() {
                return Err(-50);
            }
            let uid = CStr::from_ptr(p).to_string_lossy().into_owned();
            sound_free(p);
            Ok(uid)
        }
    }
    pub fn configure(uid: &str, group: &Group, input: bool, update: bool) -> Result<u32, i32> {
        let uid = CString::new(uid).map_err(|_| -50)?;
        let n = CString::new(group.name.as_str()).map_err(|_| -50)?;
        let m = CString::new(serde_json::to_string(&group.members).unwrap()).unwrap();
        let mut id = 0;
        let r = unsafe {
            sound_multi_configure(uid.as_ptr(), n.as_ptr(), m.as_ptr(), input, update, &mut id)
        };
        if r == 0 {
            Ok(id)
        } else {
            Err(r)
        }
    }
    pub fn remove(uid: &str) -> i32 {
        CString::new(uid).map_or(-50, |uid| unsafe { sound_multi_remove(uid.as_ptr()) })
    }
    pub fn supported() -> bool {
        unsafe { sound_mix_supported() }
    }
    pub fn processes() -> Vec<Process> {
        decode(unsafe { sound_mix_snapshot() })
    }
    pub fn apply(k: &str, id: u32, p: &AppPrefs) -> i32 {
        CString::new(k).map_or(-50, |k| unsafe {
            sound_mix_apply(k.as_ptr(), id, p.gain, p.mute)
        })
    }
    pub fn reset(k: &str) {
        if let Ok(k) = CString::new(k) {
            unsafe { sound_mix_reset(k.as_ptr()) }
        }
    }
    pub fn meter(on: bool) -> i32 {
        unsafe { sound_meter(on) }
    }
    pub fn meter_refresh() {
        unsafe { sound_meter_refresh() }
    }
    pub fn meter_status() -> i32 {
        unsafe { sound_meter_status() }
    }
    pub fn meter_level() -> f32 {
        unsafe { sound_meter_level() }
    }
    pub fn shutdown() {
        unsafe { sound_shutdown() }
    }
    pub fn tray_install() -> bool {
        unsafe { sound_tray_install() }
    }
    pub fn tray_visible() -> bool {
        unsafe { sound_tray_visible() }
    }
    pub fn tray_hide() {
        unsafe { sound_tray_hide() }
    }
    pub fn login(on: bool) -> i32 {
        unsafe { sound_login(on) }
    }
    pub fn login_enabled() -> bool {
        unsafe { sound_login_enabled() }
    }
    #[test]
    fn native_dsp_applies_stereo_limiter_and_mute() {
        assert_eq!(unsafe { sound_dsp_test() }, 0);
    }
    #[test]
    fn native_meter_applies_decibel_curve_and_asymmetric_smoothing() {
        assert_eq!(unsafe { sound_meter_test() }, 0);
    }
    #[test]
    fn native_group_config_matches_scope_and_member_rules() {
        assert_eq!(unsafe { sound_group_test() }, 0);
    }
}
#[cfg(not(target_os = "macos"))]
mod native {
    use super::*;
    pub fn devices() -> Vec<Device> {
        vec![]
    }
    pub fn watch_devices(_: &eframe::egui::Context) {}
    pub fn device_generation() -> u32 {
        0
    }
    pub fn default(_: bool) -> u32 {
        0
    }
    pub fn select(_: u32, _: bool) -> i32 {
        -1
    }
    pub fn control(_: u32, _: bool, _: bool, _: f32) -> i32 {
        -1
    }
    pub fn group_uid() -> Result<String, i32> {
        Err(-1)
    }
    pub fn configure(_: &str, _: &Group, _: bool, _: bool) -> Result<u32, i32> {
        Err(-1)
    }
    pub fn remove(_: &str) -> i32 {
        -1
    }
    pub fn supported() -> bool {
        false
    }
    pub fn processes() -> Vec<Process> {
        vec![]
    }
    pub fn apply(_: &str, _: u32, _: &AppPrefs) -> i32 {
        -1
    }
    pub fn reset(_: &str) {}
    pub fn meter(_: bool) -> i32 {
        -1
    }
    pub fn meter_refresh() {}
    pub fn meter_status() -> i32 {
        -1
    }
    pub fn meter_level() -> f32 {
        0.
    }
    pub fn shutdown() {}
    pub fn tray_install() -> bool {
        true
    }
    pub fn tray_visible() -> bool {
        true
    }
    pub fn tray_hide() {}
    pub fn login(_: bool) -> i32 {
        -2
    }
    pub fn login_enabled() -> bool {
        false
    }
}
pub use native::*;

#[cfg(test)]
mod tests {
    use super::*;
    fn unit(id: u32, k: &str) -> Device {
        Device {
            id,
            uid: k.into(),
            name: k.into(),
            input: true,
            output: true,
            ..Default::default()
        }
    }
    fn row(out: &[u32]) -> Process {
        Process {
            key: "player".into(),
            name: "Player".into(),
            playing: true,
            outputs: out.to_vec(),
            ids: vec![1],
        }
    }
    #[test]
    fn enumeration_order_then_remember_offline_and_ignore() {
        let speaker = unit(4, "speaker");
        let phones = unit(7, "phones");
        let d = [speaker.clone(), phones.clone()];
        let mut l = List::default();
        l.observe(&d, false);
        assert_eq!(l.best(&d, false), Some(4));
        l.move_to("phones", "speaker");
        l.observe(&d, false);
        assert_eq!(l.best(&d, false), Some(7));
        assert_eq!(l.best(std::slice::from_ref(&speaker), false), Some(4));
        l.ignore("phones");
        assert_eq!(l.best(&d, false), Some(4));
        l.unignore("phones");
        assert_eq!(l.best(&d, false), Some(7));
        l.move_to("speaker", "phones");
        assert_eq!(l.best(&d, false), Some(4));
        l.step("phones", -1);
        assert_eq!(l.best(&d, false), Some(7));
    }
    #[test]
    fn manual_selection_disables_only_its_direction_even_on_failure() {
        let mut p = Prefs::default();
        p.input.auto = true;
        p.output.auto = true;
        p.output.keys = vec!["first".into(), "second".into()];
        assert_eq!(p.output.manual_selection(|| -50), -50);
        assert!(p.input.auto);
        assert!(!p.output.auto);
        assert_eq!(p.output.keys, ["first", "second"]);
    }
    #[test]
    fn airplay_priority_survives_an_output_uid_change() {
        let mut radio = unit(3, "living-room-1");
        radio.transport = u32::from_be_bytes(*b"airp");
        let mut list = List::default();
        list.observe(std::slice::from_ref(&radio), false);
        assert_eq!(list.keys, [AIRPLAY_PRIORITY]);
        assert_eq!(list.best(std::slice::from_ref(&radio), false), Some(3));
        radio.uid = "living-room-2".into();
        radio.id = 7;
        list.observe(std::slice::from_ref(&radio), false);
        assert_eq!(list.keys, [AIRPLAY_PRIORITY]);
        assert_eq!(list.best(std::slice::from_ref(&radio), false), Some(7));
    }
    #[test]
    fn empty_group_is_saved_but_not_eligible_until_it_exists() {
        let mut p = Prefs::default();
        p.output.save_group(
            "group".into(),
            Group {
                name: "Pair".into(),
                members: vec![],
            },
        );
        let q: Prefs = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(q.input.groups.is_empty());
        assert!(q.output.groups["group"].members.is_empty());
        assert_eq!(q.output.best(&[], false), None);
        let old: List = serde_json::from_str(r#"{"keys":["uid"],"auto":true}"#).unwrap();
        assert!(old.auto && old.groups.is_empty());
    }
    #[test]
    fn mixer_passes_through_until_changed() {
        let mut p = AppPrefs::default();
        assert_eq!(p.decision(&row(&[7]), &[], 4), Decision::Native);
        p.gain = 2.;
        assert_eq!(p.decision(&row(&[7]), &[], 4), Decision::Apply(7));
        assert_eq!(p.decision(&row(&[7, 4]), &[], 4), Decision::Choose);
        assert_eq!(p.decision(&row(&[]), &[], 0), Decision::Unavailable);
    }
    #[test]
    fn route_falls_back_and_restores() {
        let p = AppPrefs {
            route: Route::Device("phones".into()),
            ..Default::default()
        };
        assert_eq!(p.decision(&row(&[4]), &[], 4), Decision::Fallback(4));
        assert_eq!(
            p.decision(&row(&[4]), &[unit(7, "phones")], 4),
            Decision::Apply(7)
        );
    }
    #[test]
    fn app_preferences_keep_route_gain_and_mute() {
        let mut p = Prefs::default();
        p.apps.insert(
            "player".into(),
            AppPrefs {
                route: Route::Device("phones".into()),
                gain: 1.75,
                mute: true,
            },
        );
        let q: Prefs = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        let v = &q.apps["player"];
        assert_eq!(v.gain, 1.75);
        assert!(v.mute);
        assert_eq!(v.route, Route::Device("phones".into()));
    }
}
