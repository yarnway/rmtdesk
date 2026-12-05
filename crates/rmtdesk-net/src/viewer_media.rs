use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rmtdesk_ffi::{audio::AudioPlayer, codec::H264Decoder, FfiError};
use rmtdesk_proto::audio::decode_stereo_adpcm;
use tokio::sync::{oneshot, watch};
use tracing::{debug, warn};

use crate::NetError;

#[derive(Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub seq: u32,
    pub decode_ms: f32,
    pub pipeline_ms: f32,
}

struct EncodedVideoFrame {
    seq: u32,
    timestamp_ms: u64,
    data: Vec<u8>,
    queued_at: Instant,
}

#[derive(Default)]
struct VideoTimeline {
    previous: Option<(u64, Instant)>,
    elapsed: Duration,
}

impl VideoTimeline {
    fn timestamp_100ns(&mut self, peer_ms: u64, queued_at: Instant) -> i64 {
        if let Some((previous_ms, previous_at)) = self.previous.replace((peer_ms, queued_at)) {
            let local_gap = queued_at.saturating_duration_since(previous_at);
            // Older hosts use their wall clock for frame timestamps. Preserve ordinary
            // capture spacing, but recover from backward steps and abrupt forward jumps.
            let gap = peer_ms
                .checked_sub(previous_ms)
                .filter(|&ms| ms != 0)
                .map(Duration::from_millis)
                .filter(|&gap| gap <= local_gap.saturating_add(Duration::from_secs(1)))
                .unwrap_or_else(|| local_gap.max(Duration::from_millis(1)));
            self.elapsed = self.elapsed.saturating_add(gap);
        }
        i64::try_from(self.elapsed.as_nanos() / 100).unwrap_or(i64::MAX)
    }
}

pub(crate) struct ViewerMedia {
    video_tx: SyncSender<EncodedVideoFrame>,
    video_thread: JoinHandle<()>,
    decode_error: Arc<AtomicBool>,
    decoded_frames: Arc<AtomicU32>,
    audio: Option<(SyncSender<Vec<u8>>, JoinHandle<()>)>,
}

