use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::error::RuntimeError;
use crate::session::Session;
use crate::types::{
    AudioLevel, CapabilitiesSnapshot, GameWindow, PreviewFrame, RecordingInfo, RuntimeConfig,
    SourceInspector, SourceTransform, StreamSettings, StudioHealth, StudioSnapshot,
    VideoEncoderChoice,
};

enum WorkerMsg {
    Job(Box<dyn FnOnce(&mut Session) + Send>),
    Shutdown,
}

/// Handle to the thread that owns libobs. Command handlers call this and never touch libobs.
pub struct ObsRuntime {
    tx: Option<Sender<WorkerMsg>>,
    join: Option<JoinHandle<()>>,
    poisoned: Arc<AtomicBool>,
    frame: Arc<Mutex<PreviewFrame>>,
}

impl ObsRuntime {
    pub fn start(config: RuntimeConfig) -> Result<Self, RuntimeError> {
        crate::platform::prepare_runtime_environment();
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let poisoned = Arc::new(AtomicBool::new(false));
        let worker_poison = Arc::clone(&poisoned);
        let frame = Arc::new(Mutex::new(PreviewFrame::hidden()));
        let worker_frame = Arc::clone(&frame);
        let join = thread::Builder::new()
            .name("obs-runtime".into())
            .spawn(move || worker(config, rx, ready_tx, worker_poison, worker_frame))
            .map_err(|err| {
                RuntimeError::message(format!("Couldn't start the streaming engine thread: {err}"))
            })?;

        match ready_rx.recv_timeout(Duration::from_secs(90)) {
            Ok(Ok(())) => Ok(Self {
                tx: Some(tx),
                join: Some(join),
                poisoned,
                frame,
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = tx.send(WorkerMsg::Shutdown);
                let _ = join.join();
                Err(RuntimeError::Timeout)
            }
        }
    }

    pub fn capabilities(&self) -> Result<CapabilitiesSnapshot, RuntimeError> {
        self.call(Duration::from_secs(30), |session| session.capabilities())
    }

    pub fn game_windows(&self) -> Result<Vec<GameWindow>, RuntimeError> {
        self.call(Duration::from_secs(15), |session| session.game_windows())
    }

    pub fn record_display(
        &self,
        path: &Path,
        seconds: u64,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let info = self.start_display_recording(path, encoder)?;
        thread::sleep(Duration::from_secs(seconds));
        self.stop_recording()?;
        Ok(info)
    }

    pub fn record_browser(
        &self,
        url: &str,
        path: &Path,
        seconds: u64,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let url = url.to_string();
        let path = path.to_path_buf();
        let info = self.call(Duration::from_secs(60), move |session| {
            session.start_browser_recording(&url, &path, encoder)
        })?;
        thread::sleep(Duration::from_secs(seconds));
        self.stop_recording()?;
        Ok(info)
    }

    pub fn record_game(
        &self,
        query: &str,
        path: &Path,
        seconds: u64,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let query = query.to_string();
        let path = path.to_path_buf();
        let info = self.call(Duration::from_secs(30), move |session| {
            session.start_game_recording(&query, &path, encoder)
        })?;
        thread::sleep(Duration::from_secs(seconds));
        self.stop_recording()?;
        Ok(info)
    }

    pub fn start_display_recording(
        &self,
        path: &Path,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let path = path.to_path_buf();
        self.call(Duration::from_secs(30), move |session| {
            session.start_display_recording(&path, encoder)
        })
    }

    pub fn stop_recording(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(30), |session| session.stop_recording())
    }

    pub fn start_display_stream(&self, settings: StreamSettings<'_>) -> Result<(), RuntimeError> {
        let server = settings.server.to_string();
        let key = settings.key.to_string();
        let video_bitrate_kbps = settings.video_bitrate_kbps;
        let prefer_hardware = settings.prefer_hardware;
        self.call(Duration::from_secs(30), move |session| {
            session.start_stream(StreamSettings {
                server: &server,
                key: &key,
                video_bitrate_kbps,
                prefer_hardware,
            })
        })
    }

    pub fn studio_snapshot(&self) -> Result<StudioSnapshot, RuntimeError> {
        self.call(Duration::from_secs(30), |session| session.studio_snapshot())
    }

