#import <VideoToolbox/VideoToolbox.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

struct RmtdeskH264Encoder {
    VTCompressionSessionRef session;
    uint32_t width;
    uint32_t height;
    uint32_t fps;
    int32_t force_next_key;
    uint8_t* out_buf;
    size_t out_cap;
    uint32_t out_len;
    int32_t out_is_key;
};

static void append_bytes(uint8_t** buf, size_t* cap, uint32_t* len, const uint8_t* src, size_t n) {
    if (*len + n > *cap) {
        size_t next = (*cap == 0) ? 65536 : *cap;
        while (next < *len + n) next *= 2;
        uint8_t* p = (uint8_t*)realloc(*buf, next);
        if (!p) return;
        *buf = p;
        *cap = next;
    }
    memcpy(*buf + *len, src, n);
    *len += (uint32_t)n;
}

static void vt_encode_callback(
    void* outputCallbackRefCon, void* sourceFrameRefCon,
    OSStatus status, VTEncodeInfoFlags infoFlags, CMSampleBufferRef sampleBuffer
) {
    (void)sourceFrameRefCon; (void)infoFlags;
    RmtdeskH264Encoder* enc = (RmtdeskH264Encoder*)outputCallbackRefCon;
    if (status != noErr || !sampleBuffer || !CMSampleBufferDataIsReady(sampleBuffer)) return;

    enc->out_len = 0;
    enc->out_is_key = 0;

    static const uint8_t start_code[4] = {0, 0, 0, 1};
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (attachments && CFArrayGetCount(attachments) > 0) {
        CFDictionaryRef dict = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
        if (!CFDictionaryContainsKey(dict, kCMSampleAttachmentKey_NotSync)) {
            enc->out_is_key = 1;
            CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sampleBuffer);
            const uint8_t *sps = NULL, *pps = NULL;
            size_t sps_sz = 0, pps_sz = 0;
            if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 0, &sps, &sps_sz, NULL, NULL) == noErr &&
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 1, &pps, &pps_sz, NULL, NULL) == noErr) {
                append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, start_code, 4);
                append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, sps, sps_sz);
                append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, start_code, 4);
                append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, pps, pps_sz);
            }
        }
    }

    CMBlockBufferRef bb = CMSampleBufferGetDataBuffer(sampleBuffer);
    size_t total_len = 0;
    char* data_ptr = NULL;
    if (bb && CMBlockBufferGetDataPointer(bb, 0, NULL, &total_len, &data_ptr) == kCMBlockBufferNoErr) {
        size_t off = 0;
        while (off + 4 <= total_len) {
            uint32_t nal_len = ((uint32_t)(uint8_t)data_ptr[off] << 24) |
                               ((uint32_t)(uint8_t)data_ptr[off + 1] << 16) |
                               ((uint32_t)(uint8_t)data_ptr[off + 2] << 8) |
                               ((uint32_t)(uint8_t)data_ptr[off + 3]);
            off += 4;
            if (off + nal_len > total_len) break;
            append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, start_code, 4);
            append_bytes(&enc->out_buf, &enc->out_cap, &enc->out_len, (const uint8_t*)(data_ptr + off), nal_len);
            off += nal_len;
        }
    }
}

RmtdeskH264Encoder* rmtdesk_h264_encoder_create(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_bps) {
    width &= ~1u; height &= ~1u;
    RmtdeskH264Encoder* enc = (RmtdeskH264Encoder*)calloc(1, sizeof(RmtdeskH264Encoder));
    if (!enc) return NULL;
    enc->width = width;
    enc->height = height;
    enc->fps = fps;

    OSStatus st = VTCompressionSessionCreate(
        NULL, (int32_t)width, (int32_t)height, kCMVideoCodecType_H264,
        NULL, NULL, NULL, vt_encode_callback, enc, &enc->session
    );
    if (st != noErr || !enc->session) { free(enc); return NULL; }

    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Baseline_AutoLevel);
    CFNumberRef br = CFNumberCreate(NULL, kCFNumberSInt32Type, &bitrate_bps);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_AverageBitRate, br);
    CFRelease(br);
    int32_t gop = (int32_t)(fps * 2);
    CFNumberRef gop_ref = CFNumberCreate(NULL, kCFNumberSInt32Type, &gop);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_MaxKeyFrameInterval, gop_ref);
    CFRelease(gop_ref);
    VTCompressionSessionPrepareToEncodeFrames(enc->session);
    return enc;
}

