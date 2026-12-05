use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

use rmtdesk_ffi::audio::{
    AudioCapturer, AUDIO_CHANNELS, AUDIO_FRAME_SAMPLES_PER_CH, AUDIO_SAMPLE_RATE,
};
use rmtdesk_ffi::capture::DesktopCapturer;
use rmtdesk_ffi::codec::H264Encoder;
use rmtdesk_ffi::input::InputInjector;
use rmtdesk_ffi::FfiError;
use rmtdesk_proto::audio::{encode_stereo_adpcm, is_silent_pcm};
use rmtdesk_proto::now_ms;
use rmtdesk_proto::session::{MonitorInfo, QualityPreset, SessionMsg, VideoCodec};

use crate::NetError;

use super::display::{
    draw_synthetic_frame, enumerate_source_monitors, resolve_monitor_rect, AudioSource,
    CaptureSource,
};

pub(super) enum CaptureThreadCmd {
    SetQuality { tier: QualityPreset, bitrate: u32 },
    SetBitrate(u32),
    SwitchMonitor(u32),
    ForceKeyframe,
    Stop,
}

pub(super) struct InputGuard(pub Option<InputInjector>);

impl InputGuard {
    pub fn set_enabled(&mut self, en: bool) {
        if let Some(ref mut inj) = self.0 {
            inj.set_enabled(en);
        }
    }

    pub fn set_monitor(&mut self, rect: &MonitorInfo) {
        if let Some(ref mut inj) = self.0 {
            inj.set_monitor(rect);
        }
    }

    pub fn apply(&mut self, ev: &rmtdesk_proto::session::InputEvent) {
        if let Some(ref mut inj) = self.0 {
            let _ = inj.apply(ev);
        }
    }
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        if let Some(ref mut inj) = self.0 {
            inj.set_enabled(false);
        }
    }
}

pub(super) struct HostMediaWorkers {
    stop_flag: Arc<AtomicBool>,
    pub cap_cmd_tx: std::sync::mpsc::Sender<CaptureThreadCmd>,
    capture_thread: Option<std::thread::JoinHandle<()>>,
    audio_thread: Option<std::thread::JoinHandle<()>>,
}

impl HostMediaWorkers {
    pub(super) async fn start(
        cap_source: CaptureSource,
        init_monitor: u32,
        init_quality: QualityPreset,
        audio_source: AudioSource,
        audio_streaming: Arc<AtomicBool>,
    ) -> Result<
        (
            Self,
            mpsc::Receiver<(SessionMsg, u32, u32, bool)>,
            mpsc::Receiver<SessionMsg>,
            bool,
            String,
        ),
        NetError,
    > {
        let (cap_cmd_tx, cap_cmd_rx) = std::sync::mpsc::channel::<CaptureThreadCmd>();
        let (frame_tx, frame_rx) = mpsc::channel::<(SessionMsg, u32, u32, bool)>(4);
        let (audio_tx, audio_rx) = mpsc::channel::<SessionMsg>(16);
        let stop_flag = Arc::new(AtomicBool::new(false));

        let (enc_info_tx, enc_info_rx) = oneshot::channel::<(bool, String)>();
        let stop_v = Arc::clone(&stop_flag);
        let capture_thread = std::thread::Builder::new()
            .name("rmtdesk-host-capture".into())
            .spawn(move || {
                host_capture_encode_thread(
                    cap_source,
                    init_monitor,
                    init_quality,
                    cap_cmd_rx,
                    frame_tx,
                    stop_v,
                    Some(enc_info_tx),
                );
            })
            .map_err(NetError::Io)?;

        let stop_a = Arc::clone(&stop_flag);
        let audio_thread = match std::thread::Builder::new()
            .name("rmtdesk-host-audio".into())
            .spawn(move || {
                host_audio_capture_thread(audio_source, audio_streaming, audio_tx, stop_a);
            }) {
            Ok(t) => t,
            Err(e) => {
                stop_flag.store(true, Ordering::Relaxed);
                let _ = cap_cmd_tx.send(CaptureThreadCmd::Stop);
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = capture_thread.join();
                })
                .await;
                return Err(NetError::Io(e));
            }
        };

        let workers = Self {
            stop_flag,
            cap_cmd_tx,
            capture_thread: Some(capture_thread),
            audio_thread: Some(audio_thread),
        };
        let (encoder_hardware, encoder_name) = enc_info_rx
            .await
            .unwrap_or((false, "H.264 Encoder".to_string()));
        Ok((workers, frame_rx, audio_rx, encoder_hardware, encoder_name))
    }

    pub(super) async fn shutdown(mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        let _ = self.cap_cmd_tx.send(CaptureThreadCmd::Stop);
        let cap = self.capture_thread.take();
        let aud = self.audio_thread.take();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(t) = cap {
                let _ = t.join();
            }
            if let Some(t) = aud {
                let _ = t.join();
            }
        })
        .await;
    }
}

