use std::path::PathBuf;

/// Which video encoder a recording or stream should use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoEncoderChoice {
    /// Software H.264. This is the predictable choice for tests.
    X264,
    /// NVIDIA NVENC H.264, with no software fallback.
    Nvenc,
    /// Hardware when the installed OBS runtime has it, otherwise software.
    Auto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderInfo {
    pub id: String,
    pub kind: String,
    pub codec: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilitiesSnapshot {
    pub encoders: Vec<EncoderInfo>,
    pub source_ids: Vec<String>,
    pub preferred_h264: Option<String>,
}

impl CapabilitiesSnapshot {
    pub fn has_source(&self, id: &str) -> bool {
        self.source_ids.iter().any(|source| source == id)
    }

    pub fn nvenc_h264_ids(&self) -> Vec<&str> {
        self.encoders
            .iter()
            .filter(|encoder| {
                encoder.id.to_ascii_lowercase().contains("nvenc")
                    && encoder.codec.to_ascii_lowercase().contains("h264")
            })
            .map(|encoder| encoder.id.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingInfo {
    pub path: PathBuf,
    pub video_encoder_id: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioSource {
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
    /// Top-left of the drawn box, in canvas pixels.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioChannel {
    pub name: String,
    pub muted: bool,
    pub volume: f32,
    /// `off`, `monitor` (headphones only), or `both`.
    pub monitor: String,
    pub sync_ms: i32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldOption {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceField {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub value: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub suffix: Option<String>,
    pub options: Vec<FieldOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceTransform {
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation: f32,
    pub crop_left: i32,
    pub crop_top: i32,
    pub crop_right: i32,
    pub crop_bottom: i32,
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedFilter {
    pub name: String,
    pub id: String,
    pub fields: Vec<SourceField>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInspector {
    pub name: String,
    pub kind: String,
    pub transform: Option<SourceTransform>,
    pub fields: Vec<SourceField>,
    pub filters: Vec<AppliedFilter>,
    pub available_filters: Vec<FilterChoice>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioLevel {
    pub name: String,
    pub level: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioHealth {
    pub reconnecting: bool,
    pub dropped_frames: u64,
    pub output_frames: u64,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioSnapshot {
    pub scenes: Vec<String>,
    pub scene_name: String,
    pub program_scene: String,
    pub studio_mode: bool,
    pub sources: Vec<StudioSource>,
    pub audio: Vec<AudioChannel>,
    pub recording: bool,
    pub streaming: bool,
    pub recording_path: Option<String>,
    pub canvas_width: u32,
    pub canvas_height: u32,
}

/// The selection rectangle drawn over the preview. Coordinates are fractions of the canvas.
#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub shown: bool,
    pub settled: bool,
    pub name: String,
    pub token: u64,
}

impl PreviewFrame {
    pub fn hidden() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            shown: false,
            settled: true,
            name: String::new(),
            token: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameWindow {
    pub title: String,
    pub product_name: String,
    pub executable: String,
    pub pid: u32,
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub module_config_dir: PathBuf,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        let module_config_dir = crate::paths::data_dir().join("obs-modules");
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            module_config_dir,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSettings<'a> {
    pub server: &'a str,
    pub key: &'a str,
    pub video_bitrate_kbps: u32,
    pub prefer_hardware: bool,
}
