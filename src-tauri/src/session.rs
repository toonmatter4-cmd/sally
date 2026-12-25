//! Single-owner supervised USB mirroring session with reconnect backoff (1, 2, 4, 5, 5... s).
//! Guarantees at most one active reconnect/mirroring loop at any time via a generation counter.

use crate::adb::{
    parse_adb_devices, run_adb, validate_scrcpy_folder, DeviceSelection, ScrcpyFolderInfo,
    PINNED_SCRCPY_VERSION,
};
use crate::control::{encode_scroll_event, encode_touch_event, SCROLL_BLOCKED_MSG};
use crate::settings_store::{compute_max_size, QualitySettings};
use crate::status::{msg, ConnectionState, StatusSnapshot};
use crate::video::{
    encode_frame_msg, encode_session_msg, parse_header, read_exact_stoppable, read_stream_preamble,
    StreamHeader,
};
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SERVER_REMOTE: &str = "/data/local/tmp/scrcpy-server.jar";
const LOCAL_PORT: u16 = 27183;

/// Exact reconnect backoff schedule from spec section 8: 1, 2, 4, then every 5 seconds.
pub fn backoff_secs(attempt: u32) -> u64 {
    match attempt {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => 5,
    }
}

fn now_epoch_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Computes the next reconnect attempt counter.
/// Resets to `0` once an attempt went live so a later drop starts back at 1 s backoff.
pub fn next_attempt(current: u32, went_live: bool) -> u32 {
    if went_live {
        0
    } else {
        current.saturating_add(1)
    }
}

/// Checks whether the wall clock jumped ahead of the monotonic clock (laptop sleep/wake).
pub fn detect_sleep_wake(
    prev_wall_ms: u64,
    prev_mono_ms: u64,
    now_wall_ms: u64,
    now_mono_ms: u64,
) -> bool {
    let wall_delta = now_wall_ms.saturating_sub(prev_wall_ms);
    let mono_delta = now_mono_ms.saturating_sub(prev_mono_ms);
    wall_delta > mono_delta.saturating_add(5_000)
}

/// Owns the single active mirroring loop. Safe to share via `Arc`.
pub struct SessionManager {
    active_gen: Arc<AtomicU64>,
    stop_flag: Arc<Mutex<Arc<AtomicBool>>>,
    child: Arc<Mutex<Option<Child>>>,
    control_stream: Arc<Mutex<Option<TcpStream>>>,
    video_size: Arc<Mutex<(u32, u32)>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    status: Arc<Mutex<StatusSnapshot>>,
    folder_info: Mutex<Option<ScrcpyFolderInfo>>,
    preferred_serial: Mutex<Option<String>>,
    quality: Arc<Mutex<QualitySettings>>,
    app: Mutex<Option<AppHandle>>,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self {
            active_gen: Arc::new(AtomicU64::new(0)),
            stop_flag: Arc::new(Mutex::new(Arc::new(AtomicBool::new(true)))),
            child: Arc::new(Mutex::new(None)),
            control_stream: Arc::new(Mutex::new(None)),
            video_size: Arc::new(Mutex::new((720, 1600))),
            worker: Mutex::new(None),
            status: Arc::new(Mutex::new(StatusSnapshot::default())),
            folder_info: Mutex::new(None),
            preferred_serial: Mutex::new(None),
            quality: Arc::new(Mutex::new(QualitySettings::default())),
            app: Mutex::new(None),
        }
    }
}

impl SessionManager {
    pub fn attach_app(&self, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
    }

