//! Windows audio endpoints and media sessions stay on one MTA worker.
//! Callbacks enqueue changes only. Never unregister from within a callback.
use crate::prefs::Options;
use std::sync::{
    Arc, Mutex,
    mpsc::{SyncSender, sync_channel},
};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::*,
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::*,
        Media::Audio::{Endpoints::*, *},
        System::{
            Com::{StructuredStorage::*, *},
            WinRT::*,
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::*,
};

pub const CHANGED: u32 = WM_APP + 41;
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Track {
    pub source: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub toggle: bool,
    pub previous: bool,
    pub next: bool,
    pub seek: bool,
    pub position: i64,
    pub length: i64,
}
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub output: String,
    pub level: Option<(u8, bool)>,
    pub inputs: Vec<(String, String)>,
    pub selected: Option<usize>,
    pub mute: Option<bool>,
    pub track: Option<Track>,
    pub media_available: bool,
    pub headphones: Vec<String>,
}
impl Snapshot {
    /// Starting capture or switching inputs establishes a new baseline.
    pub fn mute_change_from(&self, previous: &Self) -> Option<bool> {
        let muted = self.mute?;
        if previous.mute? == muted {
            return None;
        }
        let input = &self.inputs.get(self.selected?)?.0;
        let old_input = &previous.inputs.get(previous.selected?)?.0;
        (input == old_input).then_some(muted)
    }
}
#[derive(Debug, Clone, PartialEq)]
struct Config {
    media: bool,
    volume: bool,
    mic: bool,
    headphones: bool,
    device: String,
}
impl Config {
    fn from(o: &Options) -> Self {
        Self {
            media: o.features.music,
            volume: o.features.indicators && o.volume,
            mic: o.features.microphone,
            device: o.device.clone(),
            headphones: o.features.focus && o.headphones,
        }
    }
}
#[derive(Debug, Clone)]
pub enum Command {
    Devices,
    Changed,
    Media,
    Session,
    Volume(i32),
    Mute(String),
    Toggle,
    Previous,
    Next,
    Seek(i64),
    Stop,
}
type Tx = SyncSender<Command>;
pub struct Worker {
    cfg: Config,
    tx: Tx,
    latest: Arc<Mutex<Option<Snapshot>>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.alive
            .store(false, std::sync::atomic::Ordering::Release);
        self.send(Command::Stop);
    }
}
impl Worker {
    pub fn send(&self, c: Command) {
        let _ = self.tx.try_send(c);
    }
    pub fn read(&self) -> Option<Snapshot> {
        self.latest.lock().ok()?.take()
    }
    pub fn configure(slot: &mut Option<Self>, o: &Options, hwnd: HWND) -> bool {
        let cfg = Config::from(o);
        if slot.as_ref().is_some_and(|w| w.cfg == cfg) {
            return false;
        }
        *slot = None;
        if !(cfg.media || cfg.mic || cfg.volume || cfg.headphones) {
            return true;
        }
        let host = hwnd.0 as usize;
        let (tx, rx) = sync_channel(48);
        let worker = Self {
            cfg: cfg.clone(),
            tx: tx.clone(),
            latest: Arc::default(),
            alive: Arc::new(true.into()),
        };
        let latest = worker.latest.clone();
        let alive = worker.alive.clone();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            struct Runtime;
            impl Drop for Runtime {
                fn drop(&mut self) {
                    unsafe { RoUninitialize() }
                }
            }
            let _rt = Runtime;
            let mut devices = Devices::new(&cfg, &tx).ok();
            let mut media = cfg.media.then(|| Player::new(&tx).ok()).flatten();
            let mut track = media.as_ref().and_then(Player::track);
            while alive.load(std::sync::atomic::Ordering::Acquire) {
                let mut value = devices
                    .as_ref()
                    .map(|a| a.snapshot(&cfg))
                    .unwrap_or_default();
                value.track = track.clone();
                value.media_available = media.is_some();
                if let Ok(mut last) = latest.lock()
                    && last.replace(value).is_none()
                {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(host as _)), CHANGED, WPARAM(0), LPARAM(0));
                    }
                }
                let Ok(first) = rx.recv() else { break };
                let mut rebuild = false;
                let mut session = false;
                let mut refresh = false;
                for c in std::iter::once(first).chain(rx.try_iter().take(47)) {
                    if !alive.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    match c {
                        Command::Stop => return,
                        Command::Devices => rebuild = true,
                        Command::Changed => (),
                        Command::Session => session = true,
                        Command::Media => refresh = true,
                        Command::Mute(id) => {
                            if let Some(d) = &devices {
                                let _ = d.toggle(&cfg, &id);
                            }
                        }
                        Command::Volume(step) => {
                            if let Some(d) = &devices {
                                let _ = d.adjust(step);
                            }
                        }
                        action => {
                            if let Some(m) = &media {
                                let _ = m.act(action);
                            }
                            refresh = true;
                        }
                    }
                }
                if rebuild {
                    devices = Devices::new(&cfg, &tx).ok();
                }
                if session {
                    media = Player::new(&tx).ok();
                }
                if session || refresh {
                    track = media.as_ref().and_then(Player::track);
                }
            }
        });
        *slot = Some(worker);
        true
    }
}

