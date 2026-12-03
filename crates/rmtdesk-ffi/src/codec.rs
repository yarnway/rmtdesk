use std::ptr;

use crate::{sys, FfiError};

pub struct EncodedFrame<'a> {
    pub data: &'a [u8],
    pub is_keyframe: bool,
}

pub struct DecodedRgbaFrame<'a> {
    pub rgba: &'a [u8],
    pub width: u32,
    pub height: u32,
}

pub struct H264Encoder {
    raw: *mut sys::RmtdeskH264Encoder,
}

unsafe impl Send for H264Encoder {}

impl H264Encoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self, FfiError> {
        let w = (width & !1).max(64);
        let h = (height & !1).max(64);
        let raw = unsafe { sys::rmtdesk_h264_encoder_create(w, h, fps.max(1), bitrate_bps) };
        if raw.is_null() {
            return Err(FfiError::Codec(-4));
        }
        Ok(Self { raw })
    }

    pub fn is_hardware(&self) -> bool {
        unsafe { sys::rmtdesk_h264_encoder_is_hardware(self.raw) != 0 }
    }

    pub fn name(&self) -> String {
        let mut buf = [0 as std::ffi::c_char; 96];
        let rc = unsafe { sys::rmtdesk_h264_encoder_name(self.raw, buf.as_mut_ptr(), buf.len() as u32) };
        if rc == 0 {
            unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        } else {
            "H.264 MFT".to_string()
        }
    }

    pub fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), FfiError> {
        FfiError::from_code(unsafe { sys::rmtdesk_h264_encoder_set_bitrate(self.raw, bitrate_bps) })
    }

    pub fn encode_bgra(
        &mut self,
        bgra: &[u8],
        src_width: u32,
        src_height: u32,
        src_stride: u32,
        timestamp_100ns: i64,
        force_keyframe: bool,
    ) -> Result<EncodedFrame<'_>, FfiError> {
        let min_stride = (src_width as usize).checked_mul(4).ok_or(FfiError::InvalidArg)?;
        if src_width == 0 || src_height == 0 || (src_stride as usize) < min_stride {
            return Err(FfiError::InvalidArg);
        }
        let required_len = (src_stride as usize)
            .checked_mul(src_height as usize)
            .ok_or(FfiError::InvalidArg)?;
        if required_len > bgra.len() {
            return Err(FfiError::InvalidArg);
        }
        let mut out_ptr: *mut u8 = ptr::null_mut();
        let mut out_len = 0u32;
        let mut out_key = 0i32;
        let rc = unsafe {
            sys::rmtdesk_h264_encoder_encode_bgra(
                self.raw,
                bgra.as_ptr(),
                src_width,
                src_height,
                src_stride,
                timestamp_100ns,
                if force_keyframe { 1 } else { 0 },
                &mut out_ptr,
                &mut out_len,
                &mut out_key,
            )
        };
        FfiError::from_code(rc)?;
        let data = if out_len == 0 {
            &[]
        } else if out_ptr.is_null() {
            return Err(FfiError::Codec(-4));
        } else {
            unsafe { std::slice::from_raw_parts(out_ptr, out_len as usize) }
        };
        Ok(EncodedFrame {
            data,
            is_keyframe: out_key != 0,
        })
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_h264_encoder_destroy(self.raw) };
    }
}

pub struct H264Decoder {
    raw: *mut sys::RmtdeskH264Decoder,
}

unsafe impl Send for H264Decoder {}

impl H264Decoder {
    pub fn new() -> Result<Self, FfiError> {
        let raw = unsafe { sys::rmtdesk_h264_decoder_create() };
        if raw.is_null() {
            return Err(FfiError::Codec(-4));
        }
        Ok(Self { raw })
    }