    pub fn current_status(&self) -> StatusSnapshot {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn active_generation(&self) -> u64 {
        self.active_gen.load(Ordering::SeqCst)
    }

    /// Validates and stores the user-chosen scrcpy folder.
    pub fn set_scrcpy_folder(&self, folder: &Path) -> Result<ScrcpyFolderInfo, String> {
        let info = validate_scrcpy_folder(folder)?;
        {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            s.adb_path = info.adb_path.clone();
            s.adb_version = info.adb_version.clone();
            s.state = ConnectionState::Idle;
            s.message = "Ready".to_string();
        }
        *self.folder_info.lock().unwrap_or_else(|e| e.into_inner()) = Some(info.clone());
        self.emit_status();
        tracing::info!(
            action = "folder_set",
            version = PINNED_SCRCPY_VERSION,
            "scrcpy folder validated"
        );
        Ok(info)
    }

    pub fn folder_info(&self) -> Option<ScrcpyFolderInfo> {
        self.folder_info
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_preferred_serial(&self, serial: Option<String>) {
        crate::log::set_active_serial(serial.as_deref());
        *self
            .preferred_serial
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = serial;
    }

    pub fn set_quality(&self, q: QualitySettings) {
        let mut clean = q;
        clean.sanitize();
        *self.quality.lock().unwrap_or_else(|e| e.into_inner()) = clean;
    }

    pub fn report_decoder_unsupported(&self) {
        {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            s.state = ConnectionState::Disconnected;
            s.message = msg::DECODER_NOT_SUPPORTED.to_string();
        }
        self.emit_status();
    }

    fn emit_status(&self) {
        let snap = self.current_status();
        if let Some(app) = self.app.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = app.emit("status", snap);
        }
    }

    fn update_status<F: FnOnce(&mut StatusSnapshot)>(&self, app: &AppHandle, f: F) {
        let snap = {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut s);
            s.clone()
        };
        let _ = app.emit("status", snap);
    }

    /// Stops any existing loop cleanly and starts a single new supervised loop.
    pub fn start(
        self: &Arc<Self>,
        app: AppHandle,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<(), String> {
        let info = match self.folder_info() {
            Some(i) => i,
            None => {
                self.update_status(&app, |s| {
                    s.state = ConnectionState::Disconnected;
                    s.message = msg::ADB_FOLDER_NOT_SET.to_string();
                });
                return Err(msg::ADB_FOLDER_NOT_SET.to_string());
            }
        };

        // Bump generation and stop any previous worker so two loops can never run at once.
        let my_gen = self.active_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let prev_stop = {
            let mut slot = self.stop_flag.lock().unwrap_or_else(|e| e.into_inner());
            let old = Arc::clone(&slot);
            let next = Arc::new(AtomicBool::new(false));
            *slot = Arc::clone(&next);
            old.store(true, Ordering::SeqCst);
            let _ = next;
            old
        };
        let _ = prev_stop;
        cleanup_process(&self.child, Path::new(&info.adb_path));
        if let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }

        let my_stop = Arc::clone(&self.stop_flag.lock().unwrap_or_else(|e| e.into_inner()));
        let this = Arc::clone(self);

        let handle = thread::Builder::new()
            .name(format!("sally-session-{my_gen}"))
            .spawn(move || {
                this.run_loop(my_gen, &app, &info, &channel, &my_stop);
            })
            .map_err(|e| format!("failed to spawn session thread: {e}"))?;

        *self.worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        Ok(())
    }

    /// Sends a scroll event centered on the phone screen. Never stops or disconnects mirroring.
    pub fn send_scroll(&self, h_scroll: f32, v_scroll: f32) -> Result<(), String> {
        let (w, h) = *self.video_size.lock().unwrap_or_else(|e| e.into_inner());
        let sw = w.clamp(1, u16::MAX as u32) as u16;
        let sh = h.clamp(1, u16::MAX as u32) as u16;
        let bytes = encode_scroll_event(sw, sh, h_scroll, v_scroll);
        let mut guard = self
            .control_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(stream) = guard.as_mut() else {
            return Err(SCROLL_BLOCKED_MSG.to_string());
        };
        if let Err(e) = stream.write_all(&bytes) {
            tracing::warn!(action = "scroll_failed", error = %e, "scroll write failed");
            return Err(SCROLL_BLOCKED_MSG.to_string());
        }
        Ok(())
    }

