use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use libobs_simple::output::simple::ManagedSimpleOutput;
use libobs_simple::output::simple::{
    HardwareCodec, HardwarePreset, ObsContextSimpleExt, OutputFormat, X264Preset,
};
use libobs_simple::output::streaming::ObsContextStreamingExt;
use libobs_wrapper::capabilities::{ListFormat, ListValue, NumberControl, PropertyKind, TextType};
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::{AudioSyncOffset, LinearVolume};
use libobs_wrapper::data::object::ObsObjectTrait;
use libobs_wrapper::data::output::{ObsOutputRef, ObsOutputStatisticsExt, ObsOutputTrait};
use libobs_wrapper::data::video::ObsVideoInfoBuilder;
use libobs_wrapper::data::ObsData;
use libobs_wrapper::data::ObsDataGetters;
use libobs_wrapper::data::ObsDataSetters;
use libobs_wrapper::display::{
    ObsDisplayCreationData, ObsDisplayRef, ObsWindowHandle, PreviewScaleMode, PreviewTarget,
    ShowHideTrait, WindowPositionTrait,
};
use libobs_wrapper::enums::{ObsBoundsType, ObsOrderMovement};
use libobs_wrapper::graphics::Vec2;
use libobs_wrapper::scenes::{
    ObsSceneItemCrop, ObsSceneItemRef, ObsSceneRef, ObsTransformInfoBuilder,
    SceneItemExtSceneTrait, SceneItemTrait,
};
use libobs_wrapper::settings::{FontSetting, PropertyState, PropertyValue};
use libobs_wrapper::signals::SignalReceiver;
use libobs_wrapper::sources::{
    AudioMonitoringType, ObsFaderScale, ObsPeakMeterType, ObsSourceAudioExt, ObsSourceRef,
    ObsSourceTrait, ObsVolumeMeter, VolumeMeterFrame,
};
#[cfg(target_os = "linux")]
use libobs_wrapper::utils::StartupPaths;
use libobs_wrapper::utils::{ObsPath, StartupInfo};

use crate::error::{engine, humanize, RuntimeError};
use crate::logger::TracingObsLogger;
use crate::platform;
use crate::types::{
    AppliedFilter, AudioChannel, AudioLevel, CapabilitiesSnapshot, EncoderInfo, FieldOption,
    FilterChoice, GameWindow, PreviewFrame, RecordingInfo, RuntimeConfig, SourceField,
    SourceInspector, SourceTransform, StreamSettings, StudioHealth, StudioSnapshot, StudioSource,
    VideoEncoderChoice,
};

#[derive(Clone)]
struct SourceSlot {
    name: String,
    kind: String,
    detail: String,
    visible: bool,
    settings: String,
}

struct LevelTap {
    meter: ObsVolumeMeter,
    updates: SignalReceiver<VolumeMeterFrame>,
    last: f32,
}

enum Edit {
    Visible {
        name: String,
        visible: bool,
    },
    Volume {
        name: String,
        volume: f32,
    },
    Muted {
        name: String,
        muted: bool,
    },
    Transform {
        name: String,
        transform: SourceTransform,
    },
    Field {
        name: String,
        field: String,
        value: String,
    },
    Monitor {
        name: String,
        mode: String,
    },
    Sync {
        name: String,
        sync_ms: i32,
    },
}

struct SceneSlot {
    name: String,
    scene: ObsSceneRef,
    sources: Vec<SourceSlot>,
}

/// Owns the libobs context. Only the dedicated runtime thread touches this.
pub(crate) struct Session {
    preview: Option<ObsDisplayRef>,
    display_scene: Option<ObsSceneRef>,
    display_scene_error: Option<String>,
    overlay_browser: Option<ObsSourceRef>,
    overlay_item: Option<ObsSceneItemRef<ObsSourceRef>>,
    scenes: Vec<SceneSlot>,
    current: usize,
    program: usize,
    studio_mode: bool,
    overlay_url: String,
    desktop_audio: Option<ObsSourceRef>,
    microphone: Option<ObsSourceRef>,
    desktop_meter: Option<LevelTap>,
    microphone_meter: Option<LevelTap>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    drag: Option<Drag>,
    selected: Option<String>,
    frame: Arc<Mutex<PreviewFrame>>,
    frame_token: u64,
    undoing: bool,
    restoring: bool,
    last_recording_path: Option<PathBuf>,
    recording: Option<ManagedSimpleOutput>,
    stream: Option<ObsOutputRef>,
    context: ObsContext,
    canvas_width: u32,
    canvas_height: u32,
    detached_filters: HashSet<(String, String)>,
}

struct Drag {
    name: String,
    origin: SourceTransform,
    mode: DragMode,
}

enum DragMode {
    Move {
        grab_x: f32,
        grab_y: f32,
        width: f32,
        height: f32,
        alignment: u32,
    },
    Resize {
        handle: u8,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        alignment: u32,
        bounded: bool,
    },
}

impl Session {
    pub(crate) fn start(
        config: &RuntimeConfig,
        frame: Arc<Mutex<PreviewFrame>>,
    ) -> Result<Self, RuntimeError> {
        std::fs::create_dir_all(&config.module_config_dir).map_err(|err| {
            RuntimeError::message(format!(
                "Couldn't create the OBS module config folder: {err}"
            ))
        })?;

        let video = ObsVideoInfoBuilder::new()
            .base_width(config.width)
            .base_height(config.height)
            .output_width(config.width)
            .output_height(config.height)
            .fps_num(config.fps)
            .fps_den(1)
            .build();

        let module_config = config.module_config_dir.to_string_lossy().to_string();
        let startup = StartupInfo::new()
            .set_video_info(video)
            .set_logger(Box::new(TracingObsLogger))
            .set_module_config_path(ObsPath::new(&module_config));

        #[cfg(target_os = "linux")]
        let startup = match linux_startup_paths() {
            Some(paths) => startup.set_startup_paths(paths),
            None => startup,
        };

        let context = startup.start().map_err(engine)?;
        tracing::info!(
            width = config.width,
            height = config.height,
            fps = config.fps,
            "libobs is running"
        );
        Ok(Self {
            preview: None,
            display_scene: None,
            display_scene_error: None,
            overlay_browser: None,
            overlay_item: None,
            scenes: Vec::new(),
            current: 0,
            program: 0,
            studio_mode: false,
            overlay_url: String::new(),
            desktop_audio: None,
            microphone: None,
            desktop_meter: None,
            microphone_meter: None,
            undo: Vec::new(),
            redo: Vec::new(),
            drag: None,
            selected: None,
            frame,
            frame_token: 0,
            undoing: false,
            restoring: false,
            last_recording_path: None,
            recording: None,
            stream: None,
            context,
            canvas_width: config.width,
            canvas_height: config.height,
            detached_filters: HashSet::new(),
        })
    }

    pub(crate) fn capabilities(&self) -> Result<CapabilitiesSnapshot, RuntimeError> {
        let capabilities = self.context.capabilities().map_err(engine)?;
        let encoders = capabilities
            .encoders()
            .iter()
            .map(|encoder| EncoderInfo {
                id: encoder.id().to_string(),
                kind: format!("{:?}", encoder.kind()),
                codec: format!("{:?}", encoder.codec()),
            })
            .collect();
        let source_ids = capabilities
            .source_types()
            .iter()
            .map(|source| source.id().to_string())
            .collect();
        let preferred_h264 = capabilities
            .select_video_encoder()
            .codec("h264")
            .prefer_hardware()
            .best_available()
            .map(|encoder| encoder.id().to_string());
        Ok(CapabilitiesSnapshot {
            encoders,
            source_ids,
            preferred_h264,
        })
    }

    pub(crate) fn game_windows(&self) -> Result<Vec<GameWindow>, RuntimeError> {
        let windows = platform::capture_windows(true)?;
        Ok(windows
            .into_iter()
            .map(|window| GameWindow {
                title: window.title,
                product_name: window.product_name,
                executable: window.executable,
                pid: window.pid,
            })
            .collect())
    }

    pub(crate) fn start_display_recording(
        &mut self,
        path: &Path,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        self.ensure_display_scene()?;
        self.start_recording(path, encoder, "display-record")
    }