void rmtdesk_h264_encoder_destroy(RmtdeskH264Encoder* enc) {
    if (!enc) return;
    if (enc->session) {
        VTCompressionSessionInvalidate(enc->session);
        CFRelease(enc->session);
    }
    free(enc->out_buf);
    free(enc);
}

int32_t rmtdesk_h264_encoder_is_hardware(const RmtdeskH264Encoder* enc) {
    return enc ? 1 : 0;
}

int32_t rmtdesk_h264_encoder_name(const RmtdeskH264Encoder* enc, char* buf, uint32_t cap) {
    if (!enc || !buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    snprintf(buf, cap, "Apple VideoToolbox H.264");
    return RMTDESK_OK;
}

int32_t rmtdesk_h264_encoder_set_bitrate(RmtdeskH264Encoder* enc, uint32_t bitrate_bps) {
    if (!enc || !enc->session || bitrate_bps < 200000) return RMTDESK_ERR_INVALID_ARG;
    int32_t br = (int32_t)bitrate_bps;
    CFNumberRef ref = CFNumberCreate(NULL, kCFNumberSInt32Type, &br);
    VTSessionSetProperty(enc->session, kVTCompressionPropertyKey_AverageBitRate, ref);
    CFRelease(ref);
    return RMTDESK_OK;
}

int32_t rmtdesk_h264_encoder_encode_bgra(
    RmtdeskH264Encoder* enc,
    const uint8_t* bgra, uint32_t src_width, uint32_t src_height, uint32_t src_stride,
    int64_t timestamp_100ns, int32_t force_keyframe,
    uint8_t** out_data, uint32_t* out_len, int32_t* out_is_keyframe
) {
    if (!enc || !bgra || !out_data || !out_len || !out_is_keyframe) return RMTDESK_ERR_INVALID_ARG;
    CVPixelBufferRef pb = NULL;
    if (CVPixelBufferCreateWithBytes(
            NULL, src_width, src_height, kCVPixelFormatType_32BGRA,
            (void*)bgra, src_stride, NULL, NULL, NULL, &pb) != kCVReturnSuccess || !pb) {
        return RMTDESK_ERR_CODEC;
    }

    CFDictionaryRef props = NULL;
    if (force_keyframe || enc->force_next_key) {
        enc->force_next_key = 0;
        const void* keys[] = { kVTEncodeFrameOptionKey_ForceKeyFrame };
        const void* vals[] = { kCFBooleanTrue };
        props = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    }

    CMTime pts = CMTimeMake(timestamp_100ns, 10000000);
    enc->out_len = 0;
    VTCompressionSessionEncodeFrame(enc->session, pb, pts, kCMTimeInvalid, props, NULL, NULL);
    VTCompressionSessionCompleteFrames(enc->session, pts);

    if (props) CFRelease(props);
    CVPixelBufferRelease(pb);

    if (enc->out_len == 0) return RMTDESK_ERR_NEED_MORE;
    *out_data = enc->out_buf;
    *out_len = enc->out_len;
    *out_is_keyframe = enc->out_is_key;
    return RMTDESK_OK;
}

struct RmtdeskH264Decoder {
    VTDecompressionSessionRef session;
    CMVideoFormatDescriptionRef fmt;
    uint8_t* rgba_buf;
    size_t rgba_cap;
    uint32_t width;
    uint32_t height;
    int got_frame;
};

static void vt_decode_callback(
    void* decompressionOutputRefCon, void* sourceFrameRefCon,
    OSStatus status, VTDecodeInfoFlags infoFlags,
    CVImageBufferRef imageBuffer, CMTime pts, CMTime duration
) {
    (void)sourceFrameRefCon; (void)infoFlags; (void)pts; (void)duration;
    RmtdeskH264Decoder* dec = (RmtdeskH264Decoder*)decompressionOutputRefCon;
    if (status != noErr || !imageBuffer) return;

    CVPixelBufferLockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly);
    uint32_t w = (uint32_t)CVPixelBufferGetWidth(imageBuffer);
    uint32_t h = (uint32_t)CVPixelBufferGetHeight(imageBuffer);
    size_t stride = CVPixelBufferGetBytesPerRow(imageBuffer);
    const uint8_t* src = (const uint8_t*)CVPixelBufferGetBaseAddress(imageBuffer);
    size_t needed = (size_t)w * (size_t)h * 4;
    if (needed > dec->rgba_cap) {
        uint8_t* p = (uint8_t*)realloc(dec->rgba_buf, needed);
        if (p) { dec->rgba_buf = p; dec->rgba_cap = needed; }
    }
    if (dec->rgba_buf && src) {
        for (uint32_t y = 0; y < h; y++) {
            const uint8_t* srow = src + y * stride;
            uint8_t* drow = dec->rgba_buf + (size_t)y * w * 4;
            for (uint32_t x = 0; x < w; x++) {
                drow[x * 4 + 0] = srow[x * 4 + 2];
                drow[x * 4 + 1] = srow[x * 4 + 1];
                drow[x * 4 + 2] = srow[x * 4 + 0];
                drow[x * 4 + 3] = 255;
            }
        }
        dec->width = w;
        dec->height = h;
        dec->got_frame = 1;
    }
    CVPixelBufferUnlockBaseAddress(imageBuffer, kCVPixelBufferLock_ReadOnly);
}

