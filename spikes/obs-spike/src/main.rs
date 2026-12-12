use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use obs_runtime::{ObsRuntime, RuntimeConfig, VideoEncoderChoice};

#[derive(Parser)]
#[command(
    name = "obs-spike",
    about = "Prove the OBS runtime before the studio UI exists"
)]
struct Cli {
    #[command(subcommand)]
    command: SpikeCommand,
}

#[derive(Subcommand)]
enum SpikeCommand {
    /// Record the primary display to an MP4 with x264.
    Record {
        #[arg(long, default_value_t = 10)]
        seconds: u64,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Stream the primary display to an RTMP server.
    Stream {
        #[arg(long, default_value = "rtmp://127.0.0.1:1935")]
        server: String,
        #[arg(long, default_value = "live")]
        key: String,
        #[arg(long, default_value_t = 8)]
        seconds: u64,
        /// Save a few seconds of the incoming stream. Requires ffmpeg on PATH.
        #[arg(long)]
        sample: Option<PathBuf>,
    },
    /// List encoders and record a short NVENC clip.
    Encoders {
        #[arg(long, default_value_t = 2)]
        seconds: u64,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Record a browser source. Pass a Streamlabs or StreamElements alert URL when you have one.
    Browser {
        #[arg(long, default_value = "https://example.com")]
        url: String,
        #[arg(long, default_value_t = 8)]
        seconds: u64,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// List game windows libobs is willing to hook.
    Windows,
    /// Record a game window whose title, product name, or executable contains this text.
    Game {
        query: String,
        #[arg(long, default_value_t = 8)]
        seconds: u64,
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,libobs=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let runtime = ObsRuntime::start(RuntimeConfig::default())
        .context("the streaming engine did not start")?;

    match cli.command {
        SpikeCommand::Record { seconds, output } => {
            let output = output.unwrap_or_else(|| default_output("record.mp4"));
            let info = runtime.record_display(&output, seconds, VideoEncoderChoice::X264)?;
            println!(
                "Recorded {} with {}",
                info.path.display(),
                info.video_encoder_id
            );
            probe(&info.path)?;
        }
        SpikeCommand::Stream {
            server,
            key,
            seconds,
            sample,
        } => {
            runtime.start_display_stream(obs_runtime::StreamSettings {
                server: &server,
                key: &key,
                video_bitrate_kbps: 4_500,
                prefer_hardware: false,
            })?;
            let playback = format!("{server}/{key}");
            println!("Streaming to {playback} for {seconds}s");
            if let Some(sample) = sample {
                if let Some(parent) = sample.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                // The publisher needs a moment before MediaMTX will serve the path.
                std::thread::sleep(std::time::Duration::from_secs(2));
                let mut saved = false;
                for _ in 0..5 {
                    let status = Command::new("ffmpeg")
                        .args([
                            "-y",
                            "-rw_timeout",
                            "5000000",
                            "-i",
                            &playback,
                            "-t",
                            "3",
                            "-c",
                            "copy",
                            &sample.to_string_lossy(),
                        ])
                        .status()
                        .context("ffmpeg is not on PATH")?;
                    if status.success() {
                        saved = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                if !saved {
                    bail!("ffmpeg could not read {playback}");
                }
                probe(&sample)?;
                println!("Saved a playback sample to {}", sample.display());
            } else {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
            }
            runtime.stop_stream()?;
            println!("Stream stopped");
        }
        SpikeCommand::Encoders { seconds, output } => {
            let caps = runtime.capabilities()?;
            println!("Encoders:");
            for encoder in &caps.encoders {
                println!(
                    "  {} ({}, codec={})",
                    encoder.id, encoder.kind, encoder.codec
                );
            }
            println!(
                "Preferred H.264: {}",
                caps.preferred_h264.as_deref().unwrap_or("none")
            );
            println!(
                "browser_source loaded: {}",
                caps.has_source("browser_source")
            );
            let (choice, check_nvenc) = if caps.nvenc_h264_ids().is_empty() {
                println!("NVENC H.264 is not available; recording with x264 instead.");
                (VideoEncoderChoice::X264, false)
            } else {
                (VideoEncoderChoice::Nvenc, true)
            };
            let output = output.unwrap_or_else(|| {
                default_output(if check_nvenc {
                    "nvenc.mp4"
                } else {
                    "software.mp4"
                })
            });
            let info = runtime.record_display(&output, seconds, choice)?;
            println!(
                "{} recording {} used {}",
                if check_nvenc { "NVENC" } else { "Software" },
                info.path.display(),
                info.video_encoder_id
            );
            if check_nvenc && !info.video_encoder_id.to_ascii_lowercase().contains("nvenc") {
                bail!(
                    "expected an NVENC encoder id, got {}",
                    info.video_encoder_id
                );
            }
            probe(&info.path)?;
        }
        SpikeCommand::Browser {
            url,
            seconds,
            output,
        } => {
            let output = output.unwrap_or_else(|| default_output("browser.mp4"));
            let info = runtime.record_browser(&url, &output, seconds, VideoEncoderChoice::X264)?;
            println!(
                "Recorded browser source {} to {} with {}",
                url,
                info.path.display(),
                info.video_encoder_id
            );
            probe(&info.path)?;
        }
        SpikeCommand::Windows => {
            let windows = runtime.game_windows()?;
            if windows.is_empty() {
                println!("No game windows are visible.");
            }
            for window in windows {
                println!(
                    "pid={} title={} product={} exe={}",
                    window.pid, window.title, window.product_name, window.executable
                );
            }
        }
        SpikeCommand::Game {
            query,
            seconds,
            output,
        } => {
            let output = output.unwrap_or_else(|| default_output("game.mp4"));
            let info = runtime.record_game(&query, &output, seconds, VideoEncoderChoice::X264)?;
            println!(
                "Recorded game \"{query}\" to {} with {}",
                info.path.display(),
                info.video_encoder_id
            );
            probe(&info.path)?;
        }
    }
    Ok(())
}

fn default_output(name: &str) -> PathBuf {
    PathBuf::from("target/spike-output").join(name)
}

fn probe(path: &Path) -> anyhow::Result<()> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,size:stream=codec_type,codec_name,width,height",
            "-of",
            "default=nw=1",
            &path.to_string_lossy(),
        ])
        .output()
        .context("ffprobe is not on PATH")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    println!("{stdout}");
    if !output.status.success() {
        bail!("ffprobe rejected {}: {stderr}", path.display());
    }
    if !stdout.contains("codec_name=h264") {
        bail!("recording has no H.264 video stream:\n{stdout}");
    }
    Ok(())
}
