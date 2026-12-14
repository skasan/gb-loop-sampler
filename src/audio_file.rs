// Multi-format audio loading via Symphonia (pure Rust).
//
// v2.1.0: replaces the WAV-only hound loader. Supported extensions are
// wav / mp3 / flac / aif / aiff / ogg (Vorbis) / m4a (AAC, ALAC); the
// container/codec is probed from the file contents, so the extension
// list below is only the UI-facing accept set (file browser + drag &
// drop share it via `is_supported_audio`). Decoding is fully error-
// handled: an unsupported or broken file returns an Err with a Japanese
// message, never a panic.
use anyhow::{Context, Result};
use std::fs::File;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Extensions accepted by the file browser and drag & drop.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "aif", "aiff", "ogg", "m4a"];

/// True if `path` has one of the supported audio extensions
/// (case-insensitive). Shared by the file browser filter and the
/// drag & drop handler so the two never drift apart.
pub fn is_supported_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .map(|x| SUPPORTED_EXTENSIONS.iter().any(|e| x.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

pub struct SampleData {
    pub frames: Vec<[f32; 2]>,
    pub sample_rate: f32,
    pub name: String,
    pub path: String,
}

pub fn load_sample(path: &Path) -> Result<SampleData> {
    let file = File::open(path)
        .with_context(|| format!("音声として開けませんでした: {}", path.display()))?;

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|x| x.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .with_context(|| format!("音声として開けませんでした: {}", path.display()))?
        .format;

    // First real audio track.
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("音声トラックが見つかりませんでした: {}", path.display()))?;
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .with_context(|| format!("対応していないコーデックです: {}", path.display()))?;

    let mut frames: Vec<[f32; 2]> = Vec::new();
    let mut sample_rate: f32 = 0.0;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            // End of stream (or an unreadable tail): stop decoding and
            // keep what we have; emptiness is checked below.
            Err(SymphoniaError::IoError(_)) => break,
            Err(e) => {
                return Err(anyhow::anyhow!("読み取りエラー: {}", e));
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // A single bad packet must not lose the whole file.
            Err(_) => continue,
        };
        if sample_rate <= 0.0 {
            sample_rate = decoded.spec().rate as f32;
        }
        let channels = decoded.spec().channels.count().max(1);
        // Convert this packet to interleaved f32 (fresh buffer per
        // packet: packet sizes can vary, e.g. MP3 priming frames).
        let mut sample_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        sample_buf.copy_interleaved_ref(decoded);
        let samples = sample_buf.samples();
        for frame in samples.chunks_exact(channels) {
            if frame.len() >= 2 {
                frames.push([frame[0], frame[1]]);
            } else if frame.len() == 1 {
                frames.push([frame[0], frame[0]]);
            }
        }
    }

    anyhow::ensure!(sample_rate > 0.0, "サンプルレートが分かりませんでした");
    anyhow::ensure!(!frames.is_empty(), "音声データが空です");
    Ok(SampleData {
        frames,
        sample_rate,
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sample".into()),
        path: path.to_string_lossy().into_owned(),
    })
}