RmtdeskH264Decoder* rmtdesk_h264_decoder_create(void) {
    return (RmtdeskH264Decoder*)calloc(1, sizeof(RmtdeskH264Decoder));
}

void rmtdesk_h264_decoder_destroy(RmtdeskH264Decoder* dec) {
    if (!dec) return;
    if (dec->session) { VTDecompressionSessionInvalidate(dec->session); CFRelease(dec->session); }
    if (dec->fmt) CFRelease(dec->fmt);
    free(dec->rgba_buf);
    free(dec);
}

int32_t rmtdesk_h264_decoder_decode_rgba(
    RmtdeskH264Decoder* dec,
    const uint8_t* h264_data, uint32_t h264_len, int64_t timestamp_100ns,
    uint8_t** out_rgba, uint32_t* out_width, uint32_t* out_height
) {
    (void)timestamp_100ns;
    if (!dec || !h264_data || h264_len == 0 || !out_rgba || !out_width || !out_height) return RMTDESK_ERR_INVALID_ARG;

    /* Split Annex-B NAL units into SPS/PPS and AVCC length-prefixed slice payload */
    const uint8_t *sps = NULL, *pps = NULL;
    size_t sps_len = 0, pps_len = 0;
    size_t extra = (size_t)h264_len / 3 + 16;
    if ((size_t)h264_len > SIZE_MAX - extra) return RMTDESK_ERR_OOM;
    size_t avcc_cap = (size_t)h264_len + extra;
    uint8_t* avcc = (uint8_t*)malloc(avcc_cap);
    if (!avcc) return RMTDESK_ERR_OOM;
    size_t avcc_len = 0;

    size_t i = 0;
    while (i + 3 < h264_len) {
        size_t sc = 0;
        if (h264_data[i] == 0 && h264_data[i + 1] == 0 && h264_data[i + 2] == 1) sc = 3;
        else if (i + 4 < h264_len && h264_data[i] == 0 && h264_data[i + 1] == 0 && h264_data[i + 2] == 0 && h264_data[i + 3] == 1) sc = 4;
        if (sc == 0) { i++; continue; }
        size_t start = i + sc;
        size_t j = start;
        while (j + 3 < h264_len) {
            if (h264_data[j] == 0 && h264_data[j + 1] == 0 &&
                (h264_data[j + 2] == 1 || (j + 3 < h264_len && h264_data[j + 2] == 0 && h264_data[j + 3] == 1))) break;
            j++;
        }
        if (j + 3 >= h264_len) j = h264_len;
        size_t nlen = j - start;
        if (nlen > 0) {
            uint8_t nt = h264_data[start] & 0x1F;
            if (nt == 7) { sps = h264_data + start; sps_len = nlen; }
            else if (nt == 8) { pps = h264_data + start; pps_len = nlen; }
            else {
                if (avcc_len + 4 + nlen > avcc_cap) {
                    free(avcc);
                    return RMTDESK_ERR_CODEC;
                }
                avcc[avcc_len++] = (uint8_t)(nlen >> 24);
                avcc[avcc_len++] = (uint8_t)(nlen >> 16);
                avcc[avcc_len++] = (uint8_t)(nlen >> 8);
                avcc[avcc_len++] = (uint8_t)(nlen);
                memcpy(avcc + avcc_len, h264_data + start, nlen);
                avcc_len += nlen;
            }
        }
        i = j;
    }

    if (sps && pps) {
        const uint8_t* sets[2] = { sps, pps };
        size_t sizes[2] = { sps_len, pps_len };
        CMVideoFormatDescriptionRef new_fmt = NULL;
        if (CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, 2, sets, sizes, 4, &new_fmt) == noErr && new_fmt) {
            if (dec->session) { VTDecompressionSessionInvalidate(dec->session); CFRelease(dec->session); dec->session = NULL; }
            if (dec->fmt) CFRelease(dec->fmt);
            dec->fmt = new_fmt;

            int32_t fmt_bgra = kCVPixelFormatType_32BGRA;
            CFNumberRef fmt_num = CFNumberCreate(NULL, kCFNumberSInt32Type, &fmt_bgra);
            const void* keys[] = { kCVPixelBufferPixelFormatTypeKey };
            const void* vals[] = { fmt_num };
            CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            VTDecompressionOutputCallbackRecord cb = { vt_decode_callback, dec };
            VTDecompressionSessionCreate(NULL, dec->fmt, NULL, attrs, &cb, &dec->session);
            CFRelease(attrs);
            CFRelease(fmt_num);
        }
    }

    if (!dec->session || !dec->fmt || avcc_len == 0) {
        free(avcc);
        return RMTDESK_ERR_NEED_MORE;
    }

    CMBlockBufferRef bb = NULL;
    if (CMBlockBufferCreateWithMemoryBlock(NULL, avcc, avcc_len, kCFAllocatorNull, NULL, 0, avcc_len, 0, &bb) != kCMBlockBufferNoErr) {
        free(avcc);
        return RMTDESK_ERR_CODEC;
    }
    CMSampleBufferRef sb = NULL;
    if (CMSampleBufferCreateReady(NULL, bb, dec->fmt, 1, 0, NULL, 1, &avcc_len, &sb) != noErr) {
        CFRelease(bb);
        free(avcc);
        return RMTDESK_ERR_CODEC;
    }

    dec->got_frame = 0;
    VTDecompressionSessionDecodeFrame(dec->session, sb, 0, NULL, NULL);
    VTDecompressionSessionWaitForAsynchronousFrames(dec->session);
    CFRelease(sb);
    CFRelease(bb);
    free(avcc);

    if (!dec->got_frame) return RMTDESK_ERR_NEED_MORE;
    *out_rgba = dec->rgba_buf;
    *out_width = dec->width;
    *out_height = dec->height;
    return RMTDESK_OK;
}