    pub fn set_source_visible(&self, name: &str, visible: bool) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_source_visible(&name, visible)
        })
    }

    pub fn create_scene(&self, name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.create_scene(&name)
        })
    }

    pub fn switch_scene(&self, name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.switch_scene(&name)
        })
    }

    pub fn set_studio_mode(&self, enabled: bool) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(15), move |session| {
            session.set_studio_mode(enabled)
        })
    }

    pub fn cut_to_program(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(15), |session| session.cut_to_program())
    }

    pub fn set_source_locked(&self, name: &str, locked: bool) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_source_locked(&name, locked)
        })
    }

    pub fn test_overlay(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(30), |session| session.test_overlay())
    }

    pub fn delete_scene(&self, name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.delete_scene(&name)
        })
    }

    pub fn duplicate_scene(&self, name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(30), move |session| {
            session.duplicate_scene(&name)
        })
    }

    pub fn add_source(&self, kind: &str, name: &str, detail: &str) -> Result<(), RuntimeError> {
        let kind = kind.to_string();
        let name = name.to_string();
        let detail = detail.to_string();
        self.call(Duration::from_secs(30), move |session| {
            session.add_source(&kind, &name, &detail)
        })
    }

    pub fn remove_source(&self, name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.remove_source(&name)
        })
    }

    pub fn capture_windows(&self) -> Result<Vec<String>, RuntimeError> {
        self.call(Duration::from_secs(15), |session| session.capture_windows())
    }

    pub fn game_window_titles(&self) -> Result<Vec<String>, RuntimeError> {
        self.call(Duration::from_secs(15), |session| {
            session.game_window_titles()
        })
    }

    pub fn set_audio_muted(&self, name: &str, muted: bool) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_audio_muted(&name, muted)
        })
    }

    pub fn move_source(&self, name: &str, direction: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let direction = direction.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.move_source(&name, &direction)
        })
    }

    pub fn place_source(&self, name: &str, placement: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let placement = placement.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.place_source(&name, &placement)
        })
    }

    pub fn apply_template(&self, template: &str) -> Result<(), RuntimeError> {
        let template = template.to_string();
        self.call(Duration::from_secs(30), move |session| {
            session.apply_template(&template)
        })
    }

    pub fn set_audio_monitor(&self, name: &str, mode: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let mode = mode.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_audio_monitor(&name, &mode)
        })
    }

    pub fn set_audio_sync(&self, name: &str, sync_ms: i32) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_audio_sync(&name, sync_ms)
        })
    }

    pub fn studio_health(&self) -> Result<StudioHealth, RuntimeError> {
        self.call(
            Duration::from_secs(2),
            |session| Ok(session.studio_health()),
        )
    }

    pub fn set_audio_volume(&self, name: &str, volume: f32) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_audio_volume(&name, volume)
        })
    }

    pub fn start_studio_recording(&self) -> Result<RecordingInfo, RuntimeError> {
        self.call(Duration::from_secs(30), |session| {
            session.start_studio_recording()
        })
    }

    pub fn stop_stream(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(30), |session| session.stop_stream())
    }

    /// Shows a browser-source alert box on the preview and on any recording or stream of that scene.
    pub fn set_overlay_url(&self, url: &str) -> Result<(), RuntimeError> {
        let url = url.to_string();
        self.call(Duration::from_secs(30), move |session| {
            session.set_overlay_url(&url)
        })
    }

    /// `hwnd` is the native preview popup. `width` and `height` are physical pixels.
    pub fn update_preview(
        &self,
        hwnd: isize,
        width: u32,
        height: u32,
        visible: bool,
    ) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(30), move |session| {
            session.update_preview(hwnd, width, height, visible)
        })
    }

    pub fn source_inspector(&self, name: &str) -> Result<SourceInspector, RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.source_inspector(&name)
        })
    }

    pub fn set_source_field(
        &self,
        name: &str,
        field: &str,
        value: &str,
    ) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let field = field.to_string();
        let value = value.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_source_field(&name, &field, &value)
        })
    }

    /// The rectangle drawn over the preview. Safe to read from the UI thread.
    pub fn preview_frame(&self) -> Arc<Mutex<PreviewFrame>> {
        Arc::clone(&self.frame)
    }

    pub fn selection(&self) -> (u64, String, bool) {
        let frame = self.frame.lock().unwrap_or_else(|err| err.into_inner());
        (frame.token, frame.name.clone(), frame.settled)
    }

    pub fn focus_source(&self, name: &str) -> Result<u64, RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            Ok(session.focus_source(&name))
        })
    }

    /// Fire-and-forget pointer events from the preview window. `phase` is 0, 1, or 2.
    /// `x` and `y` are fractions of the preview, from 0 to 1.
    /// `view_w` and `view_h` are the preview size in physical pixels.
    pub fn pointer_bridge(&self) -> Box<dyn Fn(f32, f32, u8, f32, f32) + Send + Sync> {
        let tx = self.tx.clone();
        Box::new(move |x, y, phase, view_w, view_h| {
            let Some(tx) = &tx else {
                return;
            };
            let _ = tx.send(WorkerMsg::Job(Box::new(move |session| {
                let canvas_x = x.clamp(0.0, 1.0) * session.canvas_width() as f32;
                let canvas_y = y.clamp(0.0, 1.0) * session.canvas_height() as f32;
                session.pointer(canvas_x, canvas_y, phase, view_w, view_h);
            })));
        })
    }

    pub fn set_source_transform(
        &self,
        name: &str,
        transform: SourceTransform,
    ) -> Result<(), RuntimeError> {
        let name = name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_source_transform(&name, transform)
        })
    }

    pub fn add_source_filter(&self, name: &str, filter_id: &str) -> Result<String, RuntimeError> {
        let name = name.to_string();
        let filter_id = filter_id.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.add_source_filter(&name, &filter_id)
        })
    }

    pub fn remove_source_filter(&self, name: &str, filter_name: &str) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let filter_name = filter_name.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.remove_source_filter(&name, &filter_name)
        })
    }

    pub fn set_filter_field(
        &self,
        name: &str,
        filter_name: &str,
        field: &str,
        value: &str,
    ) -> Result<(), RuntimeError> {
        let name = name.to_string();
        let filter_name = filter_name.to_string();
        let field = field.to_string();
        let value = value.to_string();
        self.call(Duration::from_secs(15), move |session| {
            session.set_filter_field(&name, &filter_name, &field, &value)
        })
    }

    pub fn audio_levels(&self) -> Result<Vec<AudioLevel>, RuntimeError> {
        self.call(Duration::from_secs(2), |session| session.audio_levels())
    }

    pub fn undo(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(15), |session| session.undo())
    }

    pub fn redo(&self) -> Result<(), RuntimeError> {
        self.call(Duration::from_secs(15), |session| session.redo())
    }

    pub fn shutdown(&mut self) -> Result<(), RuntimeError> {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerMsg::Shutdown);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        Ok(())
    }

    fn call<T: Send + 'static>(
        &self,
        timeout: Duration,
        job: impl FnOnce(&mut Session) -> Result<T, RuntimeError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        if self.poisoned.load(Ordering::SeqCst) {
            return Err(RuntimeError::message(
                "The streaming engine crashed. Restart RustLabs.",
            ));
        }
        let Some(tx) = &self.tx else {
            return Err(RuntimeError::Stopped);
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        let poisoned = Arc::clone(&self.poisoned);
        let wrapped = Box::new(move |session: &mut Session| {
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| job(session)));
            let mapped = match result {
                Ok(value) => value,
                Err(_) => {
                    poisoned.store(true, Ordering::SeqCst);
                    Err(RuntimeError::message(
                        "The streaming engine crashed while handling that request.",
                    ))
                }
            };
            let _ = reply_tx.send(mapped);
        });
        tx.send(WorkerMsg::Job(wrapped))
            .map_err(|_| RuntimeError::Stopped)?;
        match reply_rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RuntimeError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RuntimeError::Stopped),
        }
    }
}

/// Window titles for capture pickers.
///
/// This does not touch the streaming engine thread. Call it off the UI thread:
/// the lookup sends messages to windows the UI owns, and waiting for it there
/// freezes the studio.
pub fn capture_titles(game: bool) -> Result<Vec<String>, RuntimeError> {
    crate::session::capture_titles(game)
}

impl Drop for ObsRuntime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn worker(
    config: RuntimeConfig,
    rx: Receiver<WorkerMsg>,
    ready_tx: Sender<Result<(), RuntimeError>>,
    poisoned: Arc<AtomicBool>,
    frame: Arc<Mutex<PreviewFrame>>,
) {
    let mut session = match Session::start(&config, frame) {
        Ok(session) => session,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };
    if ready_tx.send(Ok(())).is_err() {
        return;
    }
    while let Ok(message) = rx.recv() {
        match message {
            WorkerMsg::Shutdown => break,
            WorkerMsg::Job(job) => {
                job(&mut session);
                if poisoned.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
}