    /// Sends a touch event mapped from normalized `[0.0, 1.0]` coordinates to the phone screen.
    pub fn send_touch(&self, action: u8, norm_x: f32, norm_y: f32) -> Result<(), String> {
        let (w, h) = *self.video_size.lock().unwrap_or_else(|e| e.into_inner());
        let sw = w.clamp(1, u16::MAX as u32) as u16;
        let sh = h.clamp(1, u16::MAX as u32) as u16;
        let x = (norm_x.clamp(0.0, 1.0) * f32::from(sw.saturating_sub(1))).round() as i32;
        let y = (norm_y.clamp(0.0, 1.0) * f32::from(sh.saturating_sub(1))).round() as i32;
        let bytes = encode_touch_event(action, x, y, sw, sh);
        let mut guard = self
            .control_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(stream) = guard.as_mut() else {
            return Err(SCROLL_BLOCKED_MSG.to_string());
        };
        if let Err(e) = stream.write_all(&bytes) {
            tracing::warn!(action = "touch_failed", error = %e, "touch write failed");
            return Err(SCROLL_BLOCKED_MSG.to_string());
        }
        Ok(())
    }

    pub fn stop(&self) {
        self.active_gen.fetch_add(1, Ordering::SeqCst);
        {
            let slot = self.stop_flag.lock().unwrap_or_else(|e| e.into_inner());
            slot.store(true, Ordering::SeqCst);
        }
        *self
            .control_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let adb_path = self
            .folder_info()
            .map(|i| PathBuf::from(i.adb_path))
            .unwrap_or_default();
        cleanup_process(&self.child, &adb_path);
        if let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
        {
            let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
            s.state = ConnectionState::Idle;
            s.message = "Stopped".to_string();
            s.attempt = 0;
        }
        self.emit_status();
    }

    /// Triggers a clean restart on laptop sleep/wake by killing the current child process.
    pub fn force_reconnect(&self) {
        let adb_path = self
            .folder_info()
            .map(|i| PathBuf::from(i.adb_path))
            .unwrap_or_default();
        cleanup_process(&self.child, &adb_path);
    }

    fn is_cancelled(&self, my_gen: u64, stop: &AtomicBool) -> bool {
        stop.load(Ordering::SeqCst) || self.active_gen.load(Ordering::SeqCst) != my_gen
    }