    pub fn decode_rgba(
        &mut self,
        h264_annexb: &[u8],
        timestamp_100ns: i64,
    ) -> Result<DecodedRgbaFrame<'_>, FfiError> {
        if h264_annexb.is_empty() {
            return Err(FfiError::InvalidArg);
        }
        let input_len = u32::try_from(h264_annexb.len()).map_err(|_| FfiError::InvalidArg)?;
        let mut out_ptr: *mut u8 = ptr::null_mut();
        let mut width = 0u32;
        let mut height = 0u32;
        let rc = unsafe {
            sys::rmtdesk_h264_decoder_decode_rgba(
                self.raw,
                h264_annexb.as_ptr(),
                input_len,
                timestamp_100ns,
                &mut out_ptr,
                &mut width,
                &mut height,
            )
        };
        FfiError::from_code(rc)?;
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(FfiError::Codec(-4))?;
        let rgba = if len == 0 {
            &[]
        } else if out_ptr.is_null() {
            return Err(FfiError::Codec(-4));
        } else {
            unsafe { std::slice::from_raw_parts(out_ptr, len) }
        };
        Ok(DecodedRgbaFrame {
            rgba,
            width,
            height,
        })
    }
}

impl Drop for H264Decoder {
    fn drop(&mut self) {
        unsafe { sys::rmtdesk_h264_decoder_destroy(self.raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_encode_decode_roundtrip_and_resize() {
        let mut enc = H264Encoder::new(1920, 1080, 60, 12_000_000).expect("create 1080p h264 encoder");
        println!(
            "Real-machine H.264 encoder: '{}' (hardware={})",
            enc.name(),
            enc.is_hardware()
        );
        let mut dec = H264Decoder::new().expect("create h264 decoder");

        // Synthetic 1920x1080 BGRA frame (tests SSE2 1:1 fast path!)
        let src_w = 1920u32;
        let src_h = 1080u32;
        let mut bgra = vec![0u8; (src_w * src_h * 4) as usize];
        for y in 0..src_h {
            for x in 0..src_w {
                let idx = ((y * src_w + x) * 4) as usize;
                if y < 260 {
                    bgra[idx] = 220;     // B
                    bgra[idx + 1] = 200; // G
                    bgra[idx + 2] = 40;  // R
                    bgra[idx + 3] = 255;
                } else {
                    bgra[idx] = 60;
                    bgra[idx + 1] = 40;
                    bgra[idx + 2] = 20;
                    bgra[idx + 3] = 255;
                }
            }
        }

        let t0 = std::time::Instant::now();
        let mut encoded_frames = 0u32;
        let mut decoded_frames = 0u32;
        for frame_idx in 0..20i64 {
            let ts = frame_idx * 166_666;
            if frame_idx == 10 {
                let _ = enc.set_bitrate(6_000_000);
            }
            match enc.encode_bgra(&bgra, src_w, src_h, src_w * 4, ts, frame_idx == 0) {
                Ok(encoded) => {
                    assert!(!encoded.data.is_empty());
                    encoded_frames += 1;
                    if let Ok(decoded) = dec.decode_rgba(encoded.data, ts) {
                        assert_eq!(decoded.width, 1920);
                        assert_eq!(decoded.height, 1080);
                        assert_eq!(decoded.rgba.len(), 1920 * 1080 * 4);
                        let top_px = &decoded.rgba[(80 * 1920 + 200) * 4..][..4];
                        assert!(top_px[2] > 140, "expected blue > 140, got {:?}", top_px);
                        assert!(top_px[1] > 140, "expected green > 140, got {:?}", top_px);
                        assert!(top_px[0] < 100, "expected red < 100, got {:?}", top_px);
                        decoded_frames += 1;
                    }
                }
                Err(FfiError::NeedMoreInput) => continue,
                Err(e) => panic!("encode failed: {e}"),
            }
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "1080p60 SSE2+H.264 real-machine loop: encoded={} decoded={} in {:.1} ms ({:.2} ms/frame)",
            encoded_frames,
            decoded_frames,
            elapsed_ms,
            elapsed_ms / encoded_frames.max(1) as f64
        );
        assert!(decoded_frames >= 10, "decoder should produce >=10 1080p frames, got {decoded_frames}");
    }
}