#[implement(
    IMMNotificationClient,
    IAudioEndpointVolumeCallback,
    IAudioSessionNotification,
    IAudioSessionEvents
)]
struct Events(Tx);
impl Events_Impl {
    fn queue(&self, c: Command) -> Result<()> {
        let _ = self.0.try_send(c);
        Ok(())
    }
}
impl IMMNotificationClient_Impl for Events_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.queue(Command::Devices)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.queue(Command::Devices)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.queue(Command::Devices)
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.queue(Command::Devices)
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}
impl IAudioEndpointVolumeCallback_Impl for Events_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        self.queue(Command::Changed)
    }
}
impl IAudioSessionNotification_Impl for Events_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.queue(Command::Devices)
    }
}
impl IAudioSessionEvents_Impl for Events_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        self.queue(Command::Changed)
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        self.queue(Command::Devices)
    }
}
fn owned(ptr: PWSTR) -> String {
    unsafe {
        let text = ptr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(ptr.0.cast()));
        text
    }
}
fn name(d: &IMMDevice) -> Result<String> {
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ)?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let text = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        Ok(owned(text?))
    }
}
struct Input {
    id: String,
    name: String,
    volume: IAudioEndpointVolume,
    manager: IAudioSessionManager2,
    sessions: Vec<IAudioSessionControl>,
}
impl Input {
    fn active(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| unsafe { s.GetState().is_ok_and(|v| v == AudioSessionStateActive) })
    }
}
struct Devices {
    enumerator: IMMDeviceEnumerator,
    events: IMMNotificationClient,
    levels: IAudioEndpointVolumeCallback,
    created: IAudioSessionNotification,
    states: IAudioSessionEvents,
    output: String,
    volume: Option<IAudioEndpointVolume>,
    inputs: Vec<Input>,
    headphones: Vec<String>,
}
impl Devices {
    fn new(cfg: &Config, tx: &Tx) -> Result<Self> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let events: IMMNotificationClient = Events(tx.clone()).into();
            let mut this = Self {
                enumerator,
                levels: events.cast()?,
                created: events.cast()?,
                states: events.cast()?,
                events,
                output: String::new(),
                volume: None,
                inputs: Vec::new(),
                headphones: Vec::new(),
            };
            this.enumerator
                .RegisterEndpointNotificationCallback(&this.events)?;
            if (cfg.media || cfg.volume)
                && let Ok(endpoint) = this
                    .enumerator
                    .GetDefaultAudioEndpoint(eRender, eMultimedia)
            {
                this.output = name(&endpoint).unwrap_or_default();
                this.volume = endpoint
                    .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
                    .ok();
                if let Some(v) = &this.volume {
                    let _ = v.RegisterControlChangeNotify(&this.levels);
                }
            }
            if cfg.headphones
                && let Ok(list) = this
                    .enumerator
                    .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            {
                for i in 0..list.GetCount().unwrap_or(0) {
                    if let Ok(d) = list.Item(i)
                        && let Ok(s) = name(&d)
                        && ["headphone", "headset", "buds", "airpods"]
                            .iter()
                            .any(|w| s.to_lowercase().contains(w))
                    {
                        this.headphones.push(s);
                    }
                }
            }
            if cfg.mic
                && let Ok(list) = this
                    .enumerator
                    .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            {
                for i in 0..list.GetCount().unwrap_or(0) {
                    let Ok(d) = list.Item(i) else { continue };
                    let (Ok(volume), Ok(manager)) = (
                        d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None),
                        d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None),
                    ) else {
                        continue;
                    };
                    let Ok(id) = d.GetId().map(owned) else {
                        continue;
                    };
                    let _ = volume.RegisterControlChangeNotify(&this.levels);
                    let _ = manager.RegisterSessionNotification(&this.created);
                    let mut sessions = Vec::new();
                    if let Ok(all) = manager.GetSessionEnumerator() {
                        for j in 0..all.GetCount().unwrap_or(0) {
                            if let Ok(s) = all.GetSession(j) {
                                let _ = s.RegisterAudioSessionNotification(&this.states);
                                sessions.push(s);
                            }
                        }
                    }
                    this.inputs.push(Input {
                        id,
                        name: name(&d).unwrap_or_else(|_| format!("Input {}", i + 1)),
                        volume,
                        manager,
                        sessions,
                    });
                }
            }
            Ok(this)
        }
    }
    fn selected(&self, cfg: &Config) -> Option<usize> {
        if cfg.device.is_empty() && (self.inputs.len() == 1) {
            Some(0)
        } else {
            self.inputs.iter().position(|d| d.id == cfg.device)
        }
    }
    fn snapshot(&self, cfg: &Config) -> Snapshot {
        unsafe {
            let selected = self.selected(cfg);
            Snapshot {
                output: self.output.clone(),
                level: self.volume.as_ref().and_then(|v| {
                    Some((
                        (v.GetMasterVolumeLevelScalar().ok()? * 100.).round() as u8,
                        v.GetMute().ok()?.as_bool(),
                    ))
                }),
                inputs: self
                    .inputs
                    .iter()
                    .map(|d| (d.id.clone(), d.name.clone()))
                    .collect(),
                selected,
                mute: selected
                    .and_then(|i| self.inputs.get(i))
                    .filter(|d| d.active())
                    .and_then(|d| d.volume.GetMute().ok())
                    .map(|m| m.as_bool()),
                headphones: self.headphones.clone(),
                ..Snapshot::default()
            }
        }
    }
    fn toggle(&self, cfg: &Config, id: &str) -> Result<()> {
        unsafe {
            if let Some(i) = self.selected(cfg)
                && let Some(d) = self.inputs.get(i)
                && d.id == id
                && d.active()
            {
                d.volume
                    .SetMute(!d.volume.GetMute()?.as_bool(), std::ptr::null())?;
            }
            Ok(())
        }
    }
    fn adjust(&self, step: i32) -> Result<()> {
        unsafe {
            if let Some(v) = &self.volume {
                let next = (v.GetMasterVolumeLevelScalar()? + step as f32 / 100.).clamp(0., 1.);
                v.SetMasterVolumeLevelScalar(next, std::ptr::null())?;
            }
            Ok(())
        }
    }
}
impl Drop for Devices {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.events);
            if let Some(v) = &self.volume {
                let _ = v.UnregisterControlChangeNotify(&self.levels);
            }
            for d in &self.inputs {
                let _ = d.volume.UnregisterControlChangeNotify(&self.levels);
                let _ = d.manager.UnregisterSessionNotification(&self.created);
                for s in &d.sessions {
                    let _ = s.UnregisterAudioSessionNotification(&self.states);
                }
            }
        }
    }
}
type Manager = GlobalSystemMediaTransportControlsSessionManager;
type Session = GlobalSystemMediaTransportControlsSession;
type Playback = GlobalSystemMediaTransportControlsSessionPlaybackStatus;
struct Player {
    manager: Manager,
    session: Option<Session>,
    current: i64,
    properties: i64,
    playback: i64,
    timeline: i64,
}
impl Player {
    fn new(tx: &Tx) -> Result<Self> {
        let manager = Manager::RequestAsync()?.join()?;
        let changes = tx.clone();
        let current = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = changes.try_send(Command::Session);
            Ok(())
        }))?;
        let session = manager.GetCurrentSession().ok();
        let mut player = Self {
            manager,
            session,
            current,
            properties: 0,
            playback: 0,
            timeline: 0,
        };
        if let Some(s) = &player.session {
            macro_rules! watch {
                ($method:ident) => {{
                    let tx = tx.clone();
                    s.$method(&TypedEventHandler::new(move |_, _| {
                        let _ = tx.try_send(Command::Media);
                        Ok(())
                    }))
                    .unwrap_or(0)
                }};
            }
            player.properties = watch!(MediaPropertiesChanged);
            player.playback = watch!(PlaybackInfoChanged);
            player.timeline = watch!(TimelinePropertiesChanged);
        }
        Ok(player)
    }
    fn track(&self) -> Option<Track> {
        let s = self.session.as_ref()?;
        let info = s.GetPlaybackInfo().ok()?;
        let status = info.PlaybackStatus().ok()?;
        if !matches!(status, Playback::Playing | Playback::Paused) {
            return None;
        }
        let data = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let controls = info.Controls().ok()?;
        let timeline = s.GetTimelineProperties().ok();
        let length = timeline
            .as_ref()
            .and_then(|t| t.EndTime().ok())
            .map_or(0, |t| t.duration / 10_000_000);
        let position = timeline
            .and_then(|t| t.Position().ok())
            .map_or(0, |t| t.duration / 10_000_000);
        Some(Track {
            source: s
                .SourceAppUserModelId()
                .unwrap_or_default()
                .to_string_lossy(),
            title: data
                .Title()
                .ok()?
                .to_string_lossy()
                .chars()
                .take(128)
                .collect(),
            artist: data
                .Artist()
                .ok()?
                .to_string_lossy()
                .chars()
                .take(128)
                .collect(),
            playing: status == Playback::Playing,
            toggle: controls.IsPlayPauseToggleEnabled().unwrap_or(false),
            previous: controls.IsPreviousEnabled().unwrap_or(false),
            next: controls.IsNextEnabled().unwrap_or(false),
            seek: length > 0 && controls.IsPlaybackPositionEnabled().unwrap_or(false),
            position,
            length,
        })
    }
    fn act(&self, c: Command) -> Result<()> {
        if let Some(s) = &self.session
            && self.manager.GetCurrentSession()? == *s
        {
            let task = match c {
                Command::Toggle => s.TryTogglePlayPauseAsync(),
                Command::Previous => s.TrySkipPreviousAsync(),
                Command::Next => s.TrySkipNextAsync(),
                Command::Seek(seconds) => {
                    s.TryChangePlaybackPositionAsync(seconds.saturating_mul(10_000_000))
                }
                _ => return Ok(()),
            };
            task?.join()?;
        }
        Ok(())
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.manager.RemoveCurrentSessionChanged(self.current);
        if let Some(s) = &self.session {
            let _ = s.RemovePlaybackInfoChanged(self.playback);
            let _ = s.RemoveMediaPropertiesChanged(self.properties);
            let _ = s.RemoveTimelinePropertiesChanged(self.timeline);
        }
    }
}

