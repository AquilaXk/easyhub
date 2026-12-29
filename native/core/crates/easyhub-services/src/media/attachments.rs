//! Large-file reference attachments (PDFs > 10 pages, large text, ZIP archives) and
//! 20 MB audio/video attachment validation with graceful model-switch omission.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use easyhub_fsio::ReadProof;
use serde::{Deserialize, Serialize};

// WHY: caps inline audio/video attachments at 20 MiB to fit provider transport budgets safely.
pub const MAX_MEDIA_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;
// WHY: PDFs exceeding 10 pages are attached by reference so models read bounded page ranges on demand.
pub const LARGE_PDF_PAGE_THRESHOLD: usize = 10;
// WHY: text attachments above 256 KiB are attached by reference instead of blowing context windows.
pub const LARGE_TEXT_BYTES_THRESHOLD: u64 = 256 * 1024;
// WHY: bounds one on-demand reference slice read to prevent uncontrolled memory expansion.
pub const MAX_REFERENCE_SLICE_BYTES: usize = 64 * 1024;
// WHY: default upper bound on attached audio duration (1 hour).
pub const DEFAULT_MAX_AUDIO_DURATION_SECS: f64 = 3600.0;
// WHY: default upper bound on attached video duration (10 minutes).
pub const DEFAULT_MAX_VIDEO_DURATION_SECS: f64 = 600.0;

const ALLOWED_AUDIO_MIMES: [&str; 8] = ["audio/mpeg", "audio/mp3", "audio/wav", "audio/x-wav", "audio/ogg", "audio/flac", "audio/mp4", "audio/webm"];

