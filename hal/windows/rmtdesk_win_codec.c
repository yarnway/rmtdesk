#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#define CINTERFACE

#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mftransform.h>
#include <mferror.h>
#include <codecapi.h>
#include <wmcodecdsp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(_M_X64) || defined(__SSE2__)
#include <emmintrin.h>
#define RMTDESK_HAS_SSE2 1
#else
#define RMTDESK_HAS_SSE2 0
#endif
#include "rmtdesk_hal.h"

/* Explicit GUIDs for guaranteed MSVC C11 linking across Windows SDK versions */
static const GUID LOCAL_MF_MT_MAJOR_TYPE = {0x48eba18e, 0xf8c9, 0x4687, {0xbf, 0x11, 0x0a, 0x74, 0xc9, 0xf9, 0x6a, 0x8f}};
static const GUID LOCAL_MF_MT_SUBTYPE    = {0xf7e34c9a, 0x42e8, 0x4714, {0xb7, 0x4b, 0xcb, 0x29, 0xd7, 0x2c, 0x35, 0xe5}};
static const GUID LOCAL_MF_MT_AVG_BITRATE = {0x20332624, 0xfb0d, 0x4d9e, {0xbd, 0x0d, 0xcb, 0xf6, 0x78, 0x6c, 0x10, 0x2e}};
static const GUID LOCAL_MF_MT_INTERLACE_MODE = {0xe2724bb8, 0xe676, 0x4806, {0xb4, 0xb2, 0xa8, 0xd6, 0xef, 0xb4, 0x4c, 0xcd}};
static const GUID LOCAL_MF_MT_FRAME_SIZE = {0x1652c33d, 0xd6b2, 0x4012, {0xb8, 0x34, 0x72, 0x03, 0x08, 0x49, 0xa3, 0x7d}};
static const GUID LOCAL_MF_MT_FRAME_RATE = {0xc459a2e8, 0x3d2c, 0x4e44, {0xb1, 0x32, 0xfe, 0xe5, 0x15, 0x6c, 0x7b, 0xb0}};
static const GUID LOCAL_MF_MT_MPEG2_PROFILE = {0xad76a80b, 0x2d5c, 0x4e0b, {0xb3, 0x75, 0x64, 0xe5, 0x20, 0x13, 0x70, 0x36}};
static const GUID LOCAL_MF_MT_DEFAULT_STRIDE = {0x644b4e48, 0x1e02, 0x4516, {0xb0, 0xeb, 0xc0, 0x1c, 0xa9, 0xd4, 0x9a, 0xc6}};
static const GUID LOCAL_MF_MT_MINIMUM_DISPLAY_APERTURE = {0xd7388766, 0x18fe, 0x48c6, {0xa1, 0x77, 0xee, 0x89, 0x48, 0x67, 0xc8, 0xc4}};
static const GUID LOCAL_MF_LOW_LATENCY = {0x9c27891a, 0xed7a, 0x40e1, {0x88, 0xe8, 0xb2, 0x27, 0x27, 0xa0, 0x24, 0xee}};
static const GUID LOCAL_MF_TRANSFORM_ASYNC = {0xf81a699a, 0x649a, 0x497d, {0x8c, 0x73, 0x29, 0xf8, 0xfe, 0xd6, 0xad, 0x7a}};
static const GUID LOCAL_MF_TRANSFORM_ASYNC_UNLOCK = {0xe5666d6b, 0x3422, 0x4eb6, {0xa4, 0x21, 0xda, 0x7d, 0xb1, 0xf8, 0xe2, 0x07}};
static const GUID LOCAL_MFT_FRIENDLY_NAME_Attribute = {0x314ffbae, 0x5b41, 0x4c95, {0x9c, 0x19, 0x4e, 0x7d, 0x58, 0x6f, 0xac, 0xe3}};
static const GUID LOCAL_MFSampleExtension_CleanPoint = {0x9cdf01d8, 0xa0f0, 0x43ba, {0xb0, 0x77, 0xea, 0xa0, 0x6c, 0xbd, 0x72, 0x8a}};
static const GUID LOCAL_MFMediaType_Video = {0x73646976, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
static const GUID LOCAL_MFVideoFormat_H264 = {0x34363248, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
static const GUID LOCAL_MFVideoFormat_NV12 = {0x3231564e, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
static const GUID LOCAL_CLSID_CMSH264EncoderMFT = {0x6ca50344, 0x051a, 0x4ded, {0x97, 0x79, 0xa4, 0x33, 0x05, 0x16, 0x5e, 0x35}};
static const GUID LOCAL_CLSID_CMSH264DecoderMFT = {0x62ce7e72, 0x4c71, 0x4d20, {0xb1, 0x5d, 0x45, 0x28, 0x31, 0xa8, 0x7d, 0x9d}};
static const GUID LOCAL_IID_ICodecAPI = {0x901db4c7, 0x31ce, 0x41a2, {0x85, 0xdc, 0x8f, 0xa0, 0xbf, 0x41, 0xb8, 0xda}};
static const GUID LOCAL_IID_IMFTransform = {0xbf94c121, 0x5b05, 0x4e6f, {0x80, 0x00, 0xba, 0x59, 0x89, 0x61, 0x41, 0x4d}};
static const GUID LOCAL_IID_IMFMediaEventGenerator = {0x2cd0bd52, 0xbcd5, 0x4b89, {0xb6, 0x2c, 0xea, 0xdc, 0x0c, 0x03, 0x1e, 0x7d}};
static const GUID LOCAL_IID_IMF2DBuffer = {0x7dc9d5f9, 0x9ed9, 0x44ec, {0x9b, 0xbf, 0x06, 0x00, 0xbb, 0x58, 0x9f, 0xbb}};
static const GUID LOCAL_IID_IMFShutdown = {0x97ec2ea4, 0x0d21, 0x49b0, {0x9d, 0x20, 0x4a, 0x25, 0x21, 0x72, 0x21, 0x1e}};
static const GUID LOCAL_CODECAPI_AVLowLatencyMode = {0x9c27891a, 0xed7a, 0x40e1, {0x88, 0xe8, 0xb2, 0x27, 0x27, 0xa0, 0x24, 0xee}};
static const GUID LOCAL_CODECAPI_AVEncCommonRateControlMode = {0x1c0608e9, 0x370c, 0x4710, {0x8a, 0x58, 0xcb, 0x61, 0x81, 0xc8, 0xfa, 0x07}};
static const GUID LOCAL_CODECAPI_AVEncCommonMeanBitRate = {0xf7222374, 0x2144, 0x4815, {0xb5, 0x50, 0xa3, 0x7f, 0x8e, 0x12, 0xee, 0x52}};
static const GUID LOCAL_CODECAPI_AVEncMPVGOPSize = {0x95f31b26, 0x95a4, 0x41aa, {0x93, 0x03, 0x24, 0x6a, 0x7f, 0xc6, 0xee, 0xf1}};
static const GUID LOCAL_CODECAPI_AVEncVideoForceKeyFrame = {0x398c1b98, 0x8353, 0x475a, {0x9e, 0xf2, 0x8f, 0x26, 0x5d, 0x26, 0x03, 0x45}};
static const GUID LOCAL_CODECAPI_AVEncCommonQualityVsSpeed = {0x98332df8, 0x03cd, 0x476b, {0x89, 0xfa, 0x3f, 0x9e, 0x44, 0x2d, 0xec, 0x9f}};
static const GUID LOCAL_CODECAPI_AVEncH264CABACEnable = {0xee6cad62, 0xd305, 0x4248, {0xa5, 0x0e, 0xe1, 0xb2, 0x55, 0xf7, 0xca, 0xf8}};

static SRWLOCK g_media_lock = SRWLOCK_INIT;
static LONG g_media_ref = 0;

static int32_t rmtdesk_media_init(void) {
    /* COM initialization is per-thread on Windows; always initialize on calling thread. */
    (void)CoInitializeEx(NULL, COINIT_MULTITHREADED);
    AcquireSRWLockExclusive(&g_media_lock);
    if (g_media_ref == 0) {
        if (FAILED(MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET))) {
            ReleaseSRWLockExclusive(&g_media_lock);
            return RMTDESK_ERR_CODEC;
        }
    }
    g_media_ref++;
    ReleaseSRWLockExclusive(&g_media_lock);
    return RMTDESK_OK;
}

static void rmtdesk_media_shutdown(void) {
    AcquireSRWLockExclusive(&g_media_lock);
    if (g_media_ref > 0) {
        g_media_ref--;
        if (g_media_ref == 0) {
            MFShutdown();
        }
    }
    ReleaseSRWLockExclusive(&g_media_lock);
}

static void shutdown_mft_if_hw(IMFTransform* mft) {
    if (!mft) return;
    IMFShutdown* shut = NULL;
    if (SUCCEEDED(IMFTransform_QueryInterface(mft, &LOCAL_IID_IMFShutdown, (void**)&shut)) && shut) {
        IMFShutdown_Shutdown(shut);
        IMFShutdown_Release(shut);
    }
}

static inline uint64_t pack_u32_pair(uint32_t hi, uint32_t lo) {
    return ((uint64_t)hi << 32) | (uint64_t)lo;
}

static inline uint8_t clamp_u8(int v) {
    if (v < 0) return 0;
    if (v > 255) return 255;
    return (uint8_t)v;
}

/* SIMD SSE2 accelerated BGRA32 -> NV12 for 1:1 path, with fast fixed-point scaler for resize */
static void bgra_to_nv12(
    const uint8_t* bgra, uint32_t src_w, uint32_t src_h, uint32_t src_stride,
    uint8_t* nv12, uint32_t dst_w, uint32_t dst_h
) {
    uint8_t* y_plane = nv12;
    uint8_t* uv_plane = nv12 + (size_t)dst_w * (size_t)dst_h;

    if (src_w == dst_w && src_h == dst_h) {
#if RMTDESK_HAS_SSE2
        const __m128i k_yr = _mm_set1_epi16(66);
        const __m128i k_yg = _mm_set1_epi16(129);
        const __m128i k_yb = _mm_set1_epi16(25);
        const __m128i k_128 = _mm_set1_epi16(128);
        const __m128i k_16 = _mm_set1_epi16(16);
        const __m128i k_mask_lo8 = _mm_set1_epi32(0x000000FF);
#endif
        for (uint32_t y = 0; y < dst_h; y += 2) {
            const uint8_t* row0 = bgra + (size_t)y * src_stride;
            const uint8_t* row1 = bgra + (size_t)(y + 1) * src_stride;
            uint8_t* y0 = y_plane + (size_t)y * dst_w;
            uint8_t* y1 = y_plane + (size_t)(y + 1) * dst_w;
            uint8_t* uv = uv_plane + (size_t)(y >> 1) * dst_w;
            uint32_t x = 0;

#if RMTDESK_HAS_SSE2
            /* Process 8 pixels wide per iteration (16 luma + 4 chroma pairs) */
            for (; x + 8 <= dst_w; x += 8) {
                /* Row 0: 8 BGRA pixels = 2 x 128-bit loads */
                __m128i a0 = _mm_loadu_si128((const __m128i*)(row0 + x * 4));
                __m128i a1 = _mm_loadu_si128((const __m128i*)(row0 + x * 4 + 16));
                __m128i b0_lo = _mm_and_si128(a0, k_mask_lo8);
                __m128i b0_hi = _mm_and_si128(a1, k_mask_lo8);
                __m128i g0_lo = _mm_and_si128(_mm_srli_epi32(a0, 8), k_mask_lo8);
                __m128i g0_hi = _mm_and_si128(_mm_srli_epi32(a1, 8), k_mask_lo8);
                __m128i r0_lo = _mm_and_si128(_mm_srli_epi32(a0, 16), k_mask_lo8);
                __m128i r0_hi = _mm_and_si128(_mm_srli_epi32(a1, 16), k_mask_lo8);
                __m128i b0 = _mm_packs_epi32(b0_lo, b0_hi);
                __m128i g0 = _mm_packs_epi32(g0_lo, g0_hi);
                __m128i r0 = _mm_packs_epi32(r0_lo, r0_hi);

                __m128i luma0 = _mm_add_epi16(
                    _mm_srli_epi16(
                        _mm_add_epi16(
                            _mm_add_epi16(_mm_mullo_epi16(r0, k_yr), _mm_mullo_epi16(g0, k_yg)),
                            _mm_add_epi16(_mm_mullo_epi16(b0, k_yb), k_128)
                        ), 8), k_16);
                _mm_storel_epi64((__m128i*)(y0 + x), _mm_packus_epi16(luma0, luma0));

                /* Row 1 */
                __m128i c0 = _mm_loadu_si128((const __m128i*)(row1 + x * 4));
                __m128i c1 = _mm_loadu_si128((const __m128i*)(row1 + x * 4 + 16));
                __m128i b1_lo = _mm_and_si128(c0, k_mask_lo8);
                __m128i b1_hi = _mm_and_si128(c1, k_mask_lo8);
                __m128i g1_lo = _mm_and_si128(_mm_srli_epi32(c0, 8), k_mask_lo8);
                __m128i g1_hi = _mm_and_si128(_mm_srli_epi32(c1, 8), k_mask_lo8);
                __m128i r1_lo = _mm_and_si128(_mm_srli_epi32(c0, 16), k_mask_lo8);
                __m128i r1_hi = _mm_and_si128(_mm_srli_epi32(c1, 16), k_mask_lo8);
                __m128i b1 = _mm_packs_epi32(b1_lo, b1_hi);
                __m128i g1 = _mm_packs_epi32(g1_lo, g1_hi);
                __m128i r1 = _mm_packs_epi32(r1_lo, r1_hi);

                __m128i luma1 = _mm_add_epi16(
                    _mm_srli_epi16(
                        _mm_add_epi16(
                            _mm_add_epi16(_mm_mullo_epi16(r1, k_yr), _mm_mullo_epi16(g1, k_yg)),
                            _mm_add_epi16(_mm_mullo_epi16(b1, k_yb), k_128)
                        ), 8), k_16);
                _mm_storel_epi64((__m128i*)(y1 + x), _mm_packus_epi16(luma1, luma1));

                /* 4 chroma UV pairs from 2x2 averages */
                __m128i rsum = _mm_add_epi16(r0, r1);
                __m128i gsum = _mm_add_epi16(g0, g1);
                __m128i bsum = _mm_add_epi16(b0, b1);
                int16_t rs[8], gs[8], bs[8];
                _mm_storeu_si128((__m128i*)rs, rsum);
                _mm_storeu_si128((__m128i*)gs, gsum);
                _mm_storeu_si128((__m128i*)bs, bsum);
                for (uint32_t k = 0; k < 8; k += 2) {
                    int r = (rs[k] + rs[k + 1] + 2) >> 2;
                    int g = (gs[k] + gs[k + 1] + 2) >> 2;
                    int b = (bs[k] + bs[k + 1] + 2) >> 2;
                    uv[x + k]     = clamp_u8(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128);
                    uv[x + k + 1] = clamp_u8(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128);
                }
            }
#endif
            for (; x < dst_w; x += 2) {
                const uint8_t* p00 = row0 + x * 4;
                const uint8_t* p01 = p00 + 4;
                const uint8_t* p10 = row1 + x * 4;
                const uint8_t* p11 = p10 + 4;

                int b00 = p00[0], g00 = p00[1], r00 = p00[2];
                int b01 = p01[0], g01 = p01[1], r01 = p01[2];
                int b10 = p10[0], g10 = p10[1], r10 = p10[2];
                int b11 = p11[0], g11 = p11[1], r11 = p11[2];

                y0[x]     = clamp_u8(((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16);
                y0[x + 1] = clamp_u8(((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16);
                y1[x]     = clamp_u8(((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16);
                y1[x + 1] = clamp_u8(((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16);

                int r = (r00 + r01 + r10 + r11 + 2) >> 2;
                int g = (g00 + g01 + g10 + g11 + 2) >> 2;
                int b = (b00 + b01 + b10 + b11 + 2) >> 2;

                uv[x]     = clamp_u8(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128);
                uv[x + 1] = clamp_u8(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128);
            }
        }
    } else {
        uint64_t step_x = ((uint64_t)src_w << 16) / dst_w;
        uint64_t step_y = ((uint64_t)src_h << 16) / dst_h;

        for (uint32_t y = 0; y < dst_h; y += 2) {
            uint32_t sy0 = (uint32_t)((((uint64_t)y * step_y) + 0x8000) >> 16);
            uint32_t sy1 = (uint32_t)((((uint64_t)(y + 1) * step_y) + 0x8000) >> 16);
            if (sy0 >= src_h) sy0 = src_h - 1;
            if (sy1 >= src_h) sy1 = src_h - 1;

            const uint8_t* row0 = bgra + (size_t)sy0 * src_stride;
            const uint8_t* row1 = bgra + (size_t)sy1 * src_stride;
            uint8_t* y0 = y_plane + (size_t)y * dst_w;
            uint8_t* y1 = y_plane + (size_t)(y + 1) * dst_w;
            uint8_t* uv = uv_plane + (size_t)(y >> 1) * dst_w;

            for (uint32_t x = 0; x < dst_w; x += 2) {
                uint32_t sx0 = (uint32_t)((((uint64_t)x * step_x) + 0x8000) >> 16);
                uint32_t sx1 = (uint32_t)((((uint64_t)(x + 1) * step_x) + 0x8000) >> 16);
                if (sx0 >= src_w) sx0 = src_w - 1;
                if (sx1 >= src_w) sx1 = src_w - 1;

                const uint8_t* p00 = row0 + (size_t)sx0 * 4;
                const uint8_t* p01 = row0 + (size_t)sx1 * 4;
                const uint8_t* p10 = row1 + (size_t)sx0 * 4;
                const uint8_t* p11 = row1 + (size_t)sx1 * 4;

                int b00 = p00[0], g00 = p00[1], r00 = p00[2];
                int b01 = p01[0], g01 = p01[1], r01 = p01[2];
                int b10 = p10[0], g10 = p10[1], r10 = p10[2];
                int b11 = p11[0], g11 = p11[1], r11 = p11[2];

                y0[x]     = clamp_u8(((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16);
                y0[x + 1] = clamp_u8(((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16);
                y1[x]     = clamp_u8(((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16);
                y1[x + 1] = clamp_u8(((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16);

                int r = (r00 + r01 + r10 + r11 + 2) >> 2;
                int g = (g00 + g01 + g10 + g11 + 2) >> 2;
                int b = (b00 + b01 + b10 + b11 + 2) >> 2;

                uv[x]     = clamp_u8(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128);
                uv[x + 1] = clamp_u8(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128);
            }
        }
    }
}

/* SIMD SSE2 accelerated NV12 -> RGBA32 (8 pixels per iteration) */
static void nv12_to_rgba(
    const uint8_t* y_plane, uint32_t y_stride,
    const uint8_t* uv_plane, uint32_t uv_stride,
    uint8_t* rgba, uint32_t width, uint32_t height
) {
#if RMTDESK_HAS_SSE2
    const __m128i zero = _mm_setzero_si128();
    const __m128i k_16 = _mm_set1_epi16(16);
    const __m128i k_128 = _mm_set1_epi16(128);
    const __m128i k_c298 = _mm_set1_epi16(298);
    const __m128i k_e409 = _mm_set1_epi16(409);
    const __m128i k_d100 = _mm_set1_epi16(100);
    const __m128i k_e208 = _mm_set1_epi16(208);
    const __m128i k_d516 = _mm_set1_epi16(516);
    const __m128i k_alpha = _mm_set1_epi8((char)0xFF);
#endif

    for (uint32_t y = 0; y < height; y++) {
        const uint8_t* y_row = y_plane + (size_t)y * y_stride;
        const uint8_t* uv_row = uv_plane + (size_t)(y >> 1) * uv_stride;
        uint8_t* dst = rgba + (size_t)y * width * 4;
        uint32_t x = 0;

#if RMTDESK_HAS_SSE2
        for (; x + 8 <= width; x += 8) {
            /* Load 8 Y bytes -> 8 x i16 */
            __m128i y8 = _mm_loadl_epi64((const __m128i*)(y_row + x));
            __m128i c = _mm_sub_epi16(_mm_unpacklo_epi8(y8, zero), k_16);

            /* Load 8 interleaved UV bytes (u0,v0,u1,v1,u2,v2,u3,v3) */
            __m128i uv8 = _mm_loadl_epi64((const __m128i*)(uv_row + x));
            __m128i uv16 = _mm_unpacklo_epi8(uv8, zero); /* u0,v0,u1,v1,u2,v2,u3,v3 */
            /* Duplicate each U and V across adjacent pixels */
            __m128i u_raw = _mm_and_si128(uv16, _mm_set1_epi32(0x0000FFFF));
            __m128i u_dup = _mm_or_si128(u_raw, _mm_slli_epi32(u_raw, 16));
            __m128i v_raw = _mm_srli_epi32(uv16, 16);
            __m128i v_dup = _mm_or_si128(v_raw, _mm_slli_epi32(v_raw, 16));

            __m128i d = _mm_sub_epi16(u_dup, k_128);
            __m128i e = _mm_sub_epi16(v_dup, k_128);

            /* Note: use >> 1 before mul to guarantee no 16-bit signed overflow (298*239 = 71222 > 32767!) */
            /* Compute in 32-bit for exactness: split lo4 / hi4 or use scaled 7-bit coeffs: */
            /* 149*C + 204*E + 64 >> 7 (max 149*239 + 204*128 = 61723 -> split lo/hi 32-bit for 100% precision!) */
            __m128i c_lo = _mm_srai_epi32(_mm_unpacklo_epi16(zero, c), 16);
            __m128i c_hi = _mm_srai_epi32(_mm_unpackhi_epi16(zero, c), 16);
            __m128i d_lo = _mm_srai_epi32(_mm_unpacklo_epi16(zero, d), 16);
            __m128i d_hi = _mm_srai_epi32(_mm_unpackhi_epi16(zero, d), 16);
            __m128i e_lo = _mm_srai_epi32(_mm_unpacklo_epi16(zero, e), 16);
            __m128i e_hi = _mm_srai_epi32(_mm_unpackhi_epi16(zero, e), 16);

            /* Scalar-free exact 16->32 multiply via _mm_madd_epi16 */
            __m128i ce_lo = _mm_unpacklo_epi16(c, e);
            __m128i ce_hi = _mm_unpackhi_epi16(c, e);
            __m128i cd_lo = _mm_unpacklo_epi16(c, d);
            __m128i cd_hi = _mm_unpackhi_epi16(c, d);
            __m128i de_lo = _mm_unpacklo_epi16(d, e);
            __m128i de_hi = _mm_unpackhi_epi16(d, e);
            (void)c_lo; (void)c_hi; (void)d_lo; (void)d_hi; (void)e_lo; (void)e_hi;
            (void)k_c298; (void)k_e409; (void)k_d100; (void)k_e208; (void)k_d516;

            const __m128i coeff_r = _mm_set_epi16(409, 298, 409, 298, 409, 298, 409, 298);
            const __m128i coeff_b = _mm_set_epi16(516, 298, 516, 298, 516, 298, 516, 298);
            const __m128i coeff_g_de = _mm_set_epi16(-208, -100, -208, -100, -208, -100, -208, -100);
            const __m128i coeff_c298 = _mm_set_epi16(0, 298, 0, 298, 0, 298, 0, 298);
            const __m128i round128 = _mm_set1_epi32(128);

            __m128i r_lo32 = _mm_srai_epi32(_mm_add_epi32(_mm_madd_epi16(ce_lo, coeff_r), round128), 8);
            __m128i r_hi32 = _mm_srai_epi32(_mm_add_epi32(_mm_madd_epi16(ce_hi, coeff_r), round128), 8);
            __m128i b_lo32 = _mm_srai_epi32(_mm_add_epi32(_mm_madd_epi16(cd_lo, coeff_b), round128), 8);
            __m128i b_hi32 = _mm_srai_epi32(_mm_add_epi32(_mm_madd_epi16(cd_hi, coeff_b), round128), 8);
            __m128i g_lo32 = _mm_srai_epi32(_mm_add_epi32(_mm_add_epi32(_mm_madd_epi16(cd_lo, coeff_c298), _mm_madd_epi16(de_lo, coeff_g_de)), round128), 8);
            __m128i g_hi32 = _mm_srai_epi32(_mm_add_epi32(_mm_add_epi32(_mm_madd_epi16(cd_hi, coeff_c298), _mm_madd_epi16(de_hi, coeff_g_de)), round128), 8);

            __m128i r8 = _mm_packus_epi16(_mm_packs_epi32(r_lo32, r_hi32), zero);
            __m128i g8 = _mm_packus_epi16(_mm_packs_epi32(g_lo32, g_hi32), zero);
            __m128i b8 = _mm_packus_epi16(_mm_packs_epi32(b_lo32, b_hi32), zero);

            __m128i rg = _mm_unpacklo_epi8(r8, g8);
            __m128i ba = _mm_unpacklo_epi8(b8, k_alpha);
            __m128i rgba0 = _mm_unpacklo_epi16(rg, ba);
            __m128i rgba1 = _mm_unpackhi_epi16(rg, ba);

            _mm_storeu_si128((__m128i*)(dst + x * 4), rgba0);
            _mm_storeu_si128((__m128i*)(dst + x * 4 + 16), rgba1);
        }
#endif
        for (; x < width; x++) {
            int c = (int)y_row[x] - 16;
            int uv_idx = (int)(x & ~1u);
            int d = (int)uv_row[uv_idx] - 128;
            int e = (int)uv_row[uv_idx + 1] - 128;
            int c298 = 298 * c;
            dst[x * 4 + 0] = clamp_u8((c298 + 409 * e + 128) >> 8);
            dst[x * 4 + 1] = clamp_u8((c298 - 100 * d - 208 * e + 128) >> 8);
            dst[x * 4 + 2] = clamp_u8((c298 + 516 * d + 128) >> 8);
            dst[x * 4 + 3] = 255;
        }
    }
}

static void inspect_annexb(const uint8_t* data, uint32_t len, int* has_idr, int* has_sps) {
    *has_idr = 0;
    *has_sps = 0;
    uint32_t i = 0;
    while (i + 4 <= len) {
        if (data[i] == 0 && data[i + 1] == 0) {
            uint32_t sc = 0;
            if (data[i + 2] == 1) sc = 3;
            else if (data[i + 2] == 0 && i + 4 < len && data[i + 3] == 1) sc = 4;
            if (sc > 0 && i + sc < len) {
                uint8_t nal_type = data[i + sc] & 0x1F;
                if (nal_type == 5) *has_idr = 1;
                if (nal_type == 7) *has_sps = 1;
                i += sc + 1;
                continue;
            }
        }
        i++;
    }
}

/* ==================== H.264 ENCODER (ASYNC HARDWARE MFT + INBOX FALLBACK) ==================== */

struct RmtdeskH264Encoder {
    IMFTransform* mft;
    IMFMediaEventGenerator* ev_gen; /* Non-NULL for Async Hardware MFTs (NVENC / QSV / AMF) */
    ICodecAPI* codec_api;
    uint32_t width;
    uint32_t height;
    uint32_t fps;
    uint32_t bitrate_bps;
    int32_t is_hardware;
    int32_t is_async;
    int32_t pending_need_input;
    int32_t output_provided_by_mft;
    char friendly_name[96];

    uint8_t* nv12_buf;
    size_t nv12_size;

    uint8_t* out_buf;
    size_t out_cap;
    uint32_t out_len;

    uint8_t* sps_pps_buf;
    uint32_t sps_pps_len;
};

static void set_codec_u32(ICodecAPI* api, const GUID* prop, uint32_t val) {
    if (!api) return;
    VARIANT v;
    VariantInit(&v);
    v.vt = VT_UI4;
    v.ulVal = val;
    ICodecAPI_SetValue(api, prop, &v);
}

static void set_codec_bool(ICodecAPI* api, const GUID* prop, BOOL val) {
    if (!api) return;
    VARIANT v;
    VariantInit(&v);
    v.vt = VT_BOOL;
    v.boolVal = val ? VARIANT_TRUE : VARIANT_FALSE;
    ICodecAPI_SetValue(api, prop, &v);
}

static int ensure_out_cap(uint8_t** buf, size_t* cap, size_t needed) {
    if (needed == 0 || needed > (256u * 1024u * 1024u)) return RMTDESK_ERR_OOM;
    if (needed <= *cap) return RMTDESK_OK;
    size_t next = (*cap == 0) ? 65536 : *cap;
    while (next < needed) {
        if (next > SIZE_MAX / 2) {
            next = needed;
            break;
        }
        next *= 2;
    }
    uint8_t* p = (uint8_t*)realloc(*buf, next);
    if (!p) return RMTDESK_ERR_OOM;
    *buf = p;
    *cap = next;
    return RMTDESK_OK;
}

static int configure_encoder_mft(RmtdeskH264Encoder* enc, IMFTransform* mft, int32_t is_hw) {
    IMFAttributes* attrs = NULL;
    int32_t is_async = 0;
    IMFMediaEventGenerator* ev_gen = NULL;

    if (SUCCEEDED(IMFTransform_GetAttributes(mft, &attrs)) && attrs) {
        UINT32 async_val = 0;
        if (SUCCEEDED(IMFAttributes_GetUINT32(attrs, &LOCAL_MF_TRANSFORM_ASYNC, &async_val)) && async_val) {
            is_async = 1;
            if (FAILED(IMFAttributes_SetUINT32(attrs, &LOCAL_MF_TRANSFORM_ASYNC_UNLOCK, TRUE))) {
                IMFAttributes_Release(attrs);
                return RMTDESK_ERR_CODEC;
            }
        }
        IMFAttributes_SetUINT32(attrs, &LOCAL_MF_LOW_LATENCY, TRUE);
        IMFAttributes_Release(attrs);
    }

    if (is_async) {
        if (FAILED(IMFTransform_QueryInterface(mft, &LOCAL_IID_IMFMediaEventGenerator, (void**)&ev_gen)) || !ev_gen) {
            return RMTDESK_ERR_CODEC;
        }
    }

    ICodecAPI* api = NULL;
    if (SUCCEEDED(IMFTransform_QueryInterface(mft, &LOCAL_IID_ICodecAPI, (void**)&api)) && api) {
        set_codec_bool(api, &LOCAL_CODECAPI_AVLowLatencyMode, TRUE);
        set_codec_u32(api, &LOCAL_CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR);
        set_codec_u32(api, &LOCAL_CODECAPI_AVEncCommonMeanBitRate, enc->bitrate_bps);
        set_codec_u32(api, &LOCAL_CODECAPI_AVEncMPVGOPSize, enc->fps * 2);
        set_codec_u32(api, &LOCAL_CODECAPI_AVEncCommonQualityVsSpeed, 25);
        set_codec_bool(api, &LOCAL_CODECAPI_AVEncH264CABACEnable, FALSE);
    }

    IMFMediaType* out_type = NULL;
    if (FAILED(MFCreateMediaType(&out_type)) || !out_type) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }
    IMFMediaType_SetGUID(out_type, &LOCAL_MF_MT_MAJOR_TYPE, &LOCAL_MFMediaType_Video);
    IMFMediaType_SetGUID(out_type, &LOCAL_MF_MT_SUBTYPE, &LOCAL_MFVideoFormat_H264);
    IMFMediaType_SetUINT32(out_type, &LOCAL_MF_MT_AVG_BITRATE, enc->bitrate_bps);
    IMFMediaType_SetUINT32(out_type, &LOCAL_MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    IMFMediaType_SetUINT64(out_type, &LOCAL_MF_MT_FRAME_SIZE, pack_u32_pair(enc->width, enc->height));
    IMFMediaType_SetUINT64(out_type, &LOCAL_MF_MT_FRAME_RATE, pack_u32_pair(enc->fps, 1));
    IMFMediaType_SetUINT32(out_type, &LOCAL_MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base);

    HRESULT hr = IMFTransform_SetOutputType(mft, 0, out_type, 0);
    IMFMediaType_Release(out_type);
    if (FAILED(hr)) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }

    IMFMediaType* in_type = NULL;
    if (FAILED(MFCreateMediaType(&in_type)) || !in_type) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }
    IMFMediaType_SetGUID(in_type, &LOCAL_MF_MT_MAJOR_TYPE, &LOCAL_MFMediaType_Video);
    IMFMediaType_SetGUID(in_type, &LOCAL_MF_MT_SUBTYPE, &LOCAL_MFVideoFormat_NV12);
    IMFMediaType_SetUINT32(in_type, &LOCAL_MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    IMFMediaType_SetUINT64(in_type, &LOCAL_MF_MT_FRAME_SIZE, pack_u32_pair(enc->width, enc->height));
    IMFMediaType_SetUINT64(in_type, &LOCAL_MF_MT_FRAME_RATE, pack_u32_pair(enc->fps, 1));

    hr = IMFTransform_SetInputType(mft, 0, in_type, 0);
    IMFMediaType_Release(in_type);
    if (FAILED(hr)) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }

    MFT_OUTPUT_STREAM_INFO osi;
    ZeroMemory(&osi, sizeof(osi));
    if (SUCCEEDED(IMFTransform_GetOutputStreamInfo(mft, 0, &osi))) {
        enc->output_provided_by_mft = (osi.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)) ? 1 : 0;
    }

    if (FAILED(IMFTransform_ProcessMessage(mft, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0))) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }
    if (FAILED(IMFTransform_ProcessMessage(mft, MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0))) {
        if (api) ICodecAPI_Release(api);
        if (ev_gen) IMFMediaEventGenerator_Release(ev_gen);
        return RMTDESK_ERR_CODEC;
    }

    enc->mft = mft;
    enc->ev_gen = ev_gen;
    enc->codec_api = api;
    enc->is_hardware = is_hw;
    enc->is_async = is_async;
    enc->pending_need_input = 0;
    return RMTDESK_OK;
}

RmtdeskH264Encoder* rmtdesk_h264_encoder_create(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_bps) {
    if (width < 64 || height < 64 || width > 8192 || height > 8192 || fps == 0 || bitrate_bps == 0) return NULL;
    if (rmtdesk_media_init() != RMTDESK_OK) return NULL;

    width &= ~1u;
    height &= ~1u;

    RmtdeskH264Encoder* enc = (RmtdeskH264Encoder*)calloc(1, sizeof(RmtdeskH264Encoder));
    if (!enc) { rmtdesk_media_shutdown(); return NULL; }
    enc->width = width;
    enc->height = height;
    enc->fps = fps;
    enc->bitrate_bps = bitrate_bps;
    enc->nv12_size = (size_t)width * (size_t)height * 3 / 2;
    enc->nv12_buf = (uint8_t*)malloc(enc->nv12_size);
    if (!enc->nv12_buf) { free(enc); rmtdesk_media_shutdown(); return NULL; }

    /* 1. Try Hardware H.264 MFTs (NVENC / Intel QSV / AMD AMF — typically Async MFTs!) */
    MFT_REGISTER_TYPE_INFO in_info = { LOCAL_MFMediaType_Video, LOCAL_MFVideoFormat_NV12 };
    MFT_REGISTER_TYPE_INFO out_info = { LOCAL_MFMediaType_Video, LOCAL_MFVideoFormat_H264 };
    IMFActivate** activates = NULL;
    UINT32 count = 0;
    if (SUCCEEDED(MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            &in_info, &out_info, &activates, &count))) {
        for (UINT32 i = 0; i < count; i++) {
            if (!enc->mft) {
                wchar_t wname[96] = {0};
                UINT32 wlen = 0;
                char utf8_name[96] = "Hardware H.264 MFT";
                if (SUCCEEDED(IMFActivate_GetString(activates[i], &LOCAL_MFT_FRIENDLY_NAME_Attribute, wname, 95, &wlen))) {
                    int converted = WideCharToMultiByte(CP_UTF8, 0, wname, -1, utf8_name, sizeof(utf8_name), NULL, NULL);
                    if (converted <= 0) {
                        snprintf(utf8_name, sizeof(utf8_name), "Hardware H.264 MFT");
                    } else {
                        utf8_name[sizeof(utf8_name) - 1] = '\0';
                    }
                }
                IMFTransform* mft = NULL;
                if (SUCCEEDED(IMFActivate_ActivateObject(activates[i], &LOCAL_IID_IMFTransform, (void**)&mft)) && mft) {
                    if (configure_encoder_mft(enc, mft, 1) == RMTDESK_OK) {
                        snprintf(enc->friendly_name, sizeof(enc->friendly_name), "%s", utf8_name);
                    } else {
                        shutdown_mft_if_hw(mft);
                        IMFTransform_Release(mft);
                        IMFActivate_ShutdownObject(activates[i]);
                    }
                }
            }
            IMFActivate_Release(activates[i]);
        }
        CoTaskMemFree(activates);
    }

    /* 2. Fallback to reliable Windows inbox H.264 encoder MFT */
    if (!enc->mft) {
        IMFTransform* mft = NULL;
        HRESULT hr = CoCreateInstance(&LOCAL_CLSID_CMSH264EncoderMFT, NULL, CLSCTX_INPROC_SERVER, &LOCAL_IID_IMFTransform, (void**)&mft);
        if (FAILED(hr) || !mft || configure_encoder_mft(enc, mft, 0) != RMTDESK_OK) {
            if (mft) IMFTransform_Release(mft);
            free(enc->nv12_buf);
            free(enc);
            rmtdesk_media_shutdown();
            return NULL;
        }
        snprintf(enc->friendly_name, sizeof(enc->friendly_name), "Microsoft H.264 Software MFT");
    }

    return enc;
}

void rmtdesk_h264_encoder_destroy(RmtdeskH264Encoder* enc) {
    if (!enc) return;
    if (enc->mft) {
        IMFTransform_ProcessMessage(enc->mft, MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        if (enc->is_hardware) shutdown_mft_if_hw(enc->mft);
        IMFTransform_Release(enc->mft);
    }
    if (enc->ev_gen) IMFMediaEventGenerator_Release(enc->ev_gen);
    if (enc->codec_api) ICodecAPI_Release(enc->codec_api);
    free(enc->nv12_buf);
    free(enc->out_buf);
    free(enc->sps_pps_buf);
    free(enc);
    rmtdesk_media_shutdown();
}

int32_t rmtdesk_h264_encoder_is_hardware(const RmtdeskH264Encoder* enc) {
    return enc ? enc->is_hardware : 0;
}

int32_t rmtdesk_h264_encoder_name(const RmtdeskH264Encoder* enc, char* buf, uint32_t cap) {
    if (!enc || !buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    snprintf(buf, cap, "%s", enc->friendly_name);
    return RMTDESK_OK;
}

static int32_t rmtdesk_h264_encoder_force_keyframe(RmtdeskH264Encoder* enc) {
    if (!enc || !enc->codec_api) return RMTDESK_ERR_INVALID_ARG;
    set_codec_u32(enc->codec_api, &LOCAL_CODECAPI_AVEncVideoForceKeyFrame, 1);
    return RMTDESK_OK;
}

int32_t rmtdesk_h264_encoder_set_bitrate(RmtdeskH264Encoder* enc, uint32_t bitrate_bps) {
    if (!enc || !enc->codec_api || bitrate_bps < 200000) return RMTDESK_ERR_INVALID_ARG;
    enc->bitrate_bps = bitrate_bps;
    set_codec_u32(enc->codec_api, &LOCAL_CODECAPI_AVEncCommonMeanBitRate, bitrate_bps);
    return RMTDESK_OK;
}

static void maybe_cache_sps_pps(RmtdeskH264Encoder* enc, const uint8_t* data, uint32_t len) {
    uint32_t i = 0, end_of_params = 0;
    int found_sps = 0;
    while (i + 4 <= len) {
        if (data[i] == 0 && data[i + 1] == 0) {
            uint32_t sc = 0;
            if (data[i + 2] == 1) sc = 3;
            else if (data[i + 2] == 0 && i + 4 < len && data[i + 3] == 1) sc = 4;
            if (sc > 0 && i + sc < len) {
                uint8_t nal_type = data[i + sc] & 0x1F;
                if (nal_type == 7 || nal_type == 8) {
                    if (nal_type == 7) found_sps = 1;
                    i += sc + 1;
                    continue;
                } else {
                    if (found_sps) end_of_params = i;
                    break;
                }
            }
        }
        i++;
    }
    if (found_sps && end_of_params > 0 && end_of_params <= 1024) {
        uint8_t* copy = (uint8_t*)realloc(enc->sps_pps_buf, end_of_params);
        if (copy) {
            memcpy(copy, data, end_of_params);
            enc->sps_pps_buf = copy;
            enc->sps_pps_len = end_of_params;
        }
    }
}

static int pull_one_encoder_output(RmtdeskH264Encoder* enc, int32_t* is_key) {
    MFT_OUTPUT_DATA_BUFFER odb;
    ZeroMemory(&odb, sizeof(odb));
    IMFSample* allocated_sample = NULL;

    if (!enc->output_provided_by_mft) {
        MFT_OUTPUT_STREAM_INFO osi;
        ZeroMemory(&osi, sizeof(osi));
        IMFTransform_GetOutputStreamInfo(enc->mft, 0, &osi);
        DWORD alloc_size = osi.cbSize > 0 ? osi.cbSize : (DWORD)(enc->width * enc->height);
        IMFMediaBuffer* obuf = NULL;
        if (SUCCEEDED(MFCreateSample(&allocated_sample)) &&
            SUCCEEDED(MFCreateMemoryBuffer(alloc_size, &obuf))) {
            IMFSample_AddBuffer(allocated_sample, obuf);
            IMFMediaBuffer_Release(obuf);
            odb.pSample = allocated_sample;
        } else {
            if (allocated_sample) IMFSample_Release(allocated_sample);
            return RMTDESK_ERR_OOM;
        }
    }

    DWORD status = 0;
    HRESULT hr = IMFTransform_ProcessOutput(enc->mft, 0, 1, &odb, &status);
    if (odb.pEvents) IMFCollection_Release(odb.pEvents);

    if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) {
        if (allocated_sample) IMFSample_Release(allocated_sample);
        return RMTDESK_ERR_NEED_MORE;
    }
    if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
        if (allocated_sample) IMFSample_Release(allocated_sample);
        IMFMediaType* new_type = NULL;
        if (SUCCEEDED(IMFTransform_GetOutputAvailableType(enc->mft, 0, 0, &new_type)) && new_type) {
            IMFTransform_SetOutputType(enc->mft, 0, new_type, 0);
            IMFMediaType_Release(new_type);
        }
        return RMTDESK_ERR_NEED_MORE;
    }
    if (FAILED(hr)) {
        if (allocated_sample) IMFSample_Release(allocated_sample);
        return RMTDESK_ERR_CODEC;
    }

    if (odb.pSample) {
        UINT32 clean = 0;
        if (SUCCEEDED(IMFSample_GetUINT32(odb.pSample, &LOCAL_MFSampleExtension_CleanPoint, &clean)) && clean) {
            *is_key = 1;
        }
        IMFMediaBuffer* contig = NULL;
        if (SUCCEEDED(IMFSample_ConvertToContiguousBuffer(odb.pSample, &contig)) && contig) {
            BYTE* ptr = NULL;
            DWORD cur_len = 0;
            if (SUCCEEDED(IMFMediaBuffer_Lock(contig, &ptr, NULL, &cur_len)) && ptr && cur_len > 0) {
                if (ensure_out_cap(&enc->out_buf, &enc->out_cap, (size_t)enc->out_len + cur_len + 1024) == RMTDESK_OK) {
                    memcpy(enc->out_buf + enc->out_len, ptr, cur_len);
                    enc->out_len += cur_len;
                }
                IMFMediaBuffer_Unlock(contig);
            }
            IMFMediaBuffer_Release(contig);
        }
        IMFSample_Release(odb.pSample);
    } else if (allocated_sample) {
        IMFSample_Release(allocated_sample);
    }
    return RMTDESK_OK;
}

int32_t rmtdesk_h264_encoder_encode_bgra(
    RmtdeskH264Encoder* enc,
    const uint8_t* bgra, uint32_t src_width, uint32_t src_height, uint32_t src_stride,
    int64_t timestamp_100ns, int32_t force_keyframe,
    uint8_t** out_data, uint32_t* out_len, int32_t* out_is_keyframe
) {
    if (!enc || !bgra || !out_data || !out_len || !out_is_keyframe) return RMTDESK_ERR_INVALID_ARG;
    if (src_width == 0 || src_height == 0 || src_width > 8192 || src_height > 8192) return RMTDESK_ERR_INVALID_ARG;
    if ((uint64_t)src_stride < (uint64_t)src_width * 4u) return RMTDESK_ERR_INVALID_ARG;

    bgra_to_nv12(bgra, src_width, src_height, src_stride, enc->nv12_buf, enc->width, enc->height);

    IMFSample* in_sample = NULL;
    IMFMediaBuffer* in_buf = NULL;
    if (FAILED(MFCreateMemoryBuffer((DWORD)enc->nv12_size, &in_buf)) || !in_buf) return RMTDESK_ERR_CODEC;

    BYTE* dst_ptr = NULL;
    if (FAILED(IMFMediaBuffer_Lock(in_buf, &dst_ptr, NULL, NULL)) || !dst_ptr) {
        IMFMediaBuffer_Release(in_buf);
        return RMTDESK_ERR_CODEC;
    }
    memcpy(dst_ptr, enc->nv12_buf, enc->nv12_size);
    IMFMediaBuffer_Unlock(in_buf);
    IMFMediaBuffer_SetCurrentLength(in_buf, (DWORD)enc->nv12_size);

    if (FAILED(MFCreateSample(&in_sample)) || !in_sample) {
        IMFMediaBuffer_Release(in_buf);
        return RMTDESK_ERR_CODEC;
    }
    IMFSample_AddBuffer(in_sample, in_buf);
    IMFMediaBuffer_Release(in_buf);
    IMFSample_SetSampleTime(in_sample, timestamp_100ns);
    IMFSample_SetSampleDuration(in_sample, 10000000LL / (int64_t)enc->fps);

    enc->out_len = 0;
    int32_t is_key = 0;

    if (enc->is_async && enc->ev_gen) {
        /* Pump async hardware MFT events until ready for input */
        for (int wait_iter = 0; wait_iter < 256 && enc->pending_need_input <= 0; wait_iter++) {
            IMFMediaEvent* ev = NULL;
            HRESULT ehr = IMFMediaEventGenerator_GetEvent(enc->ev_gen, 0, &ev);
            if (FAILED(ehr) || !ev) {
                IMFSample_Release(in_sample);
                return RMTDESK_ERR_CODEC;
            }
            MediaEventType et = MEUnknown;
            IMFMediaEvent_GetType(ev, &et);
            IMFMediaEvent_Release(ev);
            if (et == METransformNeedInput) {
                enc->pending_need_input++;
            } else if (et == METransformHaveOutput) {
                int prc = pull_one_encoder_output(enc, &is_key);
                if (prc != RMTDESK_OK && prc != RMTDESK_ERR_NEED_MORE) {
                    IMFSample_Release(in_sample);
                    return prc;
                }
            } else if (et == MEError) {
                IMFSample_Release(in_sample);
                return RMTDESK_ERR_CODEC;
            }
        }
        if (enc->pending_need_input <= 0) {
            IMFSample_Release(in_sample);
            return RMTDESK_ERR_CODEC;
        }

        if (force_keyframe) rmtdesk_h264_encoder_force_keyframe(enc);
        enc->pending_need_input--;
        HRESULT hr = IMFTransform_ProcessInput(enc->mft, 0, in_sample, 0);
        IMFSample_Release(in_sample);
        if (FAILED(hr)) return RMTDESK_ERR_CODEC;

        /* Wait for output or next NeedInput (handles both 0-delay NVENC/QSV and 1-frame buffered HW MFTs) */
        if (enc->out_len == 0) {
            for (int iter = 0; iter < 8; iter++) {
                IMFMediaEvent* ev = NULL;
                HRESULT ehr = IMFMediaEventGenerator_GetEvent(enc->ev_gen, 0, &ev);
                if (FAILED(ehr) || !ev) break;
                MediaEventType et = MEUnknown;
                IMFMediaEvent_GetType(ev, &et);
                IMFMediaEvent_Release(ev);
                if (et == METransformHaveOutput) {
                    int prc = pull_one_encoder_output(enc, &is_key);
                    if (prc != RMTDESK_OK && prc != RMTDESK_ERR_NEED_MORE) return prc;
                    if (enc->out_len > 0) break;
                } else if (et == METransformNeedInput) {
                    enc->pending_need_input++;
                    /* Hardware encoder wants another frame before emitting output; return NEED_MORE */
                    break;
                } else if (et == MEError) {
                    return RMTDESK_ERR_CODEC;
                }
            }
        }
    } else {
        if (force_keyframe) rmtdesk_h264_encoder_force_keyframe(enc);
        HRESULT hr = IMFTransform_ProcessInput(enc->mft, 0, in_sample, 0);
        IMFSample_Release(in_sample);
        if (FAILED(hr) && hr != MF_E_NOTACCEPTING) return RMTDESK_ERR_CODEC;

        for (;;) {
            int rc = pull_one_encoder_output(enc, &is_key);
            if (rc == RMTDESK_ERR_NEED_MORE) break;
            if (rc != RMTDESK_OK) return rc;
        }
    }

    if (enc->out_len == 0) return RMTDESK_ERR_NEED_MORE;

    int has_idr = 0, has_sps = 0;
    inspect_annexb(enc->out_buf, enc->out_len, &has_idr, &has_sps);
    if (has_idr) is_key = 1;
    if (has_sps) {
        maybe_cache_sps_pps(enc, enc->out_buf, enc->out_len);
    } else if (is_key && enc->sps_pps_len > 0) {
        if (ensure_out_cap(&enc->out_buf, &enc->out_cap, (size_t)enc->out_len + enc->sps_pps_len) == RMTDESK_OK) {
            memmove(enc->out_buf + enc->sps_pps_len, enc->out_buf, enc->out_len);
            memcpy(enc->out_buf, enc->sps_pps_buf, enc->sps_pps_len);
            enc->out_len += enc->sps_pps_len;
        }
    }

    *out_data = enc->out_buf;
    *out_len = enc->out_len;
    *out_is_keyframe = is_key;
    return RMTDESK_OK;
}

/* ==================== H.264 DECODER ==================== */

struct RmtdeskH264Decoder {
    IMFTransform* mft;
    uint32_t coded_width;
    uint32_t coded_height;
    uint32_t display_width;
    uint32_t display_height;
    int32_t default_stride;
    int32_t output_provided_by_mft;
    uint8_t* rgba_buf;
    size_t rgba_cap;
};

static int configure_decoder_output_nv12(RmtdeskH264Decoder* dec) {
    for (DWORD idx = 0; ; idx++) {
        IMFMediaType* mt = NULL;
        HRESULT hr = IMFTransform_GetOutputAvailableType(dec->mft, 0, idx, &mt);
        if (FAILED(hr) || !mt) break;

        GUID sub;
        ZeroMemory(&sub, sizeof(sub));
        if (SUCCEEDED(IMFMediaType_GetGUID(mt, &LOCAL_MF_MT_SUBTYPE, &sub)) &&
            memcmp(&sub, &LOCAL_MFVideoFormat_NV12, sizeof(GUID)) == 0) {
            if (SUCCEEDED(IMFTransform_SetOutputType(dec->mft, 0, mt, 0))) {
                UINT64 fsize = 0;
                if (SUCCEEDED(IMFMediaType_GetUINT64(mt, &LOCAL_MF_MT_FRAME_SIZE, &fsize))) {
                    dec->coded_width = (uint32_t)(fsize >> 32);
                    dec->coded_height = (uint32_t)(fsize & 0xFFFFFFFFu);
                    dec->display_width = dec->coded_width;
                    dec->display_height = dec->coded_height;
                }
                MFVideoArea area;
                UINT32 area_sz = 0;
                if (SUCCEEDED(IMFMediaType_GetBlob(mt, &LOCAL_MF_MT_MINIMUM_DISPLAY_APERTURE, (UINT8*)&area, sizeof(area), &area_sz)) &&
                    area_sz == sizeof(area) && area.Area.cx > 0 && area.Area.cy > 0) {
                    dec->display_width = (uint32_t)area.Area.cx;
                    dec->display_height = (uint32_t)area.Area.cy;
                }
                UINT32 stride_u32 = 0;
                if (SUCCEEDED(IMFMediaType_GetUINT32(mt, &LOCAL_MF_MT_DEFAULT_STRIDE, &stride_u32)) && stride_u32 > 0) {
                    dec->default_stride = (int32_t)stride_u32;
                } else {
                    dec->default_stride = (int32_t)dec->coded_width;
                }
                MFT_OUTPUT_STREAM_INFO osi;
                ZeroMemory(&osi, sizeof(osi));
                if (SUCCEEDED(IMFTransform_GetOutputStreamInfo(dec->mft, 0, &osi))) {
                    dec->output_provided_by_mft = (osi.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)) ? 1 : 0;
                }
                IMFMediaType_Release(mt);
                return RMTDESK_OK;
            }
        }
        IMFMediaType_Release(mt);
    }
    return RMTDESK_ERR_CODEC;
}

RmtdeskH264Decoder* rmtdesk_h264_decoder_create(void) {
    if (rmtdesk_media_init() != RMTDESK_OK) return NULL;
    IMFTransform* mft = NULL;
    if (FAILED(CoCreateInstance(&LOCAL_CLSID_CMSH264DecoderMFT, NULL, CLSCTX_INPROC_SERVER, &LOCAL_IID_IMFTransform, (void**)&mft)) || !mft) {
        rmtdesk_media_shutdown();
        return NULL;
    }

    IMFAttributes* attrs = NULL;
    if (SUCCEEDED(IMFTransform_GetAttributes(mft, &attrs)) && attrs) {
        IMFAttributes_SetUINT32(attrs, &LOCAL_MF_LOW_LATENCY, TRUE);
        IMFAttributes_Release(attrs);
    }
    ICodecAPI* api = NULL;
    if (SUCCEEDED(IMFTransform_QueryInterface(mft, &LOCAL_IID_ICodecAPI, (void**)&api)) && api) {
        set_codec_bool(api, &LOCAL_CODECAPI_AVLowLatencyMode, TRUE);
        ICodecAPI_Release(api);
    }

    IMFMediaType* in_type = NULL;
    if (FAILED(MFCreateMediaType(&in_type)) || !in_type) {
        IMFTransform_Release(mft);
        rmtdesk_media_shutdown();
        return NULL;
    }
    IMFMediaType_SetGUID(in_type, &LOCAL_MF_MT_MAJOR_TYPE, &LOCAL_MFMediaType_Video);
    IMFMediaType_SetGUID(in_type, &LOCAL_MF_MT_SUBTYPE, &LOCAL_MFVideoFormat_H264);
    HRESULT hr = IMFTransform_SetInputType(mft, 0, in_type, 0);
    IMFMediaType_Release(in_type);
    if (FAILED(hr)) { IMFTransform_Release(mft); rmtdesk_media_shutdown(); return NULL; }

    RmtdeskH264Decoder* dec = (RmtdeskH264Decoder*)calloc(1, sizeof(RmtdeskH264Decoder));
    if (!dec) { IMFTransform_Release(mft); rmtdesk_media_shutdown(); return NULL; }
    dec->mft = mft;
    configure_decoder_output_nv12(dec);
    IMFTransform_ProcessMessage(mft, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
    IMFTransform_ProcessMessage(mft, MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    return dec;
}

void rmtdesk_h264_decoder_destroy(RmtdeskH264Decoder* dec) {
    if (!dec) return;
    if (dec->mft) {
        IMFTransform_ProcessMessage(dec->mft, MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        IMFTransform_Release(dec->mft);
    }
    free(dec->rgba_buf);
    free(dec);
    rmtdesk_media_shutdown();
}

int32_t rmtdesk_h264_decoder_decode_rgba(
    RmtdeskH264Decoder* dec,
    const uint8_t* h264_data, uint32_t h264_len, int64_t timestamp_100ns,
    uint8_t** out_rgba, uint32_t* out_width, uint32_t* out_height
) {
    if (!dec || !h264_data || h264_len == 0 || !out_rgba || !out_width || !out_height) return RMTDESK_ERR_INVALID_ARG;

    IMFMediaBuffer* in_buf = NULL;
    IMFSample* in_sample = NULL;
    if (FAILED(MFCreateMemoryBuffer(h264_len, &in_buf)) || !in_buf) return RMTDESK_ERR_CODEC;
    BYTE* dst = NULL;
    if (FAILED(IMFMediaBuffer_Lock(in_buf, &dst, NULL, NULL)) || !dst) {
        IMFMediaBuffer_Release(in_buf);
        return RMTDESK_ERR_CODEC;
    }
    memcpy(dst, h264_data, h264_len);
    IMFMediaBuffer_Unlock(in_buf);
    IMFMediaBuffer_SetCurrentLength(in_buf, h264_len);

    if (FAILED(MFCreateSample(&in_sample)) || !in_sample) {
        IMFMediaBuffer_Release(in_buf);
        return RMTDESK_ERR_CODEC;
    }
    IMFSample_AddBuffer(in_sample, in_buf);
    IMFMediaBuffer_Release(in_buf);
    IMFSample_SetSampleTime(in_sample, timestamp_100ns);

    HRESULT hr = IMFTransform_ProcessInput(dec->mft, 0, in_sample, 0);
    IMFSample_Release(in_sample);
    if (FAILED(hr) && hr != MF_E_NOTACCEPTING) return RMTDESK_ERR_CODEC;

    int got_frame = 0;
    int stream_changes = 0;
    for (;;) {
        MFT_OUTPUT_DATA_BUFFER odb;
        ZeroMemory(&odb, sizeof(odb));
        IMFSample* allocated_sample = NULL;

        if (!dec->output_provided_by_mft) {
            MFT_OUTPUT_STREAM_INFO osi;
            ZeroMemory(&osi, sizeof(osi));
            IMFTransform_GetOutputStreamInfo(dec->mft, 0, &osi);
            uint64_t fallback_sz = ((uint64_t)dec->coded_width * (uint64_t)dec->coded_height * 3u) / 2u;
            DWORD sz = osi.cbSize > 0
                ? osi.cbSize
                : (fallback_sz <= UINT32_MAX ? (DWORD)fallback_sz : (DWORD)(1920u * 1088u * 3u / 2u));
            if (sz < 65536) sz = 1920 * 1088 * 3 / 2;
            IMFMediaBuffer* obuf = NULL;
            if (SUCCEEDED(MFCreateSample(&allocated_sample)) &&
                SUCCEEDED(MFCreateMemoryBuffer(sz, &obuf))) {
                IMFSample_AddBuffer(allocated_sample, obuf);
                IMFMediaBuffer_Release(obuf);
                odb.pSample = allocated_sample;
            } else {
                if (allocated_sample) IMFSample_Release(allocated_sample);
                return RMTDESK_ERR_OOM;
            }
        }

        DWORD status = 0;
        hr = IMFTransform_ProcessOutput(dec->mft, 0, 1, &odb, &status);
        if (odb.pEvents) IMFCollection_Release(odb.pEvents);

        if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
            if (allocated_sample) IMFSample_Release(allocated_sample);
            if (++stream_changes > 8) return RMTDESK_ERR_CODEC;
            if (configure_decoder_output_nv12(dec) != RMTDESK_OK) return RMTDESK_ERR_CODEC;
            continue;
        }
        if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) {
            if (allocated_sample) IMFSample_Release(allocated_sample);
            break;
        }
        if (FAILED(hr)) {
            if (allocated_sample) IMFSample_Release(allocated_sample);
            return RMTDESK_ERR_CODEC;
        }

        if (odb.pSample) {
            IMFMediaBuffer* buf = NULL;
            if (SUCCEEDED(IMFSample_ConvertToContiguousBuffer(odb.pSample, &buf)) && buf) {
                uint32_t disp_w = dec->display_width > 0 ? dec->display_width : dec->coded_width;
                uint32_t disp_h = dec->display_height > 0 ? dec->display_height : dec->coded_height;
                uint32_t aligned_w = (disp_w + 1u) & ~1u;
                if (disp_w > 0 && disp_h > 0 && disp_w <= 8192 && disp_h <= 8192 &&
                    dec->coded_height > 0 && disp_h <= dec->coded_height) {
                    size_t needed = (size_t)disp_w * (size_t)disp_h * 4;
                    if (ensure_out_cap(&dec->rgba_buf, &dec->rgba_cap, needed) == RMTDESK_OK) {
                        IMF2DBuffer* buf2d = NULL;
                        if (SUCCEEDED(IMFMediaBuffer_QueryInterface(buf, &LOCAL_IID_IMF2DBuffer, (void**)&buf2d)) && buf2d) {
                            BYTE* scan0 = NULL;
                            LONG pitch = 0;
                            if (SUCCEEDED(IMF2DBuffer_Lock2D(buf2d, &scan0, &pitch))) {
                                if (scan0 && pitch > 0 && (uint32_t)pitch >= aligned_w) {
                                    const uint8_t* uv = scan0 + (size_t)pitch * dec->coded_height;
                                    nv12_to_rgba(scan0, (uint32_t)pitch, uv, (uint32_t)pitch, dec->rgba_buf, disp_w, disp_h);
                                    got_frame = 1;
                                }
                                IMF2DBuffer_Unlock2D(buf2d);
                            }
                            IMF2DBuffer_Release(buf2d);
                        } else {
                            BYTE* ptr = NULL;
                            DWORD cur_len = 0;
                            if (SUCCEEDED(IMFMediaBuffer_Lock(buf, &ptr, NULL, &cur_len)) && ptr) {
                                uint32_t stride = dec->default_stride > 0 ? (uint32_t)dec->default_stride : dec->coded_width;
                                size_t uv_off = (size_t)stride * dec->coded_height;
                                size_t uv_rows = ((size_t)disp_h + 1u) / 2u;
                                if (stride >= aligned_w &&
                                    uv_off <= (size_t)cur_len &&
                                    (size_t)stride * uv_rows <= (size_t)cur_len - uv_off) {
                                    nv12_to_rgba(ptr, stride, ptr + uv_off, stride, dec->rgba_buf, disp_w, disp_h);
                                    got_frame = 1;
                                }
                                IMFMediaBuffer_Unlock(buf);
                            }
                        }
                    }
                }
                IMFMediaBuffer_Release(buf);
            }
            IMFSample_Release(odb.pSample);
        } else if (allocated_sample) {
            IMFSample_Release(allocated_sample);
        }
    }

    if (!got_frame) return RMTDESK_ERR_NEED_MORE;
    *out_rgba = dec->rgba_buf;
    *out_width = dec->display_width > 0 ? dec->display_width : dec->coded_width;
    *out_height = dec->display_height > 0 ? dec->display_height : dec->coded_height;
    return RMTDESK_OK;
}