#[test]
fn only_mute_changes_on_the_same_active_input_notify() {
    let active = Snapshot {
        inputs: vec![("a".into(), "Mic".into())],
        selected: Some(0),
        mute: Some(false),
        ..Default::default()
    };
    let mut muted = active.clone();
    muted.mute = Some(true);
    let idle = Snapshot {
        mute: None,
        ..active.clone()
    };
    assert_eq!(active.mute_change_from(&idle), None);
    assert_eq!(muted.mute_change_from(&idle), None);
    assert_eq!(idle.mute_change_from(&muted), None);
    assert_eq!(active.mute_change_from(&active), None);
    assert_eq!(muted.mute_change_from(&active), Some(true));
    assert_eq!(active.mute_change_from(&muted), Some(false));
    muted.inputs[0].0 = "b".into();
    assert_eq!(muted.mute_change_from(&active), None);
}

#[test]
fn read_only_endpoint_probe() -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    {
        let (tx, _rx) = sync_channel(16);
        let cfg = Config::from(&Options::default());
        let d = Devices::new(&cfg, &tx)?;
        let snapshot = d.snapshot(&cfg);
        println!(
            "readable output = {}, capture endpoint count = {}, media manager = {}",
            snapshot.level.is_some(),
            snapshot.inputs.len(),
            Player::new(&tx).is_ok()
        );
    }
    unsafe {
        RoUninitialize();
    }
    Ok(())
}
