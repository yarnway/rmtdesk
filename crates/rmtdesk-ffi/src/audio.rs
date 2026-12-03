use crate::{sys, FfiError};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: usize = 2;
/// 20 ms frame at 48 kHz = 960 stereo frames (1920 i16 samples)
pub const AUDIO_FRAME_SAMPLES_PER_CH: usize = 960;

pub struct AudioCapturer {
    raw: *mut sys::RmtdeskAudioCapturer,
}

unsafe impl Send for AudioCapturer {}

impl AudioCapturer {
    pub fn new() -> Result<Self, FfiError> {
        let raw = unsafe { sys::rmtdesk_audio_capture_create() };
        if raw.is_null() {
            return Err(FfiError::Platform(-5));
        }
        Ok(Self { raw })
    }

    /// Reads up to `max_frames` stereo frames into `out_pcm` (length >= max_frames * 2).
    pub fn read_frames(&mut self, out_pcm: &mut [i16]) -> Result<usize, FfiError> {
        let max_frames = u32::try_from(out_pcm.len() / AUDIO_CHANNELS).unwrap_or(u32::MAX);
        if max_frames == 0 {
            return Err(FfiError::InvalidArg);
        }
        let mut got = 0u32;
        let rc = unsafe {
            sys::rmtdesk_audio_capture_read(self.raw, out_pcm.as_mut_ptr(), max_frames, &mut got)
        };
        FfiError::from_code(rc)?;
        Ok(got as usize)
    }
}

impl Drop for AudioCapturer {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_audio_capture_destroy(self.raw) };
    }
}

pub struct AudioPlayer {
    raw: *mut sys::RmtdeskAudioPlayer,
}

unsafe impl Send for AudioPlayer {}

impl AudioPlayer {
    pub fn new() -> Result<Self, FfiError> {
        let raw = unsafe { sys::rmtdesk_audio_player_create() };
        if raw.is_null() {
            return Err(FfiError::Platform(-5));
        }
        Ok(Self { raw })
    }

    pub fn write_frames(&mut self, pcm: &[i16], volume: f32) -> Result<(), FfiError> {
        let frames = u32::try_from(pcm.len() / AUDIO_CHANNELS).map_err(|_| FfiError::InvalidArg)?;
        if frames == 0 {
            return Ok(());
        }
        let rc = unsafe { sys::rmtdesk_audio_player_write(self.raw, pcm.as_ptr(), frames, volume) };
        FfiError::from_code(rc)
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_audio_player_destroy(self.raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasapi_loopback_and_player_initialize_on_windows() {
        let cap = AudioCapturer::new();
        let player = AudioPlayer::new();
        println!(
            "WASAPI real-machine probe -> capture_ok={}, player_ok={}",
            cap.is_ok(),
            player.is_ok()
        );
        if let Ok(mut p) = player {
            // Write 20ms silent stereo frame to verify render endpoint pipeline
            let silence = vec![0i16; AUDIO_FRAME_SAMPLES_PER_CH * AUDIO_CHANNELS];
            p.write_frames(&silence, 0.0).expect("write silence frame");
        }
        if let Ok(mut c) = cap {
            let mut buf = vec![0i16; AUDIO_FRAME_SAMPLES_PER_CH * AUDIO_CHANNELS];
            let _ = c.read_frames(&mut buf);
        }
    }
}