const ALLOWED_VIDEO_MIMES: [&str; 4] = ["video/mp4", "video/webm", "video/quicktime", "video/x-matroska"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReferenceKind {
    LargePdf { page_count: usize },
    LargeText { byte_len: u64 },
    ZipArchive { entry_count: Option<usize> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentReference {
    pub id: String,
    pub path: PathBuf,
    pub filename: String,
    pub mime: String,
    pub size_bytes: u64,
    pub reference_kind: ReferenceKind,
    pub read_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "disposition", rename_all = "camelCase")]
pub enum AttachmentDisposition {
    Inline,
    ByReference(AttachmentReference),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAttachmentMeta {
    pub id: String,
    pub path: PathBuf,
    pub filename: String,
    pub mime: String,
    pub size_bytes: u64,
    pub pdf_page_count: Option<usize>,
    pub zip_entry_count: Option<usize>,
}

/// Classifies whether a file attachment should be inlined or attached by reference for bounded
/// on-demand reading (PDFs > 10 pages, large text files, or ZIP archives).
pub fn classify_file_attachment(meta: &FileAttachmentMeta) -> AttachmentDisposition {
    let mime = meta.mime.trim().to_ascii_lowercase();
    let lower_name = meta.filename.to_ascii_lowercase();

    if mime == "application/zip" || mime == "application/x-zip-compressed" || lower_name.ends_with(".zip") {
        let count_note = meta.zip_entry_count.map_or_else(String::new, |n| format!(" ({n} entries)"));
        return AttachmentDisposition::ByReference(AttachmentReference {
            id: meta.id.clone(),
            path: meta.path.clone(),
            filename: meta.filename.clone(),
            mime,
            size_bytes: meta.size_bytes,
            reference_kind: ReferenceKind::ZipArchive { entry_count: meta.zip_entry_count },
            read_hint: format!("Attached ZIP archive '{}' by reference{count_note}; inspect entries or read bounded slices on demand.", meta.filename),
        });
    }

    if (mime == "application/pdf" || lower_name.ends_with(".pdf"))
        && let Some(pages) = meta.pdf_page_count
        && pages > LARGE_PDF_PAGE_THRESHOLD
    {
        return AttachmentDisposition::ByReference(AttachmentReference {
            id: meta.id.clone(),
            path: meta.path.clone(),
            filename: meta.filename.clone(),
            mime,
            size_bytes: meta.size_bytes,
            reference_kind: ReferenceKind::LargePdf { page_count: pages },
            read_hint: format!("Attached {pages}-page PDF '{}' by reference; read bounded page ranges on demand.", meta.filename),
        });
    }

    let is_text =
        mime.starts_with("text/") || matches!(mime.as_str(), "application/json" | "application/xml" | "application/javascript" | "application/x-ndjson");
    if is_text && meta.size_bytes > LARGE_TEXT_BYTES_THRESHOLD {
        return AttachmentDisposition::ByReference(AttachmentReference {
            id: meta.id.clone(),
            path: meta.path.clone(),
            filename: meta.filename.clone(),
            mime,
            size_bytes: meta.size_bytes,
            reference_kind: ReferenceKind::LargeText { byte_len: meta.size_bytes },
            read_hint: format!("Attached large text file '{}' ({} bytes) by reference; read bounded byte offsets on demand.", meta.filename, meta.size_bytes),
        });
    }

    AttachmentDisposition::Inline
}

/// Reads a bounded slice of an on-demand referenced file without following symlinks.
pub fn read_reference_slice<P: ReadProof>(proof: &P, path: &Path, offset: u64, requested_bytes: usize) -> Result<Vec<u8>, String> {
    let meta = easyhub_fsio::symlink_metadata(proof, path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("refusing non-regular or symlinked attachment reference".to_owned());
    }
    let capped = requested_bytes.min(MAX_REFERENCE_SLICE_BYTES);
    let mut file = easyhub_fsio::File::open(proof, path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; capped];
    let read = file.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(read);
    Ok(buf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaAttachmentKind {
    Audio,
    Video,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaAttachmentInput {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size_bytes: u64,
    pub duration_secs: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaAttachmentPolicy {
    pub max_bytes: u64,
    pub max_audio_duration_secs: f64,
    pub max_video_duration_secs: f64,
}

impl Default for MediaAttachmentPolicy {
    fn default() -> Self {
        Self {
            max_bytes: MAX_MEDIA_ATTACHMENT_BYTES,
            max_audio_duration_secs: DEFAULT_MAX_AUDIO_DURATION_SECS,
            max_video_duration_secs: DEFAULT_MAX_VIDEO_DURATION_SECS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelMediaCapabilities {
    pub model_id: String,
    pub supports_audio: bool,
    pub supports_video: bool,
    pub max_audio_bytes: u64,
    pub max_video_bytes: u64,
}

impl ModelMediaCapabilities {
    pub fn text_only(model_id: impl Into<String>) -> Self {
        Self { model_id: model_id.into(), supports_audio: false, supports_video: false, max_audio_bytes: 0, max_video_bytes: 0 }
    }

    pub fn full_multimodal(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            supports_audio: true,
            supports_video: true,
            max_audio_bytes: MAX_MEDIA_ATTACHMENT_BYTES,
            max_video_bytes: MAX_MEDIA_ATTACHMENT_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedMediaAttachment {
    pub id: String,
    pub filename: String,
    pub kind: MediaAttachmentKind,
    pub mime: String,
    pub size_bytes: u64,
    pub duration_secs: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaAttachmentError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for MediaAttachmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for MediaAttachmentError {}

fn detect_media_kind(mime: &str) -> Option<MediaAttachmentKind> {
    if ALLOWED_AUDIO_MIMES.contains(&mime) {
        Some(MediaAttachmentKind::Audio)
    } else if ALLOWED_VIDEO_MIMES.contains(&mime) {
        Some(MediaAttachmentKind::Video)
    } else {
        None
    }
}

/// Validates an audio/video attachment against the 20 MB cap, format allowlist, duration bounds,
/// and the target model's media capabilities prior to sending.
pub fn validate_media_attachment(
    input: &MediaAttachmentInput,
    capabilities: &ModelMediaCapabilities,
    policy: &MediaAttachmentPolicy,
) -> Result<ValidatedMediaAttachment, MediaAttachmentError> {
    let mime = input.mime.trim().to_ascii_lowercase();
    let kind = detect_media_kind(&mime).ok_or_else(|| MediaAttachmentError {
        code: "ATTACHMENT_UNSUPPORTED_FORMAT",
        message: format!("Unsupported media format '{}' for attachment '{}'.", input.mime, input.filename),
    })?;

    let effective_limit = policy.max_bytes.min(MAX_MEDIA_ATTACHMENT_BYTES);
    if input.size_bytes == 0 {
        return Err(MediaAttachmentError { code: "ATTACHMENT_EMPTY", message: format!("Attachment '{}' is empty.", input.filename) });
    }
    if input.size_bytes > effective_limit {
        return Err(MediaAttachmentError {
            code: "ATTACHMENT_TOO_LARGE",
            message: format!("Attachment '{}' is {} bytes, exceeding the {} byte (20 MB) media limit.", input.filename, input.size_bytes, effective_limit),
        });
    }

    if let Some(duration) = input.duration_secs {
        if !duration.is_finite() || duration < 0.0 {
            return Err(MediaAttachmentError {
                code: "ATTACHMENT_INVALID_DURATION",
                message: format!("Attachment '{}' has an invalid duration.", input.filename),
            });
        }
        let max_dur = match kind {
            MediaAttachmentKind::Audio => policy.max_audio_duration_secs,
            MediaAttachmentKind::Video => policy.max_video_duration_secs,
        };
        if duration > max_dur {
            return Err(MediaAttachmentError {
                code: "ATTACHMENT_DURATION_EXCEEDED",
                message: format!("Attachment '{}' duration ({duration:.1}s) exceeds limit ({max_dur:.1}s).", input.filename),
            });
        }
    }

    match kind {
        MediaAttachmentKind::Audio => {
            if !capabilities.supports_audio {
                return Err(MediaAttachmentError {
                    code: "MODEL_MEDIA_UNSUPPORTED",
                    message: format!("Model '{}' does not accept audio attachments.", capabilities.model_id),
                });
            }
            if capabilities.max_audio_bytes > 0 && input.size_bytes > capabilities.max_audio_bytes {
                return Err(MediaAttachmentError {
                    code: "ATTACHMENT_TOO_LARGE",
                    message: format!(
                        "Attachment '{}' exceeds model '{}' audio limit ({} bytes).",
                        input.filename, capabilities.model_id, capabilities.max_audio_bytes
                    ),
                });
            }
        }
        MediaAttachmentKind::Video => {
            if !capabilities.supports_video {
                return Err(MediaAttachmentError {
                    code: "MODEL_MEDIA_UNSUPPORTED",
                    message: format!("Model '{}' does not accept video attachments.", capabilities.model_id),
                });
            }
            if capabilities.max_video_bytes > 0 && input.size_bytes > capabilities.max_video_bytes {
                return Err(MediaAttachmentError {
                    code: "ATTACHMENT_TOO_LARGE",
                    message: format!(
                        "Attachment '{}' exceeds model '{}' video limit ({} bytes).",
                        input.filename, capabilities.model_id, capabilities.max_video_bytes
                    ),
                });
            }
        }
    }

    Ok(ValidatedMediaAttachment {
        id: input.id.clone(),
        filename: input.filename.clone(),
        kind,
        mime,
        size_bytes: input.size_bytes,
        duration_secs: input.duration_secs,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSwitchAttachmentResult {
    pub kept: Vec<ValidatedMediaAttachment>,
    pub omitted: Vec<ValidatedMediaAttachment>,
    pub notices: Vec<String>,
}

/// Filters already-attached audio/video items when switching models, cleanly omitting unsupported
/// media with an explicit user-facing notice instead of failing the turn.
pub fn filter_media_for_model_switch(attachments: &[ValidatedMediaAttachment], target: &ModelMediaCapabilities) -> ModelSwitchAttachmentResult {
    let mut kept = Vec::new();
    let mut omitted = Vec::new();
    let mut notices = Vec::new();
    for item in attachments {
        let supported = match item.kind {
            MediaAttachmentKind::Audio => target.supports_audio && (target.max_audio_bytes == 0 || item.size_bytes <= target.max_audio_bytes),
            MediaAttachmentKind::Video => target.supports_video && (target.max_video_bytes == 0 || item.size_bytes <= target.max_video_bytes),
        };
        if supported {
            kept.push(item.clone());
        } else {
            let label = match item.kind {
                MediaAttachmentKind::Audio => "audio",
                MediaAttachmentKind::Video => "video",
            };
            notices.push(format!("Omitted {label} attachment '{}' because model '{}' does not support it.", item.filename, target.model_id));
            omitted.push(item.clone());
        }
    }
    ModelSwitchAttachmentResult { kept, omitted, notices }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_pdfs_large_text_and_zips_attach_by_reference() {
        let pdf = FileAttachmentMeta {
            id: "a1".into(),
            path: PathBuf::from("/work/spec.pdf"),
            filename: "spec.pdf".into(),
            mime: "application/pdf".into(),
            size_bytes: 500_000,
            pdf_page_count: Some(25),
            zip_entry_count: None,
        };
        assert!(matches!(classify_file_attachment(&pdf), AttachmentDisposition::ByReference(_)));

        let small_pdf = FileAttachmentMeta { pdf_page_count: Some(10), ..pdf };
        assert_eq!(classify_file_attachment(&small_pdf), AttachmentDisposition::Inline);

        let zip_meta = FileAttachmentMeta {
            id: "a2".into(),
            path: PathBuf::from("/work/bundle.zip"),
            filename: "bundle.zip".into(),
            mime: "application/zip".into(),
            size_bytes: 1_024,
            pdf_page_count: None,
            zip_entry_count: Some(12),
        };
        assert!(matches!(classify_file_attachment(&zip_meta), AttachmentDisposition::ByReference(_)));

        let large_txt = FileAttachmentMeta {
            id: "a3".into(),
            path: PathBuf::from("/work/huge.log"),
            filename: "huge.log".into(),
            mime: "text/plain".into(),
            size_bytes: LARGE_TEXT_BYTES_THRESHOLD + 1,
            pdf_page_count: None,
            zip_entry_count: None,
        };
        assert!(matches!(classify_file_attachment(&large_txt), AttachmentDisposition::ByReference(_)));
    }

    #[test]
    fn enforces_20mb_audio_video_gating_and_omits_cleanly_on_model_switch() {
        let policy = MediaAttachmentPolicy::default();
        let full = ModelMediaCapabilities::full_multimodal("gemini-pro");
        let text_only = ModelMediaCapabilities::text_only("text-model");

        let ok_audio = MediaAttachmentInput {
            id: "m1".into(),
            filename: "memo.mp3".into(),
            mime: "audio/mpeg".into(),
            size_bytes: MAX_MEDIA_ATTACHMENT_BYTES,
            duration_secs: Some(45.0),
        };
        let validated = validate_media_attachment(&ok_audio, &full, &policy).unwrap();
        assert_eq!(validated.kind, MediaAttachmentKind::Audio);

        let too_big = MediaAttachmentInput { size_bytes: MAX_MEDIA_ATTACHMENT_BYTES + 1, ..ok_audio.clone() };
        assert_eq!(validate_media_attachment(&too_big, &full, &policy).unwrap_err().code, "ATTACHMENT_TOO_LARGE");

        let bad_fmt = MediaAttachmentInput { mime: "video/x-msvideo".into(), ..ok_audio.clone() };
        assert_eq!(validate_media_attachment(&bad_fmt, &full, &policy).unwrap_err().code, "ATTACHMENT_UNSUPPORTED_FORMAT");

        let over_dur =
            MediaAttachmentInput { filename: "clip.mp4".into(), mime: "video/mp4".into(), size_bytes: 1_000_000, duration_secs: Some(900.0), ..ok_audio };
        assert_eq!(validate_media_attachment(&over_dur, &full, &policy).unwrap_err().code, "ATTACHMENT_DURATION_EXCEEDED");

        let switched = filter_media_for_model_switch(&[validated], &text_only);
        assert!(switched.kept.is_empty());
        assert_eq!(switched.omitted.len(), 1);
        assert!(switched.notices[0].contains("Omitted audio attachment 'memo.mp3'"));
    }
}