    fn run_loop(
        &self,
        my_gen: u64,
        app: &AppHandle,
        info: &ScrcpyFolderInfo,
        channel: &Channel<InvokeResponseBody>,
        stop: &AtomicBool,
    ) {
        let adb_path = Path::new(&info.adb_path);
        let server_path = Path::new(&info.server_path);
        let mut attempt: u32 = 0;

        while !self.is_cancelled(my_gen, stop) {
            let state = if attempt == 0 {
                ConnectionState::Connecting
            } else {
                ConnectionState::Reconnecting
            };
            self.update_status(app, |s| {
                s.state = state;
                s.message = if attempt == 0 {
                    "Connecting…".to_string()
                } else {
                    "Reconnecting…".to_string()
                };
                s.attempt = attempt;
            });

            let mut went_live = false;
            match self.run_one_attempt(
                my_gen,
                app,
                adb_path,
                server_path,
                channel,
                stop,
                &mut went_live,
            ) {
                Ok(()) => {
                    // Clean exit (stopped or channel closed).
                    break;
                }
                Err(SessionError::Stop) => break,
                Err(SessionError::WaitChoice(devices)) => {
                    self.update_status(app, |s| {
                        s.state = ConnectionState::Disconnected;
                        s.message = msg::SEVERAL_PHONES.to_string();
                        s.devices = devices;
                    });
                    // Wait until user selects a device or stops.
                    sleep_stoppable(Duration::from_secs(2), my_gen, &self.active_gen, stop);
                    continue;
                }
                Err(SessionError::Retry(reason)) => {
                    if went_live {
                        attempt = 0;
                    }
                    tracing::warn!(action = "reconnect", attempt, error = %reason, "stream ended; retrying");
                    self.update_status(app, |s| {
                        s.state = ConnectionState::Reconnecting;
                        s.message = reason;
                        s.devices.clear();
                        s.attempt = attempt;
                    });
                }
            }

            cleanup_process(&self.child, adb_path);
            let wait = Duration::from_secs(backoff_secs(attempt));
            attempt = next_attempt(attempt, false);
            sleep_stoppable(wait, my_gen, &self.active_gen, stop);
        }

        cleanup_process(&self.child, adb_path);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_one_attempt(
        &self,
        my_gen: u64,
        app: &AppHandle,
        adb_path: &Path,
        server_path: &Path,
        channel: &Channel<InvokeResponseBody>,
        stop: &AtomicBool,
        went_live: &mut bool,
    ) -> Result<(), SessionError> {
        let raw_devs = run_adb(adb_path, &["devices", "-l"]).map_err(SessionError::Retry)?;
        let pref = self
            .preferred_serial
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let (serial, label) = match parse_adb_devices(&raw_devs, pref.as_deref()) {
            DeviceSelection::Ready { serial, label } => (serial, label),
            DeviceSelection::Unauthorized => {
                return Err(SessionError::Retry(msg::TAP_ALLOW.to_string()));
            }
            DeviceSelection::NoneFound => {
                return Err(SessionError::Retry(msg::NO_PHONE_FOUND.to_string()));
            }
            DeviceSelection::Multiple(list) => {
                return Err(SessionError::WaitChoice(list));
            }
        };

        crate::log::set_active_serial(Some(&serial));
        if self.is_cancelled(my_gen, stop) {
            return Err(SessionError::Stop);
        }

        let server_str = server_path.to_string_lossy().to_string();
        run_adb(
            adb_path,
            &["-s", &serial, "push", &server_str, SERVER_REMOTE],
        )
        .map_err(SessionError::Retry)?;

        let scid = format!("{:08x}", (now_epoch_ms() as u32) & 0x7fff_ffff);
        let port_spec = format!("tcp:{LOCAL_PORT}");
        let socket_spec = format!("localabstract:scrcpy_{scid}");
        run_adb(
            adb_path,
            &["-s", &serial, "forward", &port_spec, &socket_spec],
        )
        .map_err(SessionError::Retry)?;

        let (short_side, max_fps, bitrate) = self
            .quality
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .effective_params();
        let (vw, vh) = *self.video_size.lock().unwrap_or_else(|e| e.into_inner());
        let max_size = compute_max_size(short_side, vw, vh);
        let cmd_str = format!(
            "CLASSPATH={SERVER_REMOTE} app_process / com.genymobile.scrcpy.Server {PINNED_SCRCPY_VERSION} \
             scid={scid} log_level=info video=true audio=false control=true \
             video_codec=h264 max_size={max_size} video_bit_rate={bitrate} max_fps={max_fps} \
             stay_awake=true clipboard_autosync=false tunnel_forward=true"
        );
        let mut cmd = Command::new(adb_path);
        cmd.args(["-s", &serial, "shell", &cmd_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let child = cmd
            .spawn()
            .map_err(|e| SessionError::Retry(format!("could not start server: {e}")))?;
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);

        let mut stream = connect_with_dummy_byte(LOCAL_PORT, my_gen, &self.active_gen, stop)
            .map_err(SessionError::Retry)?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));

        // Second socket on the forward tunnel is the control socket (DesktopConnection.java).
        if let Ok(ctrl) = TcpStream::connect(("127.0.0.1", LOCAL_PORT)) {
            let _ = ctrl.set_nodelay(true);
            let _ = ctrl.set_write_timeout(Some(Duration::from_millis(300)));
            *self
                .control_stream
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(ctrl);
        }

        let device_name = read_stream_preamble(&mut stream, stop).map_err(SessionError::Retry)?;

        let display_name = if device_name.is_empty() {
            label
        } else {
            device_name
        };

        *went_live = true;
        self.update_status(app, |s| {
            s.state = ConnectionState::Live;
            s.message = "Live".to_string();
            s.device_name = display_name;
            s.devices.clear();
            s.attempt = 0;
        });
        tracing::info!(action = "stream_live", "video stream started");

        let mut hdr = [0u8; 12];
        let mut payload = Vec::<u8>::with_capacity(256 * 1024);

        while !self.is_cancelled(my_gen, stop) {
            if !read_exact_stoppable(&mut stream, &mut hdr, stop).map_err(SessionError::Retry)? {
                return Err(SessionError::Stop);
            }
            match parse_header(&hdr).map_err(SessionError::Retry)? {
                StreamHeader::Session { width, height, .. } => {
                    *self.video_size.lock().unwrap_or_else(|e| e.into_inner()) = (width, height);
                    tracing::info!(action = "session_meta", width, height, "video size updated");
                    let msg = encode_session_msg(width, height);
                    if channel.send(InvokeResponseBody::Raw(msg)).is_err() {
                        return Ok(());
                    }
                }
                StreamHeader::Frame {
                    pts_us,
                    config,
                    key_frame,
                    size,
                } => {
                    payload.resize(size as usize, 0);
                    if !read_exact_stoppable(&mut stream, &mut payload, stop)
                        .map_err(SessionError::Retry)?
                    {
                        return Err(SessionError::Stop);
                    }
                    let recv_ms = now_epoch_ms();
                    let msg = encode_frame_msg(config, key_frame, pts_us, recv_ms, &payload);
                    if channel.send(InvokeResponseBody::Raw(msg)).is_err() {
                        return Ok(());
                    }
                }
            }
        }
        Err(SessionError::Stop)
    }
}

