//! Clean-room MIT-compatible Voice Activity Detection (VAD) pre-filter for dictation takes.
//! Supports the Silero VAD ONNX model (MIT) when a local model path is configured and present,
//! and falls back to a bounded frame energy + zero-crossing rate (ZCR) detector so unit tests
//! and offline hosts work deterministically without external network downloads.

use std::path::Path;

use easyhub_fsio::ReadProof;
use serde::{Deserialize, Serialize};

// WHY: caps WAV bytes read into memory for VAD pre-filtering to prevent memory exhaustion on hostile inputs.
pub const MAX_VAD_WAV_BYTES: usize = 32 * 1024 * 1024;
// WHY: 32 ms window at 16 kHz matches Silero VAD v5's 512-sample frame size.
const VAD_FRAME_SAMPLES: usize = 512;
// WHY: minimum RMS amplitude (normalized 0.0..=1.0) required for a frame to be considered vocal energy.
const DEFAULT_MIN_FRAME_RMS: f32 = 0.015;
// WHY: speech occupies low-to-mid zero-crossing rates; pure high-frequency hiss exceeds this ceiling.
const DEFAULT_MAX_SPEECH_ZCR: f32 = 0.45;
// WHY: minimum contiguous or cumulative speech duration (in frames, ~96 ms at 512 samples/16 kHz) to keep a take.
const DEFAULT_MIN_SPEECH_FRAMES: usize = 3;
// WHY: probability threshold for Silero VAD ONNX speech classification.
const DEFAULT_SILERO_THRESHOLD: f32 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VadEngineKind {
    SileroOnnx,
    EnergyZcrFallback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VadConfig {
    pub enabled: bool,
    pub min_frame_rms: f32,
    pub max_speech_zcr: f32,
    pub min_speech_frames: usize,
    pub silero_threshold: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_frame_rms: DEFAULT_MIN_FRAME_RMS,
            max_speech_zcr: DEFAULT_MAX_SPEECH_ZCR,
            min_speech_frames: DEFAULT_MIN_SPEECH_FRAMES,
            silero_threshold: DEFAULT_SILERO_THRESHOLD,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VadDecision {
    pub has_speech: bool,
    pub speech_ratio: f32,
    pub peak_rms: f32,
    pub active_frames: usize,
    pub total_frames: usize,
    pub engine: VadEngineKind,
}

/// Extracts mono normalized PCM samples (`-1.0..=1.0`) and sample rate from a 16-bit PCM WAV buffer.
pub fn decode_pcm16_wav(wav: &[u8]) -> Option<(u32, Vec<f32>)> {
    if wav.len() < 44 || wav.len() > MAX_VAD_WAV_BYTES || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut sample_rate = 0u32;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let size = u32::from_le_bytes(wav[offset + 4..offset + 8].try_into().ok()?) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start.checked_add(size)?.min(wav.len());
        if id == b"fmt " && size >= 16 {
            let fmt = &wav[payload_start..payload_end];
            let audio_format = u16::from_le_bytes(fmt[0..2].try_into().ok()?);
            if audio_format != 1 {
                return None;
            }
            channels = u16::from_le_bytes(fmt[2..4].try_into().ok()?).max(1);
            sample_rate = u32::from_le_bytes(fmt[4..8].try_into().ok()?);
            bits_per_sample = u16::from_le_bytes(fmt[14..16].try_into().ok()?);
        } else if id == b"data" {
            if bits_per_sample != 16 || sample_rate == 0 {
                return None;
            }
            let data = &wav[payload_start..payload_end];
            let frame_bytes = usize::from(channels) * 2;
            let num_frames = data.len() / frame_bytes;
            let mut mono = Vec::with_capacity(num_frames);
            for frame in data.chunks_exact(frame_bytes) {
                let mut acc = 0.0f32;
                for ch in 0..usize::from(channels) {
                    let s = i16::from_le_bytes([frame[ch * 2], frame[ch * 2 + 1]]);
                    acc += f32::from(s) / 32768.0;
                }
                mono.push(acc / f32::from(channels));
            }
            return Some((sample_rate, mono));
        }
        offset = payload_start.checked_add(size)?.checked_add(size % 2)?;
    }
    None
}

/// Runs energy + zero-crossing rate (ZCR) voice activity detection over normalized PCM samples.
pub fn detect_speech_energy_zcr(samples: &[f32], config: &VadConfig) -> VadDecision {
    let Some(first_nonzero) = samples.iter().position(|&s| s != 0.0) else {
        return VadDecision {
            has_speech: false,
            speech_ratio: 0.0,
            peak_rms: 0.0,
            active_frames: 0,
            total_frames: samples.len().div_ceil(VAD_FRAME_SAMPLES),
            engine: VadEngineKind::EnergyZcrFallback,
        };
    };
    let tail = &samples[first_nonzero..];
    // Sub-frame non-zero audio (< 32 ms at 16 kHz) cannot fill a single VAD analysis window;
    // fail open rather than dropping ultra-short takes or synthetic test stubs.
    if tail.len() < VAD_FRAME_SAMPLES {
        let rms = (tail.iter().map(|&s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        return VadDecision { has_speech: true, speech_ratio: 1.0, peak_rms: rms, active_frames: 1, total_frames: 1, engine: VadEngineKind::EnergyZcrFallback };
    }

    let mut total_frames = 0usize;
    let mut active_frames = 0usize;
    let mut peak_rms = 0.0f32;

    for frame in samples.chunks(VAD_FRAME_SAMPLES) {
        if frame.is_empty() {
            continue;
        }
        total_frames += 1;
        let energy: f32 = frame.iter().map(|&s| s * s).sum();
        let rms = (energy / frame.len() as f32).sqrt();
        if rms > peak_rms {
            peak_rms = rms;
        }
        let mut crossings = 0usize;
        for pair in frame.windows(2) {
            if (pair[0] >= 0.0 && pair[1] < 0.0) || (pair[0] < 0.0 && pair[1] >= 0.0) {
                crossings += 1;
            }
        }
        let zcr = if frame.len() > 1 { crossings as f32 / (frame.len() - 1) as f32 } else { 0.0 };
        if rms >= config.min_frame_rms && zcr <= config.max_speech_zcr {
            active_frames += 1;
        }
    }

    let speech_ratio = if total_frames == 0 { 0.0 } else { active_frames as f32 / total_frames as f32 };
    let required_frames = config.min_speech_frames.min(total_frames.max(1));
    let has_speech = active_frames >= required_frames;
    VadDecision { has_speech, speech_ratio, peak_rms, active_frames, total_frames, engine: VadEngineKind::EnergyZcrFallback }
}

/// Attempts Silero VAD ONNX inference when `silero_model_path` is provided and loadable by ONNX Runtime,
/// falling back cleanly to [`detect_speech_energy_zcr`] when the ONNX runtime or model is absent.
pub fn detect_speech_wav<P: ReadProof>(proof: &P, wav_path: &Path, silero_model_path: Option<&Path>, config: &VadConfig) -> Result<VadDecision, String> {
    if !config.enabled {
        return Ok(VadDecision {
            has_speech: true,
            speech_ratio: 1.0,
            peak_rms: 1.0,
            active_frames: 1,
            total_frames: 1,
            engine: VadEngineKind::EnergyZcrFallback,
        });
    }
    let meta = easyhub_fsio::symlink_metadata(proof, wav_path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || meta.len() as usize > MAX_VAD_WAV_BYTES {
        return Err("refusing oversized or symlinked WAV file for VAD".to_owned());
    }
    let bytes = easyhub_fsio::read(proof, wav_path).map_err(|e| e.to_string())?;
    let Some((sample_rate, samples)) = decode_pcm16_wav(&bytes) else {
        // Non-PCM16 or unparseable WAV container: fail open to Whisper rather than dropping valid speech.
        return Ok(VadDecision {
            has_speech: true,
            speech_ratio: 1.0,
            peak_rms: 0.0,
            active_frames: 0,
            total_frames: 0,
            engine: VadEngineKind::EnergyZcrFallback,
        });
    };

    if let Some(model_path) = silero_model_path
        && easyhub_fsio::exists(proof, model_path).unwrap_or(false)
        && let Some(decision) = try_silero_onnx(proof, model_path, sample_rate, &samples, config)
    {
        return Ok(decision);
    }

    Ok(detect_speech_energy_zcr(&samples, config))
}

fn try_silero_onnx<P: ReadProof>(proof: &P, model_path: &Path, sample_rate: u32, samples: &[f32], config: &VadConfig) -> Option<VadDecision> {
    // Silero VAD expects 16 kHz (512-sample chunks) or 8 kHz (256-sample chunks).
    let chunk_size = match sample_rate {
        16_000 => 512usize,
        8_000 => 256usize,
        _ => return None,
    };
    let model_bytes = easyhub_fsio::read(proof, model_path).ok()?;
    let env = ort::init().with_name("easyhub-silero-vad").build().ok()?;
    let mut session = ort::session::Session::builder(&env).ok()?.commit_from_memory(&model_bytes).ok()?;

    // Silero VAD v5 state tensor shape: [2, 1, 128]
    let mut state = vec![0.0f32; 2 * 128];
    let mut active_frames = 0usize;
    let mut total_frames = 0usize;
    let mut peak_rms = 0.0f32;

    for chunk in samples.chunks_exact(chunk_size) {
        total_frames += 1;
        let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
        if rms > peak_rms {
            peak_rms = rms;
        }
        let input_tensor = ort::value::Tensor::from_array(([1usize, chunk_size], chunk.to_vec())).ok()?;
        let state_tensor = ort::value::Tensor::from_array(([2usize, 1usize, 128usize], state.clone())).ok()?;
        let sr_tensor = ort::value::Tensor::from_array(([1usize], vec![i64::from(sample_rate)])).ok()?;
        let outputs = session.run(ort::inputs!["input" => input_tensor, "state" => state_tensor, "sr" => sr_tensor]).ok()?;
        let (_, prob_slice) = outputs.get("output")?.try_extract_tensor::<f32>().ok()?;
        if prob_slice.first().copied().unwrap_or(0.0) >= config.silero_threshold {
            active_frames += 1;
        }
        if let Some(next_state) = outputs.get("stateN")
            && let Ok((_, next_slice)) = next_state.try_extract_tensor::<f32>()
            && next_slice.len() == state.len()
        {
            state.copy_from_slice(next_slice);
        }
    }

    let speech_ratio = if total_frames == 0 { 0.0 } else { active_frames as f32 / total_frames as f32 };
    let required = config.min_speech_frames.min(total_frames.max(1));
    Some(VadDecision { has_speech: active_frames >= required, speech_ratio, peak_rms, active_frames, total_frames, engine: VadEngineKind::SileroOnnx })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_wav(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data_len).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(sample_rate.to_le_bytes());
        w.extend((sample_rate * 2).to_le_bytes());
        w.extend(2u16.to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend(b"data");
        w.extend(data_len.to_le_bytes());
        for &s in samples {
            w.extend(s.to_le_bytes());
        }
        w
    }

    #[test]
    fn drops_silent_takes_and_keeps_voiced_speech_takes() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;

        // 0.5s of silence at 16 kHz
        let silence_wav = dir.path().join("silence.wav");
        easyhub_fsio::write(proof, &silence_wav, make_wav(16_000, &vec![0i16; 8_000])).unwrap();
        let silent = detect_speech_wav(proof, &silence_wav, None, &VadConfig::default()).unwrap();
        assert!(!silent.has_speech);
        assert_eq!(silent.active_frames, 0);
        assert_eq!(silent.engine, VadEngineKind::EnergyZcrFallback);

        // 0.5s of 220 Hz voiced speech-band sine wave at 16 kHz
        let voiced: Vec<i16> = (0..8_000)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                ((2.0 * std::f32::consts::PI * 220.0 * t).sin() * 12_000.0) as i16
            })
            .collect();
        let speech_wav = dir.path().join("speech.wav");
        easyhub_fsio::write(proof, &speech_wav, make_wav(16_000, &voiced)).unwrap();
        let spoken = detect_speech_wav(proof, &speech_wav, None, &VadConfig::default()).unwrap();
        assert!(spoken.has_speech);
        assert!(spoken.active_frames >= DEFAULT_MIN_SPEECH_FRAMES);
        assert!(spoken.speech_ratio > 0.8);
    }

    #[test]
    fn drops_high_frequency_static_noise_exceeding_speech_zcr() {
        // Alternating +/- samples represent Nyquist static (ZCR = 1.0 > 0.45), not human speech.
        let noise: Vec<f32> = (0..4_096).map(|i| if i % 2 == 0 { 0.2 } else { -0.2 }).collect();
        let decision = detect_speech_energy_zcr(&noise, &VadConfig::default());
        assert!(!decision.has_speech);
    }
}
