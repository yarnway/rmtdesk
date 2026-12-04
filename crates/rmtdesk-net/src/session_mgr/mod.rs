mod clipboard;
mod display;
mod handshake;
mod host;
mod host_media;
mod viewer;
mod viewer_upload;

use rmtdesk_proto::session::QualityPreset;

pub use crate::viewer_media::DecodedVideoFrame;
pub use display::{AudioSource, CaptureSource};
pub use host::{
    run_host_session, HostConsentDecision, HostConsentRequest, HostControlCmd, HostEvent,
    HostSessionConfig, HostSessionStats,
};
pub use viewer::{
    start_viewer_session, start_viewer_session_with_audio, ViewerAudioOptions, ViewerCmd,
    ViewerConnectStage, ViewerHandle, ViewerPhase, ViewerStats,
};

pub fn local_video_quality(quality: QualityPreset) -> QualityPreset {
    // The Windows 7 Media Foundation H.264 decoder only supports up to 1080p.
    if cfg!(target_vendor = "win7")
        && !matches!(quality, QualityPreset::Balanced | QualityPreset::Fast)
    {
        QualityPreset::Balanced
    } else {
        quality
    }
}