impl ViewerMedia {
    pub(crate) async fn start(
        frame_tx: watch::Sender<Option<DecodedVideoFrame>>,
        audio_settings: Option<(Arc<AtomicBool>, Arc<AtomicU32>)>,
    ) -> Result<Self, NetError> {
        let (video_tx, video_rx) = mpsc::sync_channel::<EncodedVideoFrame>(4);
        let decode_error = Arc::new(AtomicBool::new(false));
        let decoder_status = Arc::clone(&decode_error);
        let decoded_frames = Arc::new(AtomicU32::new(0));
        let decoder_count = Arc::clone(&decoded_frames);
        let (ready_tx, ready_rx) = oneshot::channel();
        let video_thread = thread::Builder::new()
            .name("rmtdesk-viewer-decode".into())
            .spawn(move || {
                let mut decoder = match H264Decoder::new() {
                    Ok(decoder) => decoder,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                let mut timeline = VideoTimeline::default();
                while let Ok(frame) = video_rx.recv() {
                    let started_at = Instant::now();
                    let timestamp = timeline.timestamp_100ns(frame.timestamp_ms, frame.queued_at);
                    match decoder.decode_rgba(&frame.data, timestamp) {
                        Ok(decoded) => {
                            if frame_tx.receiver_count() == 0 {
                                break;
                            }
                            let decode_ms = started_at.elapsed().as_secs_f32() * 1000.0;
                            let _ = frame_tx.send(Some(DecodedVideoFrame {
                                width: decoded.width,
                                height: decoded.height,
                                rgba: Arc::new(decoded.rgba.to_vec()),
                                seq: frame.seq,
                                decode_ms,
                                pipeline_ms: frame.queued_at.elapsed().as_secs_f32() * 1000.0,
                            }));
                            decoder_count.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(FfiError::NeedMoreInput) => {}
                        Err(error) => {
                            if !decoder_status.swap(true, Ordering::Relaxed) {
                                debug!(seq = frame.seq, %error, "H.264 decode error");
                            }
                        }
                    }
                }
            })?;
        ready_rx
            .await
            .map_err(|_| NetError::Closed("H.264 解码线程已结束".into()))??;

        let audio = audio_settings.and_then(|(muted, volume)| {
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(8);
            match thread::Builder::new()
                .name("rmtdesk-viewer-audio".into())
                .spawn(move || play_audio(rx, muted, volume))
            {
                Ok(handle) => Some((tx, handle)),
                Err(error) => {
                    warn!(%error, "audio playback thread could not start");
                    None
                }
            }
        });
        Ok(Self {
            video_tx,
            video_thread,
            decode_error,
            decoded_frames,
            audio,
        })
    }

    pub(crate) fn take_decode_error(&self) -> bool {
        self.decode_error.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn take_decoded_frames(&self) -> u32 {
        self.decoded_frames.swap(0, Ordering::Relaxed)
    }

    /// A full queue drops a frame. The session requests a fresh keyframe before decoding resumes.
    pub(crate) fn queue_video(
        &self,
        seq: u32,
        timestamp_ms: u64,
        data: Vec<u8>,
    ) -> Result<bool, NetError> {
        match self.video_tx.try_send(EncodedVideoFrame {
            seq,
            timestamp_ms,
            data,
            queued_at: Instant::now(),
        }) {
            Ok(()) => Ok(true),
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Disconnected(_)) => {
                Err(NetError::Closed("H.264 解码线程已结束".into()))
            }
        }
    }

    pub(crate) fn queue_audio(&self, data: Vec<u8>) {
        if let Some((tx, _)) = &self.audio {
            let _ = tx.try_send(data);
        }
    }

    pub(crate) async fn shutdown(self) {
        drop(self.video_tx);
        let video_thread = self.video_thread;
        let audio_thread = self.audio.map(|(tx, handle)| {
            drop(tx);
            handle
        });
        let _ = tokio::task::spawn_blocking(move || {
            let _ = video_thread.join();
            if let Some(handle) = audio_thread {
                let _ = handle.join();
            }
        })
        .await;
    }
}

fn play_audio(rx: mpsc::Receiver<Vec<u8>>, muted: Arc<AtomicBool>, volume: Arc<AtomicU32>) {
    let mut player = None;
    let mut retry_at = Instant::now();
    while let Ok(adpcm) = rx.recv() {
        if muted.load(Ordering::Relaxed) {
            continue;
        }
        if player.is_none() && Instant::now() >= retry_at {
            player = AudioPlayer::new().ok();
            retry_at = Instant::now() + Duration::from_secs(1);
        }
        if let Some(output) = &mut player {
            let pcm = decode_stereo_adpcm(&adpcm);
            let gain = f32::from_bits(volume.load(Ordering::Relaxed));
            if !pcm.is_empty() && output.write_frames(&pcm, gain).is_err() {
                player = None;
                retry_at = Instant::now() + Duration::from_secs(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_timeline_recovers_from_a_legacy_hosts_clock_adjustments() {
        let start = Instant::now();
        let mut timeline = VideoTimeline::default();
        let mut pts = |peer_ms, queued_ms| {
            timeline.timestamp_100ns(peer_ms, start + Duration::from_millis(queued_ms)) / 10_000
        };
        let epoch = 1_800_000_000_000;
        assert_eq!(pts(epoch, 0), 0);
        assert_eq!(pts(epoch + 16, 20), 16);
        assert_eq!(pts(epoch - 3_600_000, 40), 36);
        assert_eq!(pts(epoch + 7_200_000, 60), 56);
        assert_eq!(pts(epoch + 7_200_016, 80), 72);
        assert_eq!(pts(epoch + 7_200_016, 80), 73);
        assert_eq!(pts(epoch + 7_203_016, 3_080), 3_073);
    }
}