impl Drop for HostMediaWorkers {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        let _ = self.cap_cmd_tx.send(CaptureThreadCmd::Stop);
    }
}

fn recreate_encoder(
    current: &mut Option<H264Encoder>,
    enc_w: u32,
    enc_h: u32,
    fps: u32,
    bitrate: u32,
) {
    match H264Encoder::new(enc_w, enc_h, fps, bitrate) {
        Ok(new_enc) => {
            *current = Some(new_enc);
        }
        Err(e) => {
            warn!(enc_w, enc_h, "H.264 encoder re-init failed: {e}");
        }
    }
}

fn host_audio_capture_thread(
    source: AudioSource,
    allow_audio: Arc<AtomicBool>,
    audio_tx: mpsc::Sender<SessionMsg>,
    stop_flag: Arc<AtomicBool>,
) {
    if matches!(source, AudioSource::Disabled) {
        return;
    }
    let mut capturer = None::<AudioCapturer>;
    let mut pcm_buf = vec![0i16; AUDIO_FRAME_SAMPLES_PER_CH * AUDIO_CHANNELS];
    let mut seq = 1u32;
    let mut phase = 0u64;

    while !stop_flag.load(Ordering::Relaxed) {
        if !allow_audio.load(Ordering::Relaxed) {
            capturer = None;
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        let got_frames = match source {
            AudioSource::NativeLoopback => {
                if let Some(ref mut cap) = capturer {
                    match cap.read_frames(&mut pcm_buf) {
                        Ok(n) if n > 0 => n,
                        Err(FfiError::AccessLost) => {
                            capturer = AudioCapturer::new().ok();
                            std::thread::sleep(Duration::from_millis(20));
                            0
                        }
                        _ => {
                            std::thread::sleep(Duration::from_millis(10));
                            0
                        }
                    }
                } else {
                    capturer = AudioCapturer::new().ok();
                    if capturer.is_none() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    0
                }
            }
            AudioSource::SyntheticTone => {
                for i in 0..AUDIO_FRAME_SAMPLES_PER_CH {
                    let t = (phase + i as u64) as f32 / AUDIO_SAMPLE_RATE as f32;
                    let s = (f32::sin(2.0 * std::f32::consts::PI * 440.0 * t) * 8_000.0) as i16;
                    pcm_buf[i * 2] = s;
                    pcm_buf[i * 2 + 1] = s;
                }
                phase += AUDIO_FRAME_SAMPLES_PER_CH as u64;
                std::thread::sleep(Duration::from_millis(20));
                AUDIO_FRAME_SAMPLES_PER_CH
            }
            AudioSource::Disabled => return,
        };

        if got_frames > 0 {
            let slice = &pcm_buf[..got_frames * AUDIO_CHANNELS];
            if !is_silent_pcm(slice) {
                let adpcm = encode_stereo_adpcm(slice);
                let msg = SessionMsg::AudioFrame {
                    seq,
                    sample_rate: AUDIO_SAMPLE_RATE,
                    channels: AUDIO_CHANNELS as u8,
                    frame_count: got_frames as u16,
                    adpcm_data: adpcm,
                };
                seq = seq.wrapping_add(1);
                let _ = audio_tx.try_send(msg);
            }
        }
    }
}

fn host_capture_encode_thread(
    source: CaptureSource,
    mut monitor_index: u32,
    preset: QualityPreset,
    cmd_rx: std::sync::mpsc::Receiver<CaptureThreadCmd>,
    frame_tx: mpsc::Sender<(SessionMsg, u32, u32, bool)>,
    stop_flag: Arc<AtomicBool>,
    mut enc_info_notify: Option<oneshot::Sender<(bool, String)>>,
) {
    let mut capturer = match source {
        CaptureSource::Native => DesktopCapturer::new(monitor_index).ok().inspect(|c| {
            let (cw, ch) = c.dimensions();
            info!(monitor_index, backend = ?c.backend(), cw, ch, "native desktop capturer ready");
        }),
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => None,
    };

    let synthetic_dims = |mon_idx: u32| -> (u32, u32) {
        match source {
            CaptureSource::Synthetic { width, height } => (width, height),
            CaptureSource::SyntheticDual => {
                let mons = enumerate_source_monitors(source);
                let rect = resolve_monitor_rect(source, &mons, mon_idx);
                (rect.width, rect.height)
            }
            CaptureSource::Native => (1280, 720),
        }
    };

    let (mut src_w, mut src_h) = match source {
        CaptureSource::Native => capturer
            .as_ref()
            .map(DesktopCapturer::dimensions)
            .unwrap_or((1280, 720)),
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
            synthetic_dims(monitor_index)
        }
    };

    let mut preset = preset.initial_tier();
    let mut target_bitrate = preset.bitrate_bps();
    let (mut enc_w, mut enc_h) = preset.fit_dimensions(src_w, src_h);
    let mut encoder = match H264Encoder::new(enc_w, enc_h, preset.max_fps(), target_bitrate) {
        Ok(e) => {
            info!(
                enc_w,
                enc_h,
                hw = e.is_hardware(),
                name = %e.name(),
                "H.264 encoder initialized"
            );
            Some(e)
        }
        Err(e) => {
            warn!(enc_w, enc_h, "H.264 encoder creation failed: {e}");
            None
        }
    };

    if let Some(tx) = enc_info_notify.take() {
        let info = encoder
            .as_ref()
            .map(|e| (e.is_hardware(), e.name()))
            .unwrap_or((false, "H.264 MFT".into()));
        let _ = tx.send(info);
    }

    let mut synthetic_buf = match source {
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
            vec![0u8; (src_w * src_h * 4) as usize]
        }
        CaptureSource::Native => Vec::new(),
    };

    let start = Instant::now();
    // Keep an epoch-based value on the wire for older viewers, but derive
    // subsequent frame times from the capture clock.
    let stream_epoch_ms = now_ms();
    let mut seq = 1u32;
    let mut force_key = true;
    let mut synth_tick = 0u32;
    let mut last_key_time = Instant::now();
    let mut last_enc_retry = Instant::now();

    while !stop_flag.load(Ordering::Relaxed) {
        let frame_start = Instant::now();

        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                CaptureThreadCmd::Stop => return,
                CaptureThreadCmd::ForceKeyframe => {
                    force_key = true;
                }
                CaptureThreadCmd::SetBitrate(br) => {
                    target_bitrate = br;
                    if let Some(ref mut enc) = encoder {
                        let _ = enc.set_bitrate(br);
                    }
                }
                CaptureThreadCmd::SetQuality { tier, bitrate } => {
                    preset = tier;
                    target_bitrate = bitrate;
                    let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                    enc_w = nw;
                    enc_h = nh;
                    recreate_encoder(&mut encoder, enc_w, enc_h, preset.max_fps(), target_bitrate);
                    force_key = true;
                }
                CaptureThreadCmd::SwitchMonitor(idx) => {
                    monitor_index = idx;
                    match source {
                        CaptureSource::Native => {
                            if let Ok(new_cap) = DesktopCapturer::new(monitor_index) {
                                let (cw, ch) = new_cap.dimensions();
                                capturer = Some(new_cap);
                                src_w = cw;
                                src_h = ch;
                                let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                                enc_w = nw;
                                enc_h = nh;
                                recreate_encoder(
                                    &mut encoder,
                                    enc_w,
                                    enc_h,
                                    preset.max_fps(),
                                    target_bitrate,
                                );
                                force_key = true;
                            } else {
                                warn!(monitor_index, "selected display cannot be captured");
                                return;
                            }
                        }
                        CaptureSource::SyntheticDual => {
                            let (nw_src, nh_src) = synthetic_dims(monitor_index);
                            src_w = nw_src;
                            src_h = nh_src;
                            synthetic_buf.resize((src_w * src_h * 4) as usize, 0);
                            synth_tick = 0;
                            let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                            enc_w = nw;
                            enc_h = nh;
                            recreate_encoder(
                                &mut encoder,
                                enc_w,
                                enc_h,
                                preset.max_fps(),
                                target_bitrate,
                            );
                            force_key = true;
                        }
                        CaptureSource::Synthetic { .. } => {}
                    }
                }
            }
        }

        if encoder.is_none() && last_enc_retry.elapsed() >= Duration::from_secs(1) {
            last_enc_retry = Instant::now();
            recreate_encoder(&mut encoder, enc_w, enc_h, preset.max_fps(), target_bitrate);
            force_key = true;
        }

        if last_key_time.elapsed() >= Duration::from_secs(4) {
            force_key = true;
        }

        let target_interval = Duration::from_millis((1000 / preset.max_fps().max(1)) as u64);
        // Apply backpressure before capturing and encoding. Dropping an already encoded
        // reference frame would make subsequent frames undecodable until a keyframe.
        let permit = match frame_tx.try_reserve() {
            Ok(permit) => permit,
            Err(mpsc::error::TrySendError::Full(_)) => {
                std::thread::sleep(target_interval);
                continue;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return,
        };
        let capture_time = start.elapsed();
        let ts_100ns = i64::try_from(capture_time.as_nanos() / 100).unwrap_or(i64::MAX);

        let encoded_opt: Option<(Vec<u8>, bool)> = match source {
            CaptureSource::Native => {
                if let Some(ref mut cap) = capturer {
                    match cap
                        .capture_frame_with_refresh(target_interval.as_millis() as u32, force_key)
                    {
                        Ok(frame) => {
                            if frame.width != src_w || frame.height != src_h {
                                src_w = frame.width;
                                src_h = frame.height;
                                let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                                enc_w = nw;
                                enc_h = nh;
                                recreate_encoder(
                                    &mut encoder,
                                    enc_w,
                                    enc_h,
                                    preset.max_fps(),
                                    target_bitrate,
                                );
                                force_key = true;
                            }
                            if let Some(ref mut enc) = encoder {
                                match enc.encode_bgra(
                                    frame.bgra,
                                    frame.width,
                                    frame.height,
                                    frame.stride,
                                    ts_100ns,
                                    force_key,
                                ) {
                                    Ok(out) => Some((out.data.to_vec(), out.is_keyframe)),
                                    Err(FfiError::NeedMoreInput) => None,
                                    Err(e) => {
                                        warn!("H.264 encode error: {e}");
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        }
                        Err(FfiError::NoFrame) => None,
                        Err(FfiError::AccessLost) => {
                            force_key = true;
                            std::thread::sleep(Duration::from_millis(120));
                            None
                        }
                        Err(FfiError::Platform(_)) => {
                            capturer = None;
                            force_key = true;
                            None
                        }
                        Err(_) => None,
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(120));
                    capturer = DesktopCapturer::new(monitor_index).ok();
                    None
                }
            }
            CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
                draw_synthetic_frame(&mut synthetic_buf, src_w, src_h, synth_tick);
                synth_tick = synth_tick.wrapping_add(1);
                if let Some(ref mut enc) = encoder {
                    match enc.encode_bgra(
                        &synthetic_buf,
                        src_w,
                        src_h,
                        src_w * 4,
                        ts_100ns,
                        force_key,
                    ) {
                        Ok(out) => Some((out.data.to_vec(), out.is_keyframe)),
                        Err(FfiError::NeedMoreInput) => None,
                        Err(e) => {
                            warn!("Synthetic H.264 encode error: {e}");
                            None
                        }
                    }
                } else {
                    None
                }
            }
        };

        if let Some((data, is_keyframe)) = encoded_opt {
            if is_keyframe {
                force_key = false;
                last_key_time = Instant::now();
            }
            let msg = SessionMsg::VideoFrame {
                seq,
                timestamp_ms: stream_epoch_ms
                    .saturating_add(u64::try_from(capture_time.as_millis()).unwrap_or(u64::MAX)),
                is_keyframe,
                codec: VideoCodec::H264AnnexB,
                width: enc_w as u16,
                height: enc_h as u16,
                data,
            };
            seq = seq.wrapping_add(1);
            permit.send((msg, enc_w, enc_h, is_keyframe));
        }

        let elapsed = frame_start.elapsed();
        if elapsed < target_interval {
            std::thread::sleep(target_interval - elapsed);
        }
    }
}