enum SessionError {
    Stop,
    WaitChoice(Vec<crate::status::DeviceChoice>),
    Retry(String),
}

fn connect_with_dummy_byte(
    port: u16,
    my_gen: u64,
    active_gen: &AtomicU64,
    stop: &AtomicBool,
) -> Result<TcpStream, String> {
    use std::io::Read;
    for _ in 0..40 {
        if stop.load(Ordering::SeqCst) || active_gen.load(Ordering::SeqCst) != my_gen {
            return Err("stopped".to_string());
        }
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_nodelay(true);
            let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
            let mut dummy = [0u8; 1];
            if s.read_exact(&mut dummy).is_ok() {
                return Ok(s);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Timed out connecting to scrcpy-server".to_string())
}

fn sleep_stoppable(dur: Duration, my_gen: u64, active_gen: &AtomicU64, stop: &AtomicBool) {
    let steps = (dur.as_millis() / 100).max(1);
    for _ in 0..steps {
        if stop.load(Ordering::SeqCst) || active_gen.load(Ordering::SeqCst) != my_gen {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn cleanup_process(child_slot: &Arc<Mutex<Option<Child>>>, adb_path: &Path) {
    if let Some(mut c) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    if adb_path.is_file() {
        let port_spec = format!("tcp:{LOCAL_PORT}");
        let _ = run_adb(adb_path, &["forward", "--remove", &port_spec]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_backoff_matches_spec_schedule() {
        assert_eq!(backoff_secs(0), 1);
        assert_eq!(backoff_secs(1), 2);
        assert_eq!(backoff_secs(2), 4);
        assert_eq!(backoff_secs(3), 5);
        assert_eq!(backoff_secs(4), 5);
        assert_eq!(backoff_secs(99), 5);
    }

    #[test]
    fn reconnect_attempt_resets_after_live() {
        assert_eq!(next_attempt(0, false), 1);
        assert_eq!(next_attempt(1, false), 2);
        assert_eq!(next_attempt(4, false), 5);
        assert_eq!(next_attempt(5, true), 0);
        assert_eq!(backoff_secs(next_attempt(5, true)), 1);
        assert_eq!(next_attempt(u32::MAX, false), u32::MAX);
    }

    #[test]
    fn sleep_wake_detects_wall_clock_jump() {
        assert!(!detect_sleep_wake(1000, 1000, 2000, 2000));
        assert!(detect_sleep_wake(1000, 1000, 20_000, 2000));
    }

    #[test]
    fn generation_bump_prevents_duplicate_loops() {
        let mgr = SessionManager::default();
        assert_eq!(mgr.active_generation(), 0);
        mgr.stop();
        assert_eq!(mgr.active_generation(), 1);
        mgr.stop();
        assert_eq!(mgr.active_generation(), 2);
    }
}