    pub(crate) fn start_browser_recording(
        &mut self,
        url: &str,
        path: &Path,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let source_type = self
            .context
            .source_type("browser_source")
            .map_err(engine)?
            .ok_or_else(|| {
                RuntimeError::message(
                    "Browser sources are not available. Run scripts/fetch-obs with --with-browser.",
                )
            })?;
        let mut settings = source_type.default_settings_mut().map_err(engine)?;
        settings
            .set_string("url", url)
            .map_err(engine)?
            .set_int("width", 1280)
            .map_err(engine)?
            .set_int("height", 720)
            .map_err(engine)?;
        let mut scene = self.context.scene("Browser", Some(0)).map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, "Alert Box", Some(settings))
            .map_err(engine)?;
        let item = scene.add(source).map_err(engine)?;
        item.fit_source_to_screen().map_err(engine)?;
        self.start_recording(path, encoder, "browser-record")
    }

    pub(crate) fn start_game_recording(
        &mut self,
        query: &str,
        path: &Path,
        encoder: VideoEncoderChoice,
    ) -> Result<RecordingInfo, RuntimeError> {
        let matched = self.find_window(query, true)?;
        tracing::info!(window = %matched, "capturing game window");
        let mut scene = self.context.scene("Game", Some(0)).map_err(engine)?;
        platform::add_window_source(
            &mut self.context,
            &mut scene,
            "Game Capture",
            &matched,
            true,
        )?;
        self.start_recording(path, encoder, "game-record")
    }

    pub(crate) fn stop_recording(&mut self) -> Result<(), RuntimeError> {
        let Some(recording) = self.recording.take() else {
            return Err(RuntimeError::message("There is no recording to stop."));
        };
        recording.stop().map_err(engine)?;
        Ok(())
    }

    pub(crate) fn start_stream(
        &mut self,
        settings: StreamSettings<'_>,
    ) -> Result<(), RuntimeError> {
        if self.stream.is_some() {
            self.stop_stream()?;
        }
        self.ensure_display_scene()?;
        let output = self
            .context
            .simple_rtmp_stream("rustlabs-stream", settings.server, settings.key)
            .video_bitrate(settings.video_bitrate_kbps)
            .audio_bitrate(160)
            .prefer_hardware_video(settings.prefer_hardware)
            .build()
            .map_err(engine)?;
        output.start().map_err(engine)?;
        self.stream = Some(output);
        tracing::info!(server = settings.server, "stream started");
        Ok(())
    }

    pub(crate) fn stop_stream(&mut self) -> Result<(), RuntimeError> {
        let Some(output) = self.stream.take() else {
            return Err(RuntimeError::message("There is no stream to stop."));
        };
        output.stop().map_err(engine)?;
        tracing::info!("stream stopped");
        Ok(())
    }

    /// Binds the display-capture scene to a native window and keeps that preview sized in physical pixels.
    ///
    /// `hwnd` is the popup that OBS draws into. It must stay alive until the session drops.
    pub(crate) fn update_preview(
        &mut self,
        hwnd: isize,
        width: u32,
        height: u32,
        visible: bool,
    ) -> Result<(), RuntimeError> {
        if self.preview.is_none() {
            if hwnd == 0 {
                return Err(RuntimeError::message("The preview window is not ready."));
            }
            let scene = self.ensure_display_scene()?;
            // The popup is created on the UI thread and destroyed only after this session drops.
            #[cfg(windows)]
            let handle = unsafe { ObsWindowHandle::new_from_handle(hwnd as *mut std::ffi::c_void) };
            #[cfg(target_os = "linux")]
            let handle = {
                let id = u32::try_from(hwnd).map_err(|_| {
                    RuntimeError::message("The preview window handle is not an X11 window id.")
                })?;
                ObsWindowHandle::new_from_x11(scene.runtime(), id).map_err(engine)?
            };
            let data = ObsDisplayCreationData::new(handle, 0, 0, width.max(1), height.max(1))
                .set_create_child(false);
            #[cfg(windows)]
            let display = self.context.display(data).map_err(engine)?;
            #[cfg(target_os = "linux")]
            // SAFETY: the preview popup owns this X11 window and outlives the session.
            let display = unsafe { self.context.display(data) }.map_err(engine)?;
            display
                .set_target(PreviewTarget::Scene(scene))
                .map_err(engine)?;
            display
                .set_scale_mode(PreviewScaleMode::Stretch)
                .map_err(engine)?;
            self.preview = Some(display);
            tracing::info!(width, height, "preview display created");
        }

        let display = self.preview.as_mut().expect("preview was just inserted");
        if visible && width > 0 && height > 0 {
            display.set_pos(0, 0).map_err(engine)?;
            display.set_size(width, height).map_err(engine)?;
            display
                .set_scale_mode(PreviewScaleMode::Stretch)
                .map_err(engine)?;
            display.show().map_err(engine)?;
        } else {
            display.hide().map_err(engine)?;
        }
        Ok(())
    }

    fn ensure_display_scene(&mut self) -> Result<ObsSceneRef, RuntimeError> {
        if let Some(scene) = &self.display_scene {
            return Ok(scene.clone());
        }
        if let Some(error) = &self.display_scene_error {
            return Err(RuntimeError::message(error.clone()));
        }
        if self.try_restore_collection()? {
            return Ok(self
                .display_scene
                .clone()
                .expect("restored collection has a scene"));
        }
        let mut scene = self.context.scene("Display", Some(0)).map_err(engine)?;
        if let Err(err) =
            platform::add_display_source(&mut self.context, &mut scene, "Display Capture")
        {
            // Keep the UI from creating a new "Display" scene on every poll.
            self.display_scene_error = Some(err.to_string());
            return Err(err);
        }
        let mut sources = vec![SourceSlot {
            name: "Display Capture".to_string(),
            kind: "display".to_string(),
            detail: String::new(),
            visible: true,
            settings: String::new(),
        }];
        self.add_starter_overlays(&mut scene, &mut sources)?;
        self.attach_audio(&mut scene, &mut sources)?;
        self.display_scene = Some(scene.clone());
        self.scenes.push(SceneSlot {
            name: "Display".to_string(),
            scene: scene.clone(),
            sources,
        });
        self.current = 0;
        self.program = 0;
        self.remember();
        Ok(scene)
    }

    /// Puts a browser-source alert box on top of the display capture. An empty URL hides it.
    pub(crate) fn set_overlay_url(&mut self, url: &str) -> Result<(), RuntimeError> {
        let url = url.trim();
        self.overlay_url = url.to_string();
        if url.is_empty() {
            if let Some(item) = &self.overlay_item {
                item.set_visible(false).map_err(engine)?;
            }
            return Ok(());
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(RuntimeError::message(
                "The overlay URL needs to start with http:// or https://.",
            ));
        }

        self.ensure_display_scene()?;
        if let Some(source) = &self.overlay_browser {
            let settings = browser_settings(source.runtime().clone(), url)?;
            source.update_settings(settings).map_err(engine)?;
            if let Some(item) = &self.overlay_item {
                item.set_visible(true).map_err(engine)?;
            }
            tracing::info!("alert box overlay updated");
            return Ok(());
        }

        let source_type = self
            .context
            .source_type("browser_source")
            .map_err(engine)?
            .ok_or_else(|| {
                RuntimeError::message(
                    "Browser sources are not available. Run scripts/fetch-obs with --with-browser.",
                )
            })?;
        let runtime = self
            .display_scene
            .as_ref()
            .expect("display scene exists")
            .runtime()
            .clone();
        let settings = browser_settings(runtime, url)?;
        let source = self
            .context
            .create_source(&source_type, "Alert Box", Some(settings))
            .map_err(engine)?;
        let scene = self.display_scene.as_mut().expect("display scene exists");
        let item = scene.add(source.clone()).map_err(engine)?;
        item.set_position(Vec2::new(1080.0, 24.0)).map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: "Alert Box".to_string(),
            kind: "browser".to_string(),
            detail: url.to_string(),
            visible: true,
            settings: String::new(),
        });
        self.overlay_browser = Some(source);
        self.overlay_item = Some(item);
        tracing::info!("alert box overlay added");
        Ok(())
    }

    fn add_starter_overlays(
        &mut self,
        scene: &mut ObsSceneRef,
        sources: &mut Vec<SourceSlot>,
    ) -> Result<(), RuntimeError> {
        let runtime = scene.runtime().clone();
        if let Some(source_type) = self.context.source_type("color_source").map_err(engine)? {
            let settings = ObsData::from_json(
                r#"{"color":3859943954,"width":720,"height":108}"#,
                runtime.clone(),
            )
            .map_err(engine)?;
            let source = self
                .context
                .create_source(&source_type, "Lower third", Some(settings))
                .map_err(engine)?;
            let item = scene.add(source).map_err(engine)?;
            item.set_position(Vec2::new(40.0, 920.0)).map_err(engine)?;
            sources.push(SourceSlot {
                name: "Lower third".to_string(),
                kind: "color".to_string(),
                detail: String::new(),
                visible: true,
                settings: String::new(),
            });
        }
        let text_id = platform::text_source_id(&self.context);
        let Some(source_type) = self.context.source_type(text_id).map_err(engine)? else {
            tracing::warn!("no text source is available for the starter overlay");
            return Ok(());
        };
        let settings = ObsData::from_json(
            &serde_json::json!({
                "text": "RustLabs",
                "color": 16777215,
                "outline": true,
                "outline_size": 3,
                "outline_color": 4278190080u32,
                "font": {"face": platform::font_face(), "size": 64, "flags": 1}
            })
            .to_string(),
            runtime,
        )
        .map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, "Title", Some(settings))
            .map_err(engine)?;
        let item = scene.add(source).map_err(engine)?;
        item.set_position(Vec2::new(64.0, 936.0)).map_err(engine)?;
        sources.push(SourceSlot {
            name: "Title".to_string(),
            kind: "text".to_string(),
            detail: "RustLabs".to_string(),
            visible: true,
            settings: String::new(),
        });
        tracing::info!("starter overlay added");
        Ok(())
    }

    pub(crate) fn studio_snapshot(&mut self) -> Result<StudioSnapshot, RuntimeError> {
        self.ensure_display_scene()?;
        let slot = &self.scenes[self.current];
        let items = slot.scene.items_in_order().map_err(engine)?;
        let sources = slot
            .sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let item = items.get(index);
                let settings = live_settings(&slot.scene, &source.name).unwrap_or_default();
                let (x, y, width, height) = item
                    .map(|item| source_box(&source.kind, &settings, &source.detail, item.as_ref()))
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                StudioSource {
                    name: source.name.clone(),
                    kind: source.kind.clone(),
                    visible: item.and_then(|item| item.is_visible().ok()).unwrap_or(true),
                    locked: item.and_then(|item| item.is_locked().ok()).unwrap_or(false),
                    x,
                    y,
                    width,
                    height,
                }
            })
            .collect();
        let program_scene = self.scenes[self.program].name.clone();
        Ok(StudioSnapshot {
            scenes: self.scenes.iter().map(|scene| scene.name.clone()).collect(),
            scene_name: slot.name.clone(),
            program_scene,
            studio_mode: self.studio_mode,
            sources,
            audio: self.audio_channels(),
            recording: self.recording.is_some(),
            streaming: self.stream.is_some(),
            recording_path: self
                .last_recording_path
                .as_ref()
                .map(|path| path.display().to_string()),
            canvas_width: self.canvas_width,
            canvas_height: self.canvas_height,
        })
    }

    pub(crate) fn set_source_visible(
        &mut self,
        name: &str,
        visible: bool,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let index = self.source_index(name)?;
        let previous = self.scenes[self.current].sources[index].visible;
        if previous != visible {
            self.push_undo(Edit::Visible {
                name: name.to_string(),
                visible: previous,
            });
        }
        let items = self.scenes[self.current]
            .scene
            .items_in_order()
            .map_err(engine)?;
        let Some(item) = items.get(index) else {
            return Err(RuntimeError::message(
                "That source is not on the current scene.",
            ));
        };
        item.set_visible(visible).map_err(engine)?;
        if let Some(source) = self.scenes[self.current].sources.get_mut(index) {
            source.visible = visible;
        }
        self.remember();
        Ok(())
    }

    pub(crate) fn create_scene(&mut self, name: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let requested = if name.trim().is_empty() {
            "Scene"
        } else {
            name.trim()
        };
        let name = unique_name(
            requested,
            self.scenes.iter().map(|scene| scene.name.as_str()),
        );
        let mut scene = self.context.scene(name.as_str(), None).map_err(engine)?;
        let mut sources = Vec::new();
        self.attach_audio(&mut scene, &mut sources)?;
        self.scenes.push(SceneSlot {
            name: name.clone(),
            scene,
            sources,
        });
        self.switch_scene(&name)?;
        self.remember();
        Ok(())
    }

    pub(crate) fn switch_scene(&mut self, name: &str) -> Result<(), RuntimeError> {
        self.finish_drag();
        self.selected = None;
        self.publish_frame();
        self.ensure_display_scene()?;
        let index = self
            .scenes
            .iter()
            .position(|scene| scene.name == name)
            .ok_or_else(|| RuntimeError::message(format!("There is no scene named \"{name}\".")))?;
        let scene = self.scenes[index].scene.clone();
        if !self.studio_mode {
            scene.set_to_channel(0).map_err(engine)?;
            self.program = index;
        }
        if let Some(preview) = &self.preview {
            preview
                .set_target(PreviewTarget::Scene(scene.clone()))
                .map_err(engine)?;
        }
        self.display_scene = Some(scene);
        self.current = index;
        self.remember();
        Ok(())
    }

    pub(crate) fn set_studio_mode(&mut self, enabled: bool) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        if self.studio_mode && !enabled {
            let program = self.scenes[self.program].name.clone();
            self.studio_mode = false;
            self.switch_scene(&program)?;
        }
        self.studio_mode = enabled;
        Ok(())
    }

    /// Puts the scene you are editing onto the program output with a cut.
    pub(crate) fn cut_to_program(&mut self) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let scene = self.scenes[self.current].scene.clone();
        scene.set_to_channel(0).map_err(engine)?;
        self.program = self.current;
        self.remember();
        Ok(())
    }

    pub(crate) fn set_source_locked(
        &mut self,
        name: &str,
        locked: bool,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let item = self.scene_item(name)?;
        item.set_locked(locked).map_err(engine)
    }

    pub(crate) fn test_overlay(&mut self) -> Result<(), RuntimeError> {
        let url = self.overlay_url.clone();
        if url.is_empty() {
            return Err(RuntimeError::message(
                "Add an alert box on the Overlays page first.",
            ));
        }
        self.set_overlay_url(&url)
    }

    pub(crate) fn delete_scene(&mut self, name: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        if self.scenes.len() == 1 {
            return Err(RuntimeError::message("The last scene can't be deleted."));
        }
        let index = self
            .scenes
            .iter()
            .position(|scene| scene.name == name)
            .ok_or_else(|| RuntimeError::message(format!("There is no scene named \"{name}\".")))?;
        if index == self.current || index == self.program {
            let fallback = if index == 0 { 1 } else { 0 };
            let fallback_name = self.scenes[fallback].name.clone();
            let studio = self.studio_mode;
            self.studio_mode = false;
            self.switch_scene(&fallback_name)?;
            self.studio_mode = studio;
        }
        let index = self
            .scenes
            .iter()
            .position(|scene| scene.name == name)
            .expect("scene still exists");
        let names = self.scenes[index]
            .sources
            .iter()
            .map(|source| source.name.clone())
            .collect::<Vec<_>>();
        self.forget_filters(&names);
        self.scenes.remove(index);
        if self.current > index {
            self.current -= 1;
        }
        if self.program > index {
            self.program -= 1;
        }
        self.remember();
        Ok(())
    }

    pub(crate) fn add_source(
        &mut self,
        kind: &str,
        name: &str,
        detail: &str,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let name = {
            let taken = self.scenes[self.current]
                .sources
                .iter()
                .map(|source| source.name.as_str());
            let fallback = if name.trim().is_empty() {
                kind
            } else {
                name.trim()
            };
            unique_name(fallback, taken)
        };
        match kind {
            "display" => self.add_display_source(&name)?,
            "text" => self.add_text_source(&name, detail)?,
            "browser" => self.add_browser_source(&name, detail)?,
            "image" => self.add_image_source(&name, detail)?,
            "window" => self.add_window_source(&name, detail)?,
            "game" => self.add_game_source(&name, detail)?,
            "color" => self.add_color_source(&name, detail)?,
            "webcam" => self.add_webcam_source(&name, detail)?,
            "media" => self.add_media_source(&name, detail)?,
            other => {
                return Err(RuntimeError::message(format!(
                    "\"{other}\" isn't a source this studio can add yet."
                )))
            }
        }
        self.remember();
        Ok(())
    }

    pub(crate) fn remove_source(&mut self, name: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let index = self.source_index(name)?;
        let items = self.scenes[self.current]
            .scene
            .items_in_order()
            .map_err(engine)?;
        if let Some(item) = items.get(index) {
            item.remove_from_scene().map_err(engine)?;
        }
        self.current_sources().remove(index);
        self.detached_filters.retain(|(owner, _)| owner != name);
        if self.selected.as_deref() == Some(name) {
            self.selected = None;
        }
        self.publish_frame();
        self.remember();
        Ok(())
    }

    pub(crate) fn game_window_titles(&self) -> Result<Vec<String>, RuntimeError> {
        capture_titles(true)
    }

    pub(crate) fn capture_windows(&self) -> Result<Vec<String>, RuntimeError> {
        capture_titles(false)
    }

    pub(crate) fn set_audio_muted(&mut self, name: &str, muted: bool) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let previous = self.audio_named(name)?.muted().unwrap_or(false);
        if previous != muted {
            self.push_undo(Edit::Muted {
                name: name.to_string(),
                muted: previous,
            });
        }
        let source = self.audio_named(name)?;
        source.set_muted(muted).map_err(engine)
    }

    pub(crate) fn set_audio_volume(&mut self, name: &str, volume: f32) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let previous = self
            .audio_named(name)?
            .volume()
            .map(|level| level.multiplier())
            .unwrap_or(1.0);
        let volume = volume.clamp(0.0, 2.0);
        if (previous - volume).abs() > 0.001 {
            self.push_undo(Edit::Volume {
                name: name.to_string(),
                volume: previous,
            });
        }
        let source = self.audio_named(name)?;
        let volume = LinearVolume::new(volume).map_err(engine)?;
        source.set_volume(volume).map_err(engine)
    }

    pub(crate) fn set_audio_monitor(&mut self, name: &str, mode: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        parse_monitor(mode)?;
        let previous = monitor_name(self.audio_named(name)?.monitoring_type().map_err(engine)?);
        if previous != mode {
            self.push_undo(Edit::Monitor {
                name: name.to_string(),
                mode: previous,
            });
        }
        self.audio_named(name)?
            .set_monitoring_type(parse_monitor(mode)?)
            .map_err(engine)
    }

    pub(crate) fn set_audio_sync(&mut self, name: &str, sync_ms: i32) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let sync_ms = sync_ms.clamp(-20_000, 20_000);
        let previous = sync_milliseconds(self.audio_named(name)?)?;
        if previous != sync_ms {
            self.push_undo(Edit::Sync {
                name: name.to_string(),
                sync_ms: previous,
            });
        }
        let offset = AudioSyncOffset::from_milliseconds(i64::from(sync_ms)).map_err(engine)?;
        self.audio_named(name)?
            .set_sync_offset(offset)
            .map_err(engine)
    }

    pub(crate) fn studio_health(&self) -> StudioHealth {
        let Some(output) = self.stream.as_ref() else {
            return StudioHealth {
                reconnecting: false,
                dropped_frames: 0,
                output_frames: 0,
                message: None,
            };
        };
        match output.status_snapshot() {
            Ok(status) => StudioHealth {
                reconnecting: status.reconnecting,
                dropped_frames: status.dropped_network_frames.value().copied().unwrap_or(0),
                output_frames: status.total_output_frames,
                message: status.last_error.as_deref().map(humanize),
            },
            Err(err) => {
                tracing::warn!(%err, "stream health was unreadable");
                StudioHealth {
                    reconnecting: false,
                    dropped_frames: 0,
                    output_frames: 0,
                    message: None,
                }
            }
        }
    }

    pub(crate) fn duplicate_scene(&mut self, name: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let index = self
            .scenes
            .iter()
            .position(|scene| scene.name == name)
            .ok_or_else(|| RuntimeError::message(format!("There is no scene named \"{name}\".")))?;
        let copies: Vec<SourceSlot> = self.scenes[index]
            .sources
            .iter()
            .filter(|source| source.kind != "audio")
            .cloned()
            .collect();
        let new_name = unique_name(
            &format!("{name} copy"),
            self.scenes.iter().map(|scene| scene.name.as_str()),
        );
        self.create_scene(&new_name)?;
        for source in copies {
            self.add_source(&source.kind, &source.name, &source.detail)?;
        }
        Ok(())
    }

    fn current_sources(&mut self) -> &mut Vec<SourceSlot> {
        &mut self.scenes[self.current].sources
    }

    fn source_index(&self, name: &str) -> Result<usize, RuntimeError> {
        self.scenes[self.current]
            .sources
            .iter()
            .position(|source| source.name == name)
            .ok_or_else(|| RuntimeError::message(format!("There is no source named \"{name}\".")))
    }

    fn audio_named(&self, name: &str) -> Result<&ObsSourceRef, RuntimeError> {
        let source = match name {
            "Desktop Audio" => self.desktop_audio.as_ref(),
            "Microphone" => self.microphone.as_ref(),
            _ => None,
        };
        source.ok_or_else(|| {
            RuntimeError::message(format!("There is no audio source named \"{name}\"."))
        })
    }

    fn audio_channels(&self) -> Vec<AudioChannel> {
        let mut channels = Vec::new();
        for (name, source) in [
            ("Desktop Audio", self.desktop_audio.as_ref()),
            ("Microphone", self.microphone.as_ref()),
        ] {
            let Some(source) = source else { continue };
            channels.push(AudioChannel {
                name: name.to_string(),
                muted: source.muted().unwrap_or(false),
                volume: source
                    .volume()
                    .map(|level| level.multiplier())
                    .unwrap_or(1.0),
                monitor: source
                    .monitoring_type()
                    .ok()
                    .map(monitor_name)
                    .unwrap_or_else(|| "off".to_string()),
                sync_ms: sync_milliseconds(source).unwrap_or(0),
            });
        }
        channels
    }

    fn attach_audio(
        &mut self,
        scene: &mut ObsSceneRef,
        sources: &mut Vec<SourceSlot>,
    ) -> Result<(), RuntimeError> {
        self.ensure_audio()?;
        if let Some(source) = &self.desktop_audio {
            scene.add(source.clone()).map_err(engine)?;
            sources.push(SourceSlot {
                name: "Desktop Audio".to_string(),
                kind: "audio".to_string(),
                detail: String::new(),
                visible: true,
                settings: String::new(),
            });
        }
        if let Some(source) = &self.microphone {
            scene.add(source.clone()).map_err(engine)?;
            sources.push(SourceSlot {
                name: "Microphone".to_string(),
                kind: "audio".to_string(),
                detail: String::new(),
                visible: true,
                settings: String::new(),
            });
        }
        Ok(())
    }

    fn ensure_audio(&mut self) -> Result<(), RuntimeError> {
        if self.desktop_audio.is_some() || self.microphone.is_some() {
            return Ok(());
        }
        #[cfg(windows)]
        let (output_id, input_id) = ("wasapi_output_capture", "wasapi_input_capture");
        #[cfg(target_os = "linux")]
        let (output_id, input_id) = ("pulse_output_capture", "pulse_input_capture");
        self.desktop_audio = self.make_audio(output_id, "Desktop Audio")?;
        self.microphone = self.make_audio(input_id, "Microphone")?;
        self.attach_meters();
        Ok(())
    }

    fn make_audio(&mut self, id: &str, name: &str) -> Result<Option<ObsSourceRef>, RuntimeError> {
        let Some(source_type) = self.context.source_type(id).map_err(engine)? else {
            tracing::warn!(id, "audio source type is not available");
            return Ok(None);
        };
        let mut settings = source_type.default_settings_mut().map_err(engine)?;
        settings
            .set_string("device_id", "default")
            .map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        Ok(Some(source))
    }

    fn add_display_source(&mut self, name: &str) -> Result<(), RuntimeError> {
        platform::add_display_source(
            &mut self.context,
            &mut self.scenes[self.current].scene,
            name,
        )?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "display".to_string(),
            detail: String::new(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_text_source(&mut self, name: &str, text: &str) -> Result<(), RuntimeError> {
        let text = if text.trim().is_empty() {
            name
        } else {
            text.trim()
        };
        let text_id = platform::text_source_id(&self.context);
        let source_type = self
            .context
            .source_type(text_id)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("Text sources are not available."))?;
        let runtime = self.scenes[self.current].scene.runtime().clone();
        let json = serde_json::json!({
            "text": text,
            "color": 16777215,
            "outline": true,
            "outline_size": 3,
            "outline_color": 4278190080u32,
            "font": {"face": platform::font_face(), "size": 64, "flags": 1}
        })
        .to_string();
        let settings = ObsData::from_json(&json, runtime).map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        let position = if name == "Title" && text == "RustLabs" {
            Vec2::new(64.0, 900.0)
        } else {
            Vec2::new(80.0, 80.0)
        };
        item.set_position(position).map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "text".to_string(),
            detail: text.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_browser_source(&mut self, name: &str, url: &str) -> Result<(), RuntimeError> {
        let url = url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(RuntimeError::message(
                "The page URL needs to start with http:// or https://.",
            ));
        }
        let source_type = self
            .context
            .source_type("browser_source")
            .map_err(engine)?
            .ok_or_else(|| {
                RuntimeError::message(
                    "Browser sources are not available. Run scripts/fetch-obs with --with-browser.",
                )
            })?;
        let runtime = self.scenes[self.current].scene.runtime().clone();
        let settings = browser_settings(runtime, url)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        item.set_position(Vec2::new(1080.0, 24.0)).map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "browser".to_string(),
            detail: url.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_image_source(&mut self, name: &str, path: &str) -> Result<(), RuntimeError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(RuntimeError::message("Choose an image file."));
        }
        let source_type = self
            .context
            .source_type("image_source")
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("Image sources are not available."))?;
        let runtime = self.scenes[self.current].scene.runtime().clone();
        let json = serde_json::json!({ "file": path }).to_string();
        let settings = ObsData::from_json(&json, runtime).map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        item.fit_source_to_screen().map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "image".to_string(),
            detail: path.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_color_source(&mut self, name: &str, detail: &str) -> Result<(), RuntimeError> {
        let backdrop = detail == "backdrop";
        let source_type = self
            .context
            .source_type("color_source")
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("Color sources are not available."))?;
        let runtime = self.scenes[self.current].scene.runtime().clone();
        let json = if backdrop {
            r#"{"color":4280096790,"width":1920,"height":1080}"#
        } else {
            r#"{"color":3859943954,"width":720,"height":120}"#
        };
        let settings = ObsData::from_json(json, runtime).map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        if !backdrop {
            item.set_position(Vec2::new(40.0, 880.0)).map_err(engine)?;
        }
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "color".to_string(),
            detail: if backdrop {
                "backdrop".to_string()
            } else {
                String::new()
            },
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_webcam_source(&mut self, name: &str, detail: &str) -> Result<(), RuntimeError> {
        let (source_id, device_field) = platform::webcam_source();
        let source_type = self
            .context
            .source_type(source_id)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("Webcam capture is not available."))?;
        let schema = source_type.settings_schema().map_err(engine)?;
        let device = if detail.trim().is_empty() {
            first_list_value(schema.property(device_field))
        } else {
            Some(detail.trim().to_string())
        };
        let Some(device) = device else {
            return Err(RuntimeError::message(
                "No webcam was found. Plug one in, then add the webcam again.",
            ));
        };
        let mut settings = source_type.default_settings_mut().map_err(engine)?;
        schema
            .set(
                &mut settings,
                device_field,
                PropertyValue::String(device.clone()),
            )
            .map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        item.set_position(Vec2::new(1380.0, 680.0))
            .map_err(engine)?;
        item.set_scale(Vec2::new(0.28, 0.28)).map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "webcam".to_string(),
            detail: device,
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_media_source(&mut self, name: &str, path: &str) -> Result<(), RuntimeError> {
        let path = path.trim();
        if path.is_empty() {
            return Err(RuntimeError::message("Choose a video or audio file."));
        }
        let source_type = self
            .context
            .source_type("ffmpeg_source")
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("Media files are not available."))?;
        let runtime = self.scenes[self.current].scene.runtime().clone();
        let json = serde_json::json!({
            "is_local_file": true,
            "local_file": path,
            "looping": true,
            "restart_on_activate": true
        })
        .to_string();
        let settings = ObsData::from_json(&json, runtime).map_err(engine)?;
        let source = self
            .context
            .create_source(&source_type, name, Some(settings))
            .map_err(engine)?;
        let item = self.scenes[self.current]
            .scene
            .add(source)
            .map_err(engine)?;
        item.fit_source_to_screen().map_err(engine)?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "media".to_string(),
            detail: path.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    pub(crate) fn move_source(&mut self, name: &str, direction: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let index = self.source_index(name)?;
        let next = match direction {
            "up" => index.checked_add(1),
            "down" => index.checked_sub(1),
            _ => {
                return Err(RuntimeError::message(
                    "A source can move up or down in the list.",
                ))
            }
        };
        let Some(next) = next else {
            return Ok(());
        };
        if next >= self.scenes[self.current].sources.len()
            || self.scenes[self.current].sources[next].kind == "audio"
        {
            return Ok(());
        }
        let movement = if direction == "up" {
            ObsOrderMovement::Up
        } else {
            ObsOrderMovement::Down
        };
        {
            let items = self.scenes[self.current]
                .scene
                .items_in_order()
                .map_err(engine)?;
            let Some(item) = items.get(index) else {
                return Err(RuntimeError::message(
                    "That source is not on the current scene.",
                ));
            };
            item.move_order(movement).map_err(engine)?;
        }
        self.scenes[self.current].sources.swap(index, next);
        self.remember();
        Ok(())
    }

    pub(crate) fn place_source(&mut self, name: &str, placement: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let index = self.source_index(name)?;
        let items = self.scenes[self.current]
            .scene
            .items_in_order()
            .map_err(engine)?;
        let Some(item) = items.get(index) else {
            return Err(RuntimeError::message(
                "That source is not on the current scene.",
            ));
        };
        match placement {
            "fit" => {
                item.fit_source_to_screen().map_err(engine)?;
            }
            "corner" => {
                item.set_position(Vec2::new(1380.0, 680.0))
                    .map_err(engine)?;
                item.set_scale(Vec2::new(0.28, 0.28)).map_err(engine)?;
            }
            _ => {
                return Err(RuntimeError::message(
                    "A source can be fit to the canvas or parked in the corner.",
                ))
            }
        }
        Ok(())
    }

    pub(crate) fn apply_template(&mut self, template: &str) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        match template {
            "chatting" => {
                self.create_scene("Just Chatting")?;
                self.add_source("color", "Backdrop", "backdrop")?;
                self.add_source("text", "Topic", "Just chatting")?;
                if let Err(err) = self.add_source("webcam", "Webcam", "") {
                    tracing::info!(%err, "just chatting template has no webcam");
                }
            }
            "starting" => {
                self.create_scene("Starting Soon")?;
                self.add_source("color", "Backdrop", "backdrop")?;
                self.add_source("text", "Message", "Starting soon")?;
            }
            "gameplay" => {
                self.create_scene("Gameplay")?;
                self.add_source("display", "Display Capture", "")?;
                self.add_source("text", "Live", "Live")?;
                if let Err(err) = self.add_source("webcam", "Webcam", "") {
                    tracing::info!(%err, "gameplay template has no webcam");
                }
            }
            other => {
                return Err(RuntimeError::message(format!(
                    "\"{other}\" isn't one of the starter layouts."
                )))
            }
        }
        Ok(())
    }

    fn remember(&mut self) {
        if self.restoring || self.scenes.is_empty() {
            return;
        }
        if let Err(err) = self.save_collection() {
            tracing::warn!(%err, "couldn't save the scene collection");
        }
    }

    fn save_collection(&self) -> Result<(), RuntimeError> {
        let mut scenes = Vec::new();
        for scene in &self.scenes {
            let items = scene.scene.items_in_order().unwrap_or_default();
            let mut sources = Vec::new();
            for (index, source) in scene.sources.iter().enumerate() {
                let settings = if source.kind == "audio" {
                    String::new()
                } else {
                    live_settings(&scene.scene, &source.name)
                        .unwrap_or_else(|| source.settings.clone())
                };
                sources.push(SavedSource {
                    name: source.name.clone(),
                    kind: source.kind.clone(),
                    detail: source.detail.clone(),
                    visible: source.visible,
                    settings,
                    transform: items
                        .get(index)
                        .and_then(|item| read_transform(item.as_ref())),
                });
            }
            scenes.push(SavedScene {
                name: scene.name.clone(),
                sources,
            });
        }
        let saved = SavedStudio {
            current: self.scenes[if self.studio_mode {
                self.program
            } else {
                self.current
            }]
            .name
            .clone(),
            scenes,
        };
        let path = collection_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                RuntimeError::message(format!("Couldn't create the studio folder: {err}"))
            })?;
        }
        let json = serde_json::to_string_pretty(&saved)
            .map_err(|err| RuntimeError::message(format!("Couldn't write the studio: {err}")))?;
        std::fs::write(&path, json).map_err(|err| {
            RuntimeError::message(format!(
                "Couldn't save the studio to {}: {err}",
                path.display()
            ))
        })
    }

    fn try_restore_collection(&mut self) -> Result<bool, RuntimeError> {
        let path = collection_path();
        if !path.is_file() {
            return Ok(false);
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                tracing::warn!(%err, "couldn't read the saved studio");
                return Ok(false);
            }
        };
        let saved: SavedStudio = match serde_json::from_str(&text) {
            Ok(saved) => saved,
            Err(err) => {
                tracing::warn!(%err, "saved studio was unreadable");
                return Ok(false);
            }
        };
        if saved.scenes.is_empty() {
            return Ok(false);
        }
        self.restoring = true;
        let restored = self.restore_saved(saved);
        self.restoring = false;
        match restored {
            Ok(()) => Ok(self.display_scene.is_some()),
            Err(err) => {
                tracing::warn!(%err, "couldn't restore the saved studio");
                if self.scenes.is_empty() {
                    Ok(false)
                } else {
                    Err(err)
                }
            }
        }
    }

    fn restore_saved(&mut self, saved: SavedStudio) -> Result<(), RuntimeError> {
        for (index, scene) in saved.scenes.iter().enumerate() {
            let mut obs_scene = self
                .context
                .scene(scene.name.as_str(), if index == 0 { Some(0) } else { None })
                .map_err(engine)?;
            let mut sources = Vec::new();
            self.attach_audio(&mut obs_scene, &mut sources)?;
            if index == 0 {
                self.display_scene = Some(obs_scene.clone());
            }
            self.scenes.push(SceneSlot {
                name: scene.name.clone(),
                scene: obs_scene,
                sources,
            });
            self.current = self.scenes.len() - 1;
            self.program = self.current;
            for source in &scene.sources {
                if source.kind == "audio" {
                    continue;
                }
                if let Err(err) = self.add_source(&source.kind, &source.name, &source.detail) {
                    tracing::warn!(%err, source = %source.name, "skipped a saved source");
                    continue;
                }
                if !source.visible {
                    let _ = self.set_source_visible(&source.name, false);
                }
                if !source.settings.is_empty() {
                    let _ = self.apply_settings_json(&source.name, &source.settings);
                }
                if let Some(transform) = source.transform {
                    let _ = self.apply_transform(&source.name, transform);
                }
            }
        }
        if self.scenes.iter().any(|scene| scene.name == saved.current) {
            self.switch_scene(&saved.current)?;
        }
        Ok(())
    }

    fn add_window_source(&mut self, name: &str, query: &str) -> Result<(), RuntimeError> {
        let matched = self.find_window(query, false)?;
        platform::add_window_source(
            &mut self.context,
            &mut self.scenes[self.current].scene,
            name,
            &matched,
            false,
        )?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "window".to_string(),
            detail: query.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn add_game_source(&mut self, name: &str, query: &str) -> Result<(), RuntimeError> {
        let matched = self.find_window(query, true)?;
        platform::add_window_source(
            &mut self.context,
            &mut self.scenes[self.current].scene,
            name,
            &matched,
            true,
        )?;
        self.current_sources().push(SourceSlot {
            name: name.to_string(),
            kind: "game".to_string(),
            detail: query.to_string(),
            visible: true,
            settings: String::new(),
        });
        Ok(())
    }

    fn find_window(&self, query: &str, game: bool) -> Result<String, RuntimeError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(RuntimeError::message(if game {
                "Choose a game window."
            } else {
                "Choose a window."
            }));
        }
        let windows = platform::capture_windows(game)?;
        let needle = query.to_ascii_lowercase();
        windows
            .into_iter()
            .find(|window| {
                window.title.to_ascii_lowercase().contains(&needle)
                    || window.product_name.to_ascii_lowercase().contains(&needle)
                    || window.executable.to_ascii_lowercase().contains(&needle)
            })
            .map(|window| window.obs_id)
            .ok_or_else(|| RuntimeError::message(format!("No window matched \"{query}\".")))
    }

    pub(crate) fn start_studio_recording(&mut self) -> Result<RecordingInfo, RuntimeError> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let directory = crate::paths::videos_dir();
        let path = directory.join(format!("rustlabs-{stamp}.mp4"));
        let info = self.start_display_recording(&path, VideoEncoderChoice::Auto)?;
        self.last_recording_path = Some(info.path.clone());
        Ok(info)
    }

    fn start_recording(
        &mut self,
        path: &Path,
        encoder: VideoEncoderChoice,
        name: &str,
    ) -> Result<RecordingInfo, RuntimeError> {
        if self.recording.is_some() {
            self.stop_recording()?;
        }
        let absolute = absolute_path(path)?;
        if let Some(parent) = absolute.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                RuntimeError::message(format!("Couldn't create the recording folder: {err}"))
            })?;
        }
        let path_string = absolute.to_string_lossy().to_string();
        let mut builder = self
            .context
            .simple_output_builder(name, ObsPath::new(&path_string))
            .video_bitrate(6_000)
            .audio_bitrate(160)
            .format(OutputFormat::Mpeg4);
        builder = match encoder {
            VideoEncoderChoice::X264 => builder.x264_encoder(X264Preset::VeryFast),
            VideoEncoderChoice::Nvenc => {
                builder.hardware_encoder(HardwareCodec::H264, HardwarePreset::Balanced)
            }
            VideoEncoderChoice::Auto => builder.auto_video_encoder(HardwareCodec::H264),
        };
        let mut recording = builder.build_managed().map_err(engine)?;
        let video_encoder_id = recording.report().video_encoder_plugin_id.clone();
        recording.start().map_err(engine)?;
        tracing::info!(
            path = %absolute.display(),
            encoder = %video_encoder_id,
            "recording started"
        );
        self.recording = Some(recording);
        Ok(RecordingInfo {
            path: absolute,
            video_encoder_id,
        })
    }

    pub(crate) fn source_inspector(&mut self, name: &str) -> Result<SourceInspector, RuntimeError> {
        self.ensure_display_scene()?;
        let index = self.source_index(name)?;
        let kind = self.scenes[self.current].sources[index].kind.clone();
        let source = self.scene_source(name)?;
        let id = source.id().to_string();
        let settings = source
            .settings()
            .map_err(engine)?
            .to_mutable()
            .map_err(engine)?;
        let mut fields = match self.context.source_type(&id).map_err(engine)? {
            Some(source_type) => source_type
                .settings_snapshot_for(&settings)
                .map_err(engine)?
                .states()
                .iter()
                .filter_map(field_from_state)
                .collect(),
            None => Vec::new(),
        };
        fields.sort_by_key(|field: &SourceField| field_rank(&field.name));
        let filters = self.applied_filters(name, &source)?;
        let available_filters = self
            .context
            .filter_types()
            .map_err(engine)?
            .into_iter()
            .map(|info| {
                let id = info.id().to_string();
                let label = filter_label(&id, info.display_name());
                FilterChoice { id, label }
            })
            .collect();
        let transform = if kind == "audio" {
            None
        } else {
            self.scene_item(name)
                .ok()
                .and_then(|item| read_transform(item.as_ref()))
        };
        Ok(SourceInspector {
            name: name.to_string(),
            kind,
            transform,
            fields,
            filters,
            available_filters,
        })
    }

    pub(crate) fn set_source_field(
        &mut self,
        name: &str,
        field: &str,
        value: &str,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let source = self.scene_source(name)?;
        let id = source.id().to_string();
        let mut settings = source
            .settings()
            .map_err(engine)?
            .to_mutable()
            .map_err(engine)?;
        let source_type = self
            .context
            .source_type(&id)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("That source has no property page."))?;
        let schema = source_type.settings_schema_for(&settings).map_err(engine)?;
        let kind = schema
            .property(field)
            .map(|property| property.kind.clone())
            .ok_or_else(|| RuntimeError::message("That property is not on this source."))?;
        let previous = schema
            .value(&settings, field)
            .ok()
            .flatten()
            .map(|current| value_text(&current))
            .unwrap_or_default();
        schema
            .set(&mut settings, field, parse_field(&kind, value)?)
            .map_err(engine)?;
        source.update_settings(settings).map_err(engine)?;
        if !self.undoing && !self.restoring && previous != value {
            let repeated = match self.undo.last() {
                Some(Edit::Field {
                    name: last_name,
                    field: last_field,
                    value: stored,
                }) if last_name == name && last_field == field => Some(stored.clone()),
                _ => None,
            };
            match repeated {
                Some(stored) if stored == value => {
                    self.undo.pop();
                }
                Some(_) => {}
                None => self.push_undo(Edit::Field {
                    name: name.to_string(),
                    field: field.to_string(),
                    value: previous,
                }),
            }
        }
        self.publish_frame();
        if let Ok(index) = self.source_index(name) {
            if let Some(slot) = self.scenes[self.current].sources.get_mut(index) {
                if matches!(field, "text" | "url" | "file" | "local_file") {
                    slot.detail = value.to_string();
                }
            }
            if let Ok(json) = source.settings().and_then(|data| data.get_json()) {
                if let Some(slot) = self.scenes[self.current].sources.get_mut(index) {
                    slot.settings = json;
                }
            }
        }
        self.remember();
        Ok(())
    }

    pub(crate) fn set_source_transform(
        &mut self,
        name: &str,
        transform: SourceTransform,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        if let Some(previous) = self
            .scene_item(name)
            .ok()
            .and_then(|item| read_transform(item.as_ref()))
        {
            self.push_undo(Edit::Transform {
                name: name.to_string(),
                transform: previous,
            });
        }
        self.apply_transform(name, transform)?;
        self.publish_frame();
        self.remember();
        Ok(())
    }

    /// `phase` is 0 on press, 1 while moving, and 2 on release. Coordinates are canvas pixels.
    /// `view_w` and `view_h` are the preview size in physical pixels, used to size the handles.
    pub(crate) fn canvas_width(&self) -> u32 {
        self.canvas_width
    }

    pub(crate) fn canvas_height(&self) -> u32 {
        self.canvas_height
    }

    pub(crate) fn focus_source(&mut self, name: &str) -> u64 {
        self.finish_drag();
        self.selected = if name.is_empty() {
            None
        } else if self.source_index(name).is_ok() {
            Some(name.to_string())
        } else {
            None
        };
        self.publish_frame()
    }

    pub(crate) fn pointer(&mut self, x: f32, y: f32, phase: u8, view_w: f32, view_h: f32) {
        if let Err(err) = self.pointer_at(x, y, phase, view_w, view_h) {
            tracing::debug!(%err, "preview drag");
        }
        self.publish_frame();
    }

    fn pointer_at(
        &mut self,
        x: f32,
        y: f32,
        phase: u8,
        view_w: f32,
        view_h: f32,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        match phase {
            0 => self.begin_pointer(x, y, view_w, view_h)?,
            1 => self.move_pointer(x, y)?,
            2 => self.finish_drag(),
            _ => {}
        }
        Ok(())
    }

    fn begin_pointer(
        &mut self,
        x: f32,
        y: f32,
        view_w: f32,
        view_h: f32,
    ) -> Result<(), RuntimeError> {
        self.finish_drag();
        let handle_x = if view_w > 1.0 {
            10.0 * self.canvas_width as f32 / view_w
        } else {
            16.0
        };
        let handle_y = if view_h > 1.0 {
            10.0 * self.canvas_height as f32 / view_h
        } else {
            16.0
        };
        if let Some(name) = self.selected.clone() {
            if !self.source_locked(&name) {
                if let Some((left, top, width, height)) = self.source_rect(&name) {
                    if let Some(handle) =
                        hit_handle(x, y, left, top, width, height, handle_x, handle_y)
                    {
                        self.drag = Some(self.resize_drag(name, handle, left, top, width, height)?);
                        return Ok(());
                    }
                    if x >= left && y >= top && x <= left + width && y <= top + height {
                        self.drag = Some(self.move_drag(name, x, y, left, top, width, height)?);
                        return Ok(());
                    }
                }
            }
        }
        let Some((name, _, _, locked)) = self.hit_source(x, y) else {
            self.selected = None;
            return Ok(());
        };
        self.selected = Some(name.clone());
        if locked {
            return Ok(());
        }
        let Some((left, top, width, height)) = self.source_rect(&name) else {
            return Ok(());
        };
        self.drag = Some(self.move_drag(name, x, y, left, top, width, height)?);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn move_drag(
        &self,
        name: String,
        x: f32,
        y: f32,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
    ) -> Result<Drag, RuntimeError> {
        let item = self.scene_item(&name)?;
        let origin = read_transform(item.as_ref())
            .ok_or_else(|| RuntimeError::message("That source can't be moved."))?;
        let alignment = item
            .get_transform_info()
            .ok()
            .map(|info| info.get_alignment())
            .unwrap_or(5);
        Ok(Drag {
            name,
            origin,
            mode: DragMode::Move {
                grab_x: x - left,
                grab_y: y - top,
                width,
                height,
                alignment,
            },
        })
    }

    fn resize_drag(
        &self,
        name: String,
        handle: u8,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
    ) -> Result<Drag, RuntimeError> {
        let item = self.scene_item(&name)?;
        let origin = read_transform(item.as_ref())
            .ok_or_else(|| RuntimeError::message("That source can't be resized."))?;
        let info = item.get_transform_info().ok();
        let alignment = info.as_ref().map(|info| info.get_alignment()).unwrap_or(5);
        let bounded = info.as_ref().is_some_and(|info| {
            info.get_bounds_type()
                .is_some_and(|kind| kind != ObsBoundsType::None)
                && *info.get_bounds().x() > 1.0
                && *info.get_bounds().y() > 1.0
        });
        Ok(Drag {
            name,
            origin,
            mode: DragMode::Resize {
                handle,
                left,
                top,
                width,
                height,
                alignment,
                bounded,
            },
        })
    }

    fn move_pointer(&mut self, x: f32, y: f32) -> Result<(), RuntimeError> {
        let Some(drag) = self.drag.as_ref() else {
            return Ok(());
        };
        let name = drag.name.clone();
        let origin = drag.origin;
        match drag.mode {
            DragMode::Move {
                grab_x,
                grab_y,
                width,
                height,
                alignment,
            } => {
                let item = self.scene_item(&name)?;
                let (pos_x, pos_y) =
                    aligned_position(x - grab_x, y - grab_y, width, height, alignment);
                item.set_position(Vec2::new(pos_x, pos_y)).map_err(engine)?;
            }
            DragMode::Resize {
                handle,
                left,
                top,
                width,
                height,
                alignment,
                bounded,
            } => {
                self.apply_resize(
                    &name, &origin, handle, left, top, width, height, alignment, bounded, x, y,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_resize(
        &mut self,
        name: &str,
        origin: &SourceTransform,
        handle: u8,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        alignment: u32,
        bounded: bool,
        x: f32,
        y: f32,
    ) -> Result<(), RuntimeError> {
        let (new_left, new_top, new_width, new_height) =
            resized_box(handle, left, top, width, height, x, y);
        let (pos_x, pos_y) = aligned_position(new_left, new_top, new_width, new_height, alignment);
        let item = self.scene_item(name)?;
        if bounded {
            let info = ObsTransformInfoBuilder::new()
                .set_pos(Vec2::new(pos_x, pos_y))
                .set_bounds(Vec2::new(new_width, new_height))
                .build_with_fallback(item.as_ref())
                .map_err(engine)?;
            item.set_transform_info(&info).map_err(engine)?;
            return Ok(());
        }
        let scale_x = scaled_axis(origin.scale_x, width, new_width);
        let scale_y = scaled_axis(origin.scale_y, height, new_height);
        item.set_position(Vec2::new(pos_x, pos_y)).map_err(engine)?;
        item.set_scale(Vec2::new(scale_x, scale_y))
            .map_err(engine)?;
        Ok(())
    }

    fn hit_source(&self, x: f32, y: f32) -> Option<(String, f32, f32, bool)> {
        let slot = &self.scenes[self.current];
        let items = slot.scene.items_in_order().ok()?;
        for (index, source) in slot.sources.iter().enumerate().rev() {
            if source.kind == "audio" {
                continue;
            }
            let Some(item) = items.get(index) else {
                continue;
            };
            if !item.is_visible().unwrap_or(true) {
                continue;
            }
            let settings = live_settings(&slot.scene, &source.name).unwrap_or_default();
            let (left, top, width, height) =
                source_box(&source.kind, &settings, &source.detail, item.as_ref());
            if width < 8.0 || height < 8.0 {
                continue;
            }
            if x >= left && y >= top && x <= left + width && y <= top + height {
                return Some((
                    source.name.clone(),
                    left,
                    top,
                    item.is_locked().unwrap_or(false),
                ));
            }
        }
        None
    }

    fn source_rect(&self, name: &str) -> Option<(f32, f32, f32, f32)> {
        let index = self.source_index(name).ok()?;
        let slot = &self.scenes[self.current];
        let source = slot.sources.get(index)?;
        if source.kind == "audio" {
            return None;
        }
        let items = slot.scene.items_in_order().ok()?;
        let item = items.get(index)?;
        if !item.is_visible().unwrap_or(true) {
            return None;
        }
        let settings = live_settings(&slot.scene, name).unwrap_or_default();
        let rect = source_box(&source.kind, &settings, &source.detail, item.as_ref());
        (rect.2 >= 8.0 && rect.3 >= 8.0).then_some(rect)
    }

    fn source_locked(&self, name: &str) -> bool {
        self.scene_item(name)
            .ok()
            .and_then(|item| item.is_locked().ok())
            .unwrap_or(false)
    }

    fn publish_frame(&mut self) -> u64 {
        self.frame_token = self.frame_token.wrapping_add(1);
        let token = self.frame_token;
        let canvas_w = self.canvas_width.max(1) as f32;
        let canvas_h = self.canvas_height.max(1) as f32;
        let settled = self.drag.is_none();
        let frame = if let Some(name) = &self.selected {
            if let Some((left, top, width, height)) = self.source_rect(name) {
                PreviewFrame {
                    x: left / canvas_w,
                    y: top / canvas_h,
                    width: width / canvas_w,
                    height: height / canvas_h,
                    shown: true,
                    settled,
                    name: name.clone(),
                    token,
                }
            } else {
                PreviewFrame {
                    shown: false,
                    settled,
                    name: name.clone(),
                    token,
                    ..PreviewFrame::hidden()
                }
            }
        } else {
            PreviewFrame {
                shown: false,
                settled,
                token,
                ..PreviewFrame::hidden()
            }
        };
        if let Ok(mut slot) = self.frame.lock() {
            *slot = frame;
        }
        token
    }

    fn finish_drag(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let Some(current) = self
            .scene_item(&drag.name)
            .ok()
            .and_then(|item| read_transform(item.as_ref()))
        else {
            return;
        };
        let moved =
            (current.x - drag.origin.x).abs() > 0.5 || (current.y - drag.origin.y).abs() > 0.5;
        let scaled = (current.scale_x - drag.origin.scale_x).abs() > 0.001
            || (current.scale_y - drag.origin.scale_y).abs() > 0.001;
        let resized = match drag.mode {
            DragMode::Resize { width, height, .. } => {
                self.source_rect(&drag.name)
                    .is_some_and(|(_, _, next_w, next_h)| {
                        (next_w - width).abs() > 0.5 || (next_h - height).abs() > 0.5
                    })
            }
            DragMode::Move { .. } => false,
        };
        if !moved && !scaled && !resized {
            return;
        }
        self.push_undo(Edit::Transform {
            name: drag.name,
            transform: drag.origin,
        });
        self.remember();
    }

    pub(crate) fn add_source_filter(
        &mut self,
        name: &str,
        filter_id: &str,
    ) -> Result<String, RuntimeError> {
        self.ensure_display_scene()?;
        let source = self.scene_source(name)?;
        let source_flags = self.source_output_flags(&source)?;
        crate::delay_filter::ensure_registered(source.runtime()).map_err(engine)?;
        let (filter_type, swapped) = self.resolve_filter(source_flags, filter_id)?;
        self.reject_mismatched_filter(source_flags, filter_type.output_flags())?;
        let taken = source
            .get_active_filters()
            .map_err(engine)?
            .iter()
            .map(|pair| pair.get_inner().name().to_string())
            .collect::<Vec<_>>();
        let filter_name = unique_name(
            &filter_label(filter_type.id(), filter_type.display_name()),
            taken.iter().map(String::as_str),
        );
        let settings = if filter_type.id() == crate::delay_filter::ID {
            let mut data = self.context.data().map_err(engine)?;
            data.set_int("delay_ms", crate::delay_filter::DEFAULT_DELAY_MS)
                .map_err(engine)?;
            Some(data)
        } else {
            None
        };
        let filter = self
            .context
            .create_filter(&filter_type, filter_name.as_str(), settings)
            .map_err(engine)?;
        source.apply_filter(&filter).map_err(engine)?;
        tracing::info!(source = name, filter = %filter_name, id = filter_type.id(), "added source filter");
        self.publish_frame();
        Ok(self.filter_added_note(filter_type.id(), filter_type.display_name(), swapped))
    }

    pub(crate) fn remove_source_filter(
        &mut self,
        name: &str,
        filter_name: &str,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let source = self.scene_source(name)?;
        let filters = source.get_active_filters().map_err(engine)?;
        let filter = filters
            .iter()
            .find(|pair| pair.get_inner().name() == filter_name)
            .map(|pair| pair.get_inner())
            .ok_or_else(|| RuntimeError::message("That filter is not on this source."))?;
        if self
            .detached_filters
            .contains(&(name.to_string(), filter_name.to_string()))
        {
            return Err(RuntimeError::message("That filter is not on this source."));
        }
        let source_handle = source.__native_handle();
        let filter_handle = filter.__native_handle();
        source
            .runtime()
            .run_with_obs_result(move || unsafe {
                libobs_wrapper::sys::obs_source_filter_remove(
                    source_handle.raw_ptr_unchecked(),
                    filter_handle.raw_ptr_unchecked(),
                );
            })
            .map_err(engine)?;
        self.detached_filters
            .insert((name.to_string(), filter_name.to_string()));
        tracing::info!(source = name, filter = filter_name, "removed source filter");
        self.publish_frame();
        Ok(())
    }

    pub(crate) fn set_filter_field(
        &mut self,
        name: &str,
        filter_name: &str,
        field: &str,
        value: &str,
    ) -> Result<(), RuntimeError> {
        self.ensure_display_scene()?;
        let source = self.scene_source(name)?;
        let filters = source.get_active_filters().map_err(engine)?;
        let filter = filters
            .iter()
            .find(|pair| pair.get_inner().name() == filter_name)
            .map(|pair| pair.get_inner())
            .filter(|_| {
                !self
                    .detached_filters
                    .contains(&(name.to_string(), filter_name.to_string()))
            })
            .ok_or_else(|| RuntimeError::message("That filter is not on this source."))?;
        let id = filter.id().to_string();
        let mut settings = filter
            .settings()
            .map_err(engine)?
            .to_mutable()
            .map_err(engine)?;
        let source_type = self
            .context
            .source_type(&id)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("That filter has no property page."))?;
        let schema = source_type.settings_schema_for(&settings).map_err(engine)?;
        let kind = schema
            .property(field)
            .map(|property| property.kind.clone())
            .ok_or_else(|| RuntimeError::message("That property is not on this filter."))?;
        schema
            .set(&mut settings, field, parse_field(&kind, value)?)
            .map_err(engine)?;
        filter.update_settings(settings).map_err(engine)?;
        self.publish_frame();
        Ok(())
    }

    fn forget_filters(&mut self, names: &[String]) {
        self.detached_filters
            .retain(|(owner, _)| !names.iter().any(|name| name == owner));
    }

    fn source_output_flags(&self, source: &Arc<dyn ObsSourceTrait>) -> Result<u32, RuntimeError> {
        let id = source.id().to_string();
        self.context
            .source_type(&id)
            .map_err(engine)?
            .map(|info| info.output_flags())
            .ok_or_else(|| RuntimeError::message("That source has no type information."))
    }

    fn resolve_filter(
        &self,
        source_flags: u32,
        filter_id: &str,
    ) -> Result<(libobs_wrapper::capabilities::SourceTypeInfo, bool), RuntimeError> {
        let types = self.context.filter_types().map_err(engine)?;
        let found_id = types
            .iter()
            .find(|item| {
                item.id() == filter_id || filter_label(item.id(), item.display_name()) == filter_id
            })
            .map(|item| item.id().to_string())
            .ok_or_else(|| {
                RuntimeError::message("That filter isn't available in this OBS runtime.")
            })?;
        let wants_delay = found_id == "async_delay_filter" || found_id == crate::delay_filter::ID;
        if wants_delay && source_flags & libobs_wrapper::sys::OBS_SOURCE_VIDEO == 0 {
            return Err(RuntimeError::message(
                "Video delay holds the picture back, and this source has no video.",
            ));
        }
        let async_video = source_flags & libobs_wrapper::sys::OBS_SOURCE_ASYNC != 0;
        let resolved_id = if wants_delay && !async_video {
            crate::delay_filter::ID
        } else if wants_delay {
            "async_delay_filter"
        } else {
            found_id.as_str()
        };
        let swapped = resolved_id != found_id;
        let resolved_id = resolved_id.to_string();
        let resolved = types
            .into_iter()
            .find(|item| item.id() == resolved_id)
            .ok_or_else(|| {
                RuntimeError::message("That filter isn't available in this OBS runtime.")
            })?;
        Ok((resolved, swapped))
    }

    fn reject_mismatched_filter(
        &self,
        source_flags: u32,
        filter_flags: u32,
    ) -> Result<(), RuntimeError> {
        let video = libobs_wrapper::sys::OBS_SOURCE_VIDEO;
        let audio = libobs_wrapper::sys::OBS_SOURCE_AUDIO;
        let filter_video = filter_flags & video != 0;
        let filter_audio = filter_flags & audio != 0;
        if filter_video && !filter_audio && source_flags & video == 0 {
            return Err(RuntimeError::message(
                "That filter changes the picture, and this source has no video.",
            ));
        }
        if filter_audio && !filter_video && source_flags & audio == 0 {
            return Err(RuntimeError::message(
                "That filter changes the sound, and this source has no audio.",
            ));
        }
        Ok(())
    }

    fn filter_added_note(&self, id: &str, display: Option<&str>, swapped: bool) -> String {
        let label = filter_label(id, display);
        if id == crate::delay_filter::ID {
            let mut note = format!(
                "Added {label} at {} ms. Set the delay to 0 ms to show the picture live.",
                crate::delay_filter::DEFAULT_DELAY_MS
            );
            if swapped {
                note.push_str(" Video Delay (Async) only holds sources that deliver their own frames, so this one holds the rendered picture.");
            }
            return note;
        }
        if id == "async_delay_filter" {
            return format!("Added {label}. Set the delay above 0 ms to hold the picture back.");
        }
        format!("Added {label}.")
    }

    fn applied_filters(
        &self,
        source_name: &str,
        source: &Arc<dyn ObsSourceTrait>,
    ) -> Result<Vec<AppliedFilter>, RuntimeError> {
        let pairs = source.get_active_filters().map_err(engine)?;
        let mut filters = Vec::with_capacity(pairs.len());
        for pair in &pairs {
            let filter = pair.get_inner();
            let filter_name = filter.name().to_string();
            if self
                .detached_filters
                .contains(&(source_name.to_string(), filter_name.clone()))
            {
                continue;
            }
            let id = filter.id().to_string();
            let fields = match (
                filter.settings().and_then(|data| data.to_mutable()),
                self.context.source_type(&id),
            ) {
                (Ok(settings), Ok(Some(source_type))) => source_type
                    .settings_snapshot_for(&settings)
                    .map(|snapshot| {
                        let mut fields: Vec<_> = snapshot
                            .states()
                            .iter()
                            .filter_map(field_from_state)
                            .collect();
                        fields.sort_by_key(|field| field_rank(&field.name));
                        fields
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            filters.push(AppliedFilter {
                name: filter_name,
                id,
                fields,
            });
        }
        Ok(filters)
    }

    pub(crate) fn audio_levels(&mut self) -> Result<Vec<AudioLevel>, RuntimeError> {
        self.ensure_display_scene()?;
        self.attach_meters();
        let mut levels = Vec::new();
        if let Some(tap) = self.desktop_meter.as_mut() {
            levels.push(AudioLevel {
                name: "Desktop Audio".to_string(),
                level: tap.latest(),
            });
        }
        if let Some(tap) = self.microphone_meter.as_mut() {
            levels.push(AudioLevel {
                name: "Microphone".to_string(),
                level: tap.latest(),
            });
        }
        Ok(levels)
    }

    pub(crate) fn undo(&mut self) -> Result<(), RuntimeError> {
        let Some(edit) = self.undo.pop() else {
            return Ok(());
        };
        let inverse = self.capture_current(&edit)?;
        self.undoing = true;
        let result = self.apply_edit(edit);
        self.undoing = false;
        if result.is_ok() {
            self.redo.push(inverse);
            self.remember();
        }
        result
    }

    pub(crate) fn redo(&mut self) -> Result<(), RuntimeError> {
        let Some(edit) = self.redo.pop() else {
            return Ok(());
        };
        let inverse = self.capture_current(&edit)?;
        self.undoing = true;
        let result = self.apply_edit(edit);
        self.undoing = false;
        if result.is_ok() {
            self.undo.push(inverse);
            self.remember();
        }
        result
    }

    fn apply_settings_json(&mut self, name: &str, json: &str) -> Result<(), RuntimeError> {
        let source = self.scene_source(name)?;
        let runtime = source.runtime().clone();
        let settings = ObsData::from_json(json, runtime).map_err(engine)?;
        source.update_settings(settings).map_err(engine)?;
        if let Ok(index) = self.source_index(name) {
            if let Some(slot) = self.scenes[self.current].sources.get_mut(index) {
                slot.settings = json.to_string();
            }
        }
        Ok(())
    }

    fn apply_transform(
        &mut self,
        name: &str,
        transform: SourceTransform,
    ) -> Result<(), RuntimeError> {
        let item = self.scene_item(name)?;
        item.set_position(Vec2::new(transform.x, transform.y))
            .map_err(engine)?;
        item.set_scale(Vec2::new(
            transform.scale_x.max(0.01),
            transform.scale_y.max(0.01),
        ))
        .map_err(engine)?;
        item.set_rotation(transform.rotation).map_err(engine)?;
        item.set_crop(ObsSceneItemCrop::new(
            transform.crop_left.max(0),
            transform.crop_top.max(0),
            transform.crop_right.max(0),
            transform.crop_bottom.max(0),
        ))
        .map_err(engine)?;
        item.set_locked(transform.locked).map_err(engine)?;
        Ok(())
    }

    fn scene_source(&self, name: &str) -> Result<Arc<dyn ObsSourceTrait>, RuntimeError> {
        self.scenes[self.current]
            .scene
            .get_source(name)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message(format!("There is no source named \"{name}\".")))
    }

    fn scene_item(&self, name: &str) -> Result<Arc<dyn SceneItemTrait>, RuntimeError> {
        let index = self.source_index(name)?;
        let items = self.scenes[self.current]
            .scene
            .items_in_order()
            .map_err(engine)?;
        items
            .get(index)
            .cloned()
            .ok_or_else(|| RuntimeError::message("That source is not on the current scene."))
    }

    fn push_undo(&mut self, edit: Edit) {
        if self.undoing || self.restoring {
            return;
        }
        self.undo.push(edit);
        self.redo.clear();
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
    }

    fn capture_current(&self, edit: &Edit) -> Result<Edit, RuntimeError> {
        match edit {
            Edit::Visible { name, .. } => {
                let index = self.source_index(name)?;
                Ok(Edit::Visible {
                    name: name.clone(),
                    visible: self.scenes[self.current].sources[index].visible,
                })
            }
            Edit::Volume { name, .. } => Ok(Edit::Volume {
                name: name.clone(),
                volume: self
                    .audio_named(name)?
                    .volume()
                    .map(|level| level.multiplier())
                    .unwrap_or(1.0),
            }),
            Edit::Muted { name, .. } => Ok(Edit::Muted {
                name: name.clone(),
                muted: self.audio_named(name)?.muted().unwrap_or(false),
            }),
            Edit::Transform { name, .. } => {
                let item = self.scene_item(name)?;
                let transform = read_transform(item.as_ref())
                    .ok_or_else(|| RuntimeError::message("Couldn't read that source transform."))?;
                Ok(Edit::Transform {
                    name: name.clone(),
                    transform,
                })
            }
            Edit::Field { name, field, .. } => Ok(Edit::Field {
                name: name.clone(),
                field: field.clone(),
                value: self.current_field_value(name, field)?,
            }),
            Edit::Monitor { name, .. } => Ok(Edit::Monitor {
                name: name.clone(),
                mode: monitor_name(self.audio_named(name)?.monitoring_type().map_err(engine)?),
            }),
            Edit::Sync { name, .. } => Ok(Edit::Sync {
                name: name.clone(),
                sync_ms: sync_milliseconds(self.audio_named(name)?)?,
            }),
        }
    }

    fn apply_edit(&mut self, edit: Edit) -> Result<(), RuntimeError> {
        match edit {
            Edit::Visible { name, visible } => self.set_source_visible(&name, visible),
            Edit::Volume { name, volume } => self.set_audio_volume(&name, volume),
            Edit::Muted { name, muted } => self.set_audio_muted(&name, muted),
            Edit::Transform { name, transform } => self.apply_transform(&name, transform),
            Edit::Field { name, field, value } => self.set_source_field(&name, &field, &value),
            Edit::Monitor { name, mode } => self.set_audio_monitor(&name, &mode),
            Edit::Sync { name, sync_ms } => self.set_audio_sync(&name, sync_ms),
        }
    }

    fn current_field_value(&self, name: &str, field: &str) -> Result<String, RuntimeError> {
        let source = self.scene_source(name)?;
        let id = source.id().to_string();
        let settings = source
            .settings()
            .map_err(engine)?
            .to_mutable()
            .map_err(engine)?;
        let source_type = self
            .context
            .source_type(&id)
            .map_err(engine)?
            .ok_or_else(|| RuntimeError::message("That source has no property page."))?;
        let schema = source_type.settings_schema_for(&settings).map_err(engine)?;
        Ok(schema
            .value(&settings, field)
            .ok()
            .flatten()
            .map(|current| value_text(&current))
            .unwrap_or_default())
    }

    fn attach_meters(&mut self) {
        if self.desktop_meter.is_none() {
            if let Some(source) = self.desktop_audio.clone() {
                self.desktop_meter = LevelTap::attach(&source);
            }
        }
        if self.microphone_meter.is_none() {
            if let Some(source) = self.microphone.clone() {
                self.microphone_meter = LevelTap::attach(&source);
            }
        }
    }
}

impl LevelTap {
    fn attach(source: &ObsSourceRef) -> Option<Self> {
        let meter =
            match source.create_volume_meter(ObsFaderScale::Cubic, ObsPeakMeterType::SamplePeak) {
                Ok(meter) => meter,
                Err(err) => {
                    tracing::warn!(%err, "audio meter didn't start");
                    return None;
                }
            };
        let updates = meter.on_update();
        Some(Self {
            meter,
            updates,
            last: 0.0,
        })
    }

    fn latest(&mut self) -> f32 {
        let mut frame = None;
        while let Ok(next) = self.updates.try_recv() {
            frame = Some(next);
        }
        if let Some(frame) = frame {
            let channels = self.meter.channel_count().max(1);
            let db = frame
                .magnitude
                .into_iter()
                .take(channels)
                .fold(f32::NEG_INFINITY, f32::max);
            self.last = meter_unit(db);
        }
        self.last
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(recording) = self.recording.take() {
            if let Err(err) = recording.stop() {
                tracing::warn!(%err, "recording stop during shutdown failed");
            }
        }
        if let Some(output) = self.stream.take() {
            if let Err(err) = output.stop() {
                tracing::warn!(%err, "stream stop during shutdown failed");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn hit_handle(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    reach_x: f32,
    reach_y: f32,
) -> Option<u8> {
    let points = [
        (left, top),
        (left + width * 0.5, top),
        (left + width, top),
        (left + width, top + height * 0.5),
        (left + width, top + height),
        (left + width * 0.5, top + height),
        (left, top + height),
        (left, top + height * 0.5),
    ];
    points
        .iter()
        .position(|(px, py)| (x - px).abs() <= reach_x && (y - py).abs() <= reach_y)
        .map(|index| index as u8)
}

fn resized_box(
    handle: u8,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    x: f32,
    y: f32,
) -> (f32, f32, f32, f32) {
    let right = left + width;
    let bottom = top + height;
    let min_size = 32.0;
    let (new_left, new_right, new_top, new_bottom) = match handle {
        0 => (
            x.min(right - min_size),
            right,
            y.min(bottom - min_size),
            bottom,
        ),
        1 => (left, right, y.min(bottom - min_size), bottom),
        2 => (
            left,
            x.max(left + min_size),
            y.min(bottom - min_size),
            bottom,
        ),
        3 => (left, x.max(left + min_size), top, bottom),
        4 => (left, x.max(left + min_size), top, y.max(top + min_size)),
        5 => (left, right, top, y.max(top + min_size)),
        6 => (x.min(right - min_size), right, top, y.max(top + min_size)),
        _ => (x.min(right - min_size), right, top, bottom),
    };
    (
        new_left,
        new_top,
        (new_right - new_left).max(min_size),
        (new_bottom - new_top).max(min_size),
    )
}

fn aligned_position(left: f32, top: f32, width: f32, height: f32, alignment: u32) -> (f32, f32) {
    let x = match alignment & 3 {
        2 => left + width,
        1 => left,
        _ => left + width * 0.5,
    };
    let y = match alignment & 12 {
        8 => top + height,
        4 => top,
        _ => top + height * 0.5,
    };
    (x, y)
}

fn scaled_axis(origin: f32, start: f32, next: f32) -> f32 {
    if start.abs() < 1.0 {
        return origin;
    }
    let magnitude = (origin.abs() * (next / start)).max(0.02);
    magnitude.copysign(if origin == 0.0 { 1.0 } else { origin })
}

fn live_settings(scene: &ObsSceneRef, name: &str) -> Option<String> {
    let source = scene.get_source(name).ok()??;
    source.settings().ok()?.get_json().ok()
}

fn source_box(
    kind: &str,
    settings: &str,
    detail: &str,
    item: &dyn SceneItemTrait,
) -> (f32, f32, f32, f32) {
    if kind == "audio" {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let info = item.get_transform_info().ok();
    let Some(position) = info
        .as_ref()
        .map(|info| info.get_pos())
        .or_else(|| item.position().ok())
    else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let scale = item.scale().unwrap_or_else(|_| Vec2::new(1.0, 1.0));
    let bounds = info.as_ref().and_then(|info| {
        let sized = info
            .get_bounds_type()
            .is_some_and(|bounds| bounds != ObsBoundsType::None)
            && *info.get_bounds().x() > 1.0
            && *info.get_bounds().y() > 1.0;
        sized.then(|| info.get_bounds())
    });
    let (width, height) = if let Some(bounds) = bounds {
        (*bounds.x(), *bounds.y())
    } else {
        let (base_width, base_height) = source_extent(kind, settings, detail);
        let crop = item.crop().ok();
        let (left, top, right, bottom) = crop
            .map(|crop| (crop.left, crop.top, crop.right, crop.bottom))
            .unwrap_or((0, 0, 0, 0));
        (
            (base_width - left as f32 - right as f32).max(1.0) * scale.x().abs().max(0.01),
            (base_height - top as f32 - bottom as f32).max(1.0) * scale.y().abs().max(0.01),
        )
    };
    let alignment = info.as_ref().map(|info| info.get_alignment()).unwrap_or(5);
    let rotation = info.as_ref().map(|info| info.get_rot()).unwrap_or(0.0);
    axis_box(
        *position.x(),
        *position.y(),
        width,
        height,
        alignment,
        rotation,
    )
}

fn source_extent(kind: &str, settings: &str, detail: &str) -> (f32, f32) {
    let parsed: serde_json::Value =
        serde_json::from_str(settings).unwrap_or(serde_json::Value::Null);
    if let Some(size) = json_size(&parsed) {
        return size;
    }
    match kind {
        "text" => text_extent(&parsed, detail),
        "browser" => (800.0, 600.0),
        "webcam" => (640.0, 480.0),
        "color" | "display" | "window" | "game" | "media" | "image" => (1920.0, 1080.0),
        _ => (320.0, 240.0),
    }
}

fn json_size(value: &serde_json::Value) -> Option<(f32, f32)> {
    let width = value.get("width").and_then(serde_json::Value::as_f64);
    let height = value.get("height").and_then(serde_json::Value::as_f64);
    if let (Some(width), Some(height)) = (width, height) {
        if width > 1.0 && height > 1.0 {
            return Some((width as f32, height as f32));
        }
    }
    let pair = value
        .get("cx")
        .and_then(serde_json::Value::as_f64)
        .zip(value.get("cy").and_then(serde_json::Value::as_f64));
    if let Some((width, height)) = pair {
        if width > 1.0 && height > 1.0 {
            return Some((width as f32, height as f32));
        }
    }
    let resolution = value
        .get("resolution")
        .and_then(serde_json::Value::as_str)?;
    let (width, height) = resolution.split_once('x')?;
    let width = width.trim().parse::<f32>().ok()?;
    let height = height
        .split_whitespace()
        .next()
        .unwrap_or(height)
        .trim()
        .parse::<f32>()
        .ok()?;
    (width > 1.0 && height > 1.0).then_some((width, height))
}

fn text_extent(value: &serde_json::Value, detail: &str) -> (f32, f32) {
    let text = value
        .get("text")
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(if detail.is_empty() { "Text" } else { detail });
    let size = value
        .pointer("/font/size")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(36.0) as f32;
    let lines: Vec<&str> = text.lines().collect();
    let longest = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(1) as f32;
    (
        (longest * size * 0.62).max(48.0),
        (lines.len().max(1) as f32 * size * 1.35).max(28.0),
    )
}

fn axis_box(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    alignment: u32,
    rotation: f32,
) -> (f32, f32, f32, f32) {
    let horizontal = alignment & 3;
    let vertical = alignment & 12;
    let origin_x = if horizontal == 1 {
        0.0
    } else if horizontal == 2 {
        -width
    } else {
        -width / 2.0
    };
    let origin_y = if vertical == 4 {
        0.0
    } else if vertical == 8 {
        -height
    } else {
        -height / 2.0
    };
    let corners = [
        (origin_x, origin_y),
        (origin_x + width, origin_y),
        (origin_x + width, origin_y + height),
        (origin_x, origin_y + height),
    ];
    let radians = rotation.to_radians();
    let (sin, cos) = (radians.sin(), radians.cos());
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (px, py) in corners {
        let rx = x + px * cos - py * sin;
        let ry = y + px * sin + py * cos;
        min_x = min_x.min(rx);
        min_y = min_y.min(ry);
        max_x = max_x.max(rx);
        max_y = max_y.max(ry);
    }
    (
        min_x,
        min_y,
        (max_x - min_x).max(1.0),
        (max_y - min_y).max(1.0),
    )
}

fn read_transform(item: &dyn SceneItemTrait) -> Option<SourceTransform> {
    let position = item.position().ok()?;
    let scale = item.scale().ok()?;
    let crop = item.crop().ok()?;
    Some(SourceTransform {
        x: *position.x(),
        y: *position.y(),
        scale_x: *scale.x(),
        scale_y: *scale.y(),
        rotation: item.rotation().unwrap_or(0.0),
        crop_left: crop.left,
        crop_top: crop.top,
        crop_right: crop.right,
        crop_bottom: crop.bottom,
        locked: item.is_locked().unwrap_or(false),
    })
}

pub(crate) fn capture_titles(game: bool) -> Result<Vec<String>, RuntimeError> {
    let mut titles = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for window in platform::capture_windows(game)? {
        let title = if !window.title.is_empty() {
            window.title
        } else if game {
            window.product_name
        } else {
            String::new()
        };
        if title.is_empty() || !seen.insert(title.clone()) {
            continue;
        }
        titles.push(title);
    }
    Ok(titles)
}

fn font_json(font: &FontSetting) -> String {
    serde_json::json!({
        "face": font.face,
        "style": font.style,
        "size": font.size,
        "flags": font.flags,
    })
    .to_string()
}

fn field_from_state(state: &PropertyState) -> Option<SourceField> {
    if !state.metadata.visible || !state.metadata.enabled {
        return None;
    }
    let mut options = Vec::new();
    let mut suffix = None;
    let (kind, min, max, step) = match &state.metadata.kind {
        PropertyKind::Bool => ("bool", None, None, None),
        PropertyKind::Integer {
            min,
            max,
            step,
            suffix: unit,
            control,
        } => {
            suffix = unit.clone();
            let span = i64::from(*max) - i64::from(*min);
            let kind = if matches!(control, NumberControl::Slider) || (1..=500).contains(&span) {
                "slider"
            } else {
                "int"
            };
            let step = if *step == 0 { 1 } else { *step };
            (
                kind,
                Some(f64::from(*min)),
                Some(f64::from(*max)),
                Some(f64::from(step)),
            )
        }
        PropertyKind::Color => ("color", None, None, None),
        PropertyKind::ColorAlpha => ("color-alpha", None, None, None),
        PropertyKind::Float {
            min,
            max,
            step,
            suffix: unit,
            control,
        } => {
            suffix = unit.clone();
            let span = max - min;
            let kind = if matches!(control, NumberControl::Slider)
                || (span.is_finite() && span > 0.0 && span <= 500.0)
            {
                "slider"
            } else {
                "float"
            };
            let step = if *step == 0.0 { 0.1 } else { *step };
            (kind, Some(*min), Some(*max), Some(step))
        }
        PropertyKind::Text { text_type, .. } => {
            let kind = match text_type {
                TextType::Multiline => "textarea",
                TextType::Password => "password",
                TextType::Info => "info",
                _ if state.metadata.name == "text" => "textarea",
                _ => "text",
            };
            (kind, None, None, None)
        }
        PropertyKind::Path { .. } => ("text", None, None, None),
        PropertyKind::List { items, .. } => {
            options = items
                .iter()
                .filter_map(|item| {
                    let value = match &item.value {
                        ListValue::String(value) => value.clone(),
                        ListValue::Int(value) => value.to_string(),
                        ListValue::Float(value) => value.to_string(),
                        ListValue::Bool(value) => value.to_string(),
                        ListValue::UnknownFormat(_) => return None,
                    };
                    Some(FieldOption {
                        label: item.name.clone(),
                        value,
                    })
                })
                .collect();
            ("list", None, None, None)
        }
        PropertyKind::Font => ("font", None, None, None),
        _ => return None,
    };
    Some(SourceField {
        name: state.metadata.name.clone(),
        label: state
            .metadata
            .description
            .clone()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| state.metadata.name.clone()),
        kind: kind.to_string(),
        value: state
            .current_value
            .as_ref()
            .map(value_text)
            .unwrap_or_default(),
        min,
        max,
        step,
        suffix,
        options,
    })
}

fn field_rank(name: &str) -> u8 {
    match name {
        "text" | "file" | "url" | "local_file" => 0,
        "font" => 1,
        "color" => 2,
        "opacity" => 3,
        "outline" | "outline_size" | "outline_color" | "outline_opacity" => 4,
        _ => 9,
    }
}

fn value_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Boolean(value) => value.to_string(),
        PropertyValue::Integer(value) => value.to_string(),
        PropertyValue::Float(value) => value.to_string(),
        PropertyValue::String(value) => value.clone(),
        PropertyValue::FrameRate(value) => format!(
            "{}/{}",
            value.frame_rate.numerator, value.frame_rate.denominator
        ),
        PropertyValue::Font(font) => font_json(font),
        PropertyValue::EditableList(entries) => entries
            .iter()
            .map(|entry| entry.value.clone())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn parse_field(kind: &PropertyKind, value: &str) -> Result<PropertyValue, RuntimeError> {
    let invalid = || {
        RuntimeError::message(format!(
            "\"{value}\" isn't a valid value for that property."
        ))
    };
    match kind {
        PropertyKind::Bool => Ok(PropertyValue::Boolean(
            value == "true" || value == "1" || value.eq_ignore_ascii_case("yes"),
        )),
        PropertyKind::Integer { .. } | PropertyKind::Color | PropertyKind::ColorAlpha => Ok(
            PropertyValue::Integer(value.parse().map_err(|_| invalid())?),
        ),
        PropertyKind::Float { .. } => {
            Ok(PropertyValue::Float(value.parse().map_err(|_| invalid())?))
        }
        PropertyKind::List { format, .. } => match format {
            ListFormat::Int => Ok(PropertyValue::Integer(
                value.parse().map_err(|_| invalid())?,
            )),
            ListFormat::Float => Ok(PropertyValue::Float(value.parse().map_err(|_| invalid())?)),
            ListFormat::Bool => Ok(PropertyValue::Boolean(value == "true" || value == "1")),
            _ => Ok(PropertyValue::String(value.to_string())),
        },
        PropertyKind::Text { .. } | PropertyKind::Path { .. } => {
            Ok(PropertyValue::String(value.to_string()))
        }
        PropertyKind::Font => {
            let parsed: serde_json::Value = serde_json::from_str(value).map_err(|_| invalid())?;
            let face = parsed
                .get("face")
                .and_then(|item| item.as_str())
                .unwrap_or(platform::font_face());
            let style = parsed
                .get("style")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let size = parsed
                .get("size")
                .and_then(|item| item.as_i64())
                .unwrap_or(48)
                .clamp(8, 256);
            let flags = parsed
                .get("flags")
                .and_then(|item| item.as_u64())
                .unwrap_or(0) as u32;
            Ok(PropertyValue::Font(FontSetting {
                face: face.to_string(),
                style: style.to_string(),
                size,
                flags,
            }))
        }
        _ => Err(RuntimeError::message(
            "That property can't be edited from the inspector.",
        )),
    }
}

fn filter_label(id: &str, display: Option<&str>) -> String {
    match id {
        "gain_filter" => "Gain",
        "noise_suppress_filter" | "noise_suppress_filter_v2" => "Noise suppression",
        "noise_gate_filter" => "Noise gate",
        "compressor_filter" => "Compressor",
        "limiter_filter" => "Limiter",
        "color_filter" | "color_filter_v2" => "Color correction",
        "chroma_key_filter" | "chroma_key_filter_v2" => "Chroma key",
        "color_key_filter" | "color_key_filter_v2" => "Color key",
        "luma_key_filter" | "luma_key_filter_v2" => "Luma key",
        "crop_filter" => "Crop",
        "mask_filter" | "mask_filter_v2" => "Image mask",
        "sharpness_filter" | "sharpness_filter_v2" => "Sharpen",
        id if id == crate::delay_filter::ID => "Video Delay",
        _ => display.unwrap_or(id),
    }
    .to_string()
}

fn monitor_name(mode: AudioMonitoringType) -> String {
    match mode {
        AudioMonitoringType::None => "off",
        AudioMonitoringType::MonitorOnly => "monitor",
        AudioMonitoringType::MonitorAndOutput => "both",
    }
    .to_string()
}

fn parse_monitor(mode: &str) -> Result<AudioMonitoringType, RuntimeError> {
    match mode {
        "off" => Ok(AudioMonitoringType::None),
        "monitor" => Ok(AudioMonitoringType::MonitorOnly),
        "both" => Ok(AudioMonitoringType::MonitorAndOutput),
        _ => Err(RuntimeError::message(
            "Choose off, headphones only, or headphones and stream.",
        )),
    }
}

fn sync_milliseconds(source: &ObsSourceRef) -> Result<i32, RuntimeError> {
    let nanoseconds = source.sync_offset().map_err(engine)?.nanoseconds();
    Ok(i32::try_from(nanoseconds / 1_000_000).unwrap_or(0))
}

fn meter_unit(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

fn browser_settings(
    runtime: libobs_wrapper::runtime::ObsRuntime,
    url: &str,
) -> Result<ObsData, RuntimeError> {
    let json = serde_json::json!({
        "url": url,
        "width": 800,
        "height": 600,
        "fps": 30,
        "shutdown": true,
        "css": "body { background-color: rgba(0, 0, 0, 0); margin: 0; overflow: hidden; }"
    })
    .to_string();
    ObsData::from_json(&json, runtime).map_err(engine)
}

fn first_list_value(
    property: Option<&libobs_wrapper::capabilities::PropertyMetadata>,
) -> Option<String> {
    let property = property?;
    let PropertyKind::List { items, .. } = &property.kind else {
        return None;
    };
    items
        .iter()
        .find(|item| !item.disabled)
        .and_then(|item| match &item.value {
            ListValue::String(value) if !value.is_empty() => Some(value.clone()),
            _ => None,
        })
}

#[cfg(target_os = "linux")]
fn linux_startup_paths() -> Option<StartupPaths> {
    use std::path::PathBuf;

    let explicit = std::env::var_os("RUSTLABS_OBS_ROOT").map(PathBuf::from);
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    let profile = if directory.file_name().is_some_and(|name| name == "deps") {
        directory.parent()?.to_path_buf()
    } else {
        directory.to_path_buf()
    };
    let roots = explicit.into_iter().chain(std::iter::once(profile));

    for root in roots {
        let layout = if root.join("share/obs/libobs").is_dir() {
            Some((
                root.join("lib")
                    .join(linux_lib_triple())
                    .join("obs-plugins"),
                root.join("share/obs"),
            ))
        } else if root.join("share/libobs").is_dir() {
            // Bundled Debian/AppImage layout: /usr/lib/rustlabs-obs/{libobs.so, obs-plugins, share}
            Some((root.join("obs-plugins"), root.join("share")))
        } else if root.join("usr/local/share/obs/libobs").is_dir() {
            Some((
                root.join("usr/local/lib")
                    .join(linux_lib_triple())
                    .join("obs-plugins"),
                root.join("usr/local/share/obs"),
            ))
        } else {
            None
        };

        if let Some((plugins, data)) = layout {
            return Some(StartupPaths::new(
                ObsPath::new(&data.join("libobs").to_string_lossy()),
                // OBS plugins are flat .so files in one directory on Linux. A
                // %module% here would make libobs look for per-module folders.
                ObsPath::new(&plugins.to_string_lossy()),
                ObsPath::new(&format!("{}/%module%", data.join("obs-plugins").display())),
            ));
        }

        // Development staging created by crates/obs-runtime/build.rs.
        if root.join("data/libobs").is_dir() {
            return Some(StartupPaths::new(
                ObsPath::new(&root.join("data/libobs").to_string_lossy()),
                ObsPath::new(&root.join("obs-plugins/64bit").to_string_lossy()),
                ObsPath::new(&format!(
                    "{}/%module%",
                    root.join("data/obs-plugins").display()
                )),
            ));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_lib_triple() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64-linux-gnu",
        "arm" => "arm-linux-gnueabihf",
        _ => "x86_64-linux-gnu",
    }
}

fn collection_path() -> PathBuf {
    crate::paths::data_dir().join("studio.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedStudio {
    current: String,
    scenes: Vec<SavedScene>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedScene {
    name: String,
    sources: Vec<SavedSource>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedSource {
    name: String,
    kind: String,
    detail: String,
    visible: bool,
    #[serde(default)]
    settings: String,
    #[serde(default)]
    transform: Option<SourceTransform>,
}

fn unique_name<'a>(base: &str, taken: impl Iterator<Item = &'a str>) -> String {
    if base.is_empty() {
        return String::new();
    }
    let taken: Vec<&str> = taken.collect();
    if !taken.contains(&base) {
        return base.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base} {suffix}");
        if !taken.contains(&candidate.as_str()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf, RuntimeError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|err| {
                RuntimeError::message(format!("Couldn't resolve the output path: {err}"))
            })
    }
}
