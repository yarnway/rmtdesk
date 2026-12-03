#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#define CINTERFACE

#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

/* Explicit WASAPI COM GUIDs */
static const GUID LOCAL_CLSID_MMDeviceEnumerator = {0xbcde0395, 0xe52f, 0x467c, {0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e}};
static const GUID LOCAL_IID_IMMDeviceEnumerator  = {0xa95664d2, 0x9614, 0x4f35, {0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6}};
static const GUID LOCAL_IID_IAudioClient         = {0x1cb9ad4c, 0xdbfa, 0x4c32, {0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2}};
static const GUID LOCAL_IID_IAudioCaptureClient  = {0xc8adbd64, 0xe71e, 0x48a0, {0xa4, 0xde, 0x18, 0x5c, 0x39, 0x5c, 0xd3, 0x17}};
static const GUID LOCAL_IID_IAudioRenderClient   = {0xf294acfc, 0x3146, 0x4483, {0xa7, 0xbf, 0xad, 0xdc, 0xa7, 0xc2, 0x60, 0xe2}};

#ifndef AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
#define AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM 0x80000000
#endif
#ifndef AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
#define AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY 0x08000000
#endif

static void fill_pcm_format(WAVEFORMATEX* wfx) {
    ZeroMemory(wfx, sizeof(*wfx));
    wfx->wFormatTag = WAVE_FORMAT_PCM;
    wfx->nChannels = RMTDESK_AUDIO_CHANNELS;
    wfx->nSamplesPerSec = RMTDESK_AUDIO_SAMPLE_RATE;
    wfx->wBitsPerSample = 16;
    wfx->nBlockAlign = (WORD)(wfx->nChannels * (wfx->wBitsPerSample / 8));
    wfx->nAvgBytesPerSec = wfx->nSamplesPerSec * wfx->nBlockAlign;
}

/* ==================== WASAPI LOOPBACK CAPTURER ==================== */

struct RmtdeskAudioCapturer {
    IMMDevice* device;
    IAudioClient* client;
    IAudioCaptureClient* capture;
    int16_t* ring;
    uint32_t ring_frames;
    uint32_t ring_cap;
};

RmtdeskAudioCapturer* rmtdesk_audio_capture_create(void) {
    (void)CoInitializeEx(NULL, COINIT_MULTITHREADED);

    IMMDeviceEnumerator* enumerator = NULL;
    HRESULT hr = CoCreateInstance(
        &LOCAL_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL,
        &LOCAL_IID_IMMDeviceEnumerator, (void**)&enumerator
    );
    if (FAILED(hr) || !enumerator) return NULL;

    IMMDevice* device = NULL;
    hr = IMMDeviceEnumerator_GetDefaultAudioEndpoint(enumerator, eRender, eConsole, &device);
    IMMDeviceEnumerator_Release(enumerator);
    if (FAILED(hr) || !device) return NULL;

    IAudioClient* client = NULL;
    hr = IMMDevice_Activate(device, &LOCAL_IID_IAudioClient, CLSCTX_ALL, NULL, (void**)&client);
    if (FAILED(hr) || !client) {
        IMMDevice_Release(device);
        return NULL;
    }

    WAVEFORMATEX wfx;
    fill_pcm_format(&wfx);
    DWORD flags = AUDCLNT_STREAMFLAGS_LOOPBACK |
                  AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
                  AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    REFERENCE_TIME hns_buf = 500000; /* 50 ms */
    hr = IAudioClient_Initialize(client, AUDCLNT_SHAREMODE_SHARED, flags, hns_buf, 0, &wfx, NULL);
    if (FAILED(hr)) {
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    IAudioCaptureClient* capture = NULL;
    hr = IAudioClient_GetService(client, &LOCAL_IID_IAudioCaptureClient, (void**)&capture);
    if (FAILED(hr) || !capture) {
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    hr = IAudioClient_Start(client);
    if (FAILED(hr)) {
        IAudioCaptureClient_Release(capture);
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    RmtdeskAudioCapturer* cap = (RmtdeskAudioCapturer*)calloc(1, sizeof(RmtdeskAudioCapturer));
    if (!cap) {
        IAudioClient_Stop(client);
        IAudioCaptureClient_Release(capture);
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }
    cap->device = device;
    cap->client = client;
    cap->capture = capture;
    cap->ring_cap = 9600; /* 200ms stereo buffer */
    cap->ring = (int16_t*)calloc((size_t)cap->ring_cap * RMTDESK_AUDIO_CHANNELS, sizeof(int16_t));
    if (!cap->ring) {
        rmtdesk_audio_capture_destroy(cap);
        return NULL;
    }
    return cap;
}

void rmtdesk_audio_capture_destroy(RmtdeskAudioCapturer* cap) {
    if (!cap) return;
    if (cap->client) {
        IAudioClient_Stop(cap->client);
    }
    if (cap->capture) IAudioCaptureClient_Release(cap->capture);
    if (cap->client) IAudioClient_Release(cap->client);
    if (cap->device) IMMDevice_Release(cap->device);
    free(cap->ring);
    free(cap);
}

int32_t rmtdesk_audio_capture_read(
    RmtdeskAudioCapturer* cap,
    int16_t* out_samples,
    uint32_t max_frames,
    uint32_t* out_frames
) {
    if (!cap || !out_samples || max_frames == 0 || !out_frames) return RMTDESK_ERR_INVALID_ARG;
    *out_frames = 0;

    /* Drain available WASAPI packets into internal ring */
    for (;;) {
        UINT32 packet_frames = 0;
        HRESULT hr = IAudioCaptureClient_GetNextPacketSize(cap->capture, &packet_frames);
        if (FAILED(hr)) return RMTDESK_ERR_ACCESS_LOST;
        if (packet_frames == 0) break;

        BYTE* data = NULL;
        UINT32 num_frames = 0;
        DWORD flags = 0;
        hr = IAudioCaptureClient_GetBuffer(cap->capture, &data, &num_frames, &flags, NULL, NULL);
        if (FAILED(hr)) break;

        if (num_frames > 0) {
            uint32_t avail_space = cap->ring_cap - cap->ring_frames;
            if (num_frames > avail_space) {
                /* Drop oldest audio to keep capture real-time */
                uint32_t drop = num_frames - avail_space;
                if (drop >= cap->ring_frames) {
                    cap->ring_frames = 0;
                } else {
                    memmove(
                        cap->ring,
                        cap->ring + (size_t)drop * RMTDESK_AUDIO_CHANNELS,
                        (size_t)(cap->ring_frames - drop) * RMTDESK_AUDIO_CHANNELS * sizeof(int16_t)
                    );
                    cap->ring_frames -= drop;
                }
            }
            uint32_t copy_frames = num_frames;
            if (copy_frames > cap->ring_cap - cap->ring_frames) {
                copy_frames = cap->ring_cap - cap->ring_frames;
            }
            int16_t* dst = cap->ring + (size_t)cap->ring_frames * RMTDESK_AUDIO_CHANNELS;
            size_t copy_bytes = (size_t)copy_frames * RMTDESK_AUDIO_CHANNELS * sizeof(int16_t);
            if ((flags & AUDCLNT_BUFFERFLAGS_SILENT) || !data) {
                ZeroMemory(dst, copy_bytes);
            } else {
                memcpy(dst, data, copy_bytes);
            }
            cap->ring_frames += copy_frames;
        }
        IAudioCaptureClient_ReleaseBuffer(cap->capture, num_frames);
    }

    if (cap->ring_frames == 0) return RMTDESK_ERR_NO_FRAME;

    uint32_t take = cap->ring_frames < max_frames ? cap->ring_frames : max_frames;
    memcpy(out_samples, cap->ring, (size_t)take * RMTDESK_AUDIO_CHANNELS * sizeof(int16_t));
    uint32_t rem = cap->ring_frames - take;
    if (rem > 0) {
        memmove(
            cap->ring,
            cap->ring + (size_t)take * RMTDESK_AUDIO_CHANNELS,
            (size_t)rem * RMTDESK_AUDIO_CHANNELS * sizeof(int16_t)
        );
    }
    cap->ring_frames = rem;
    *out_frames = take;
    return RMTDESK_OK;
}

/* ==================== WASAPI LOW-LATENCY AUDIO PLAYER ==================== */

struct RmtdeskAudioPlayer {
    IMMDevice* device;
    IAudioClient* client;
    IAudioRenderClient* render;
    UINT32 buffer_frames;
};

RmtdeskAudioPlayer* rmtdesk_audio_player_create(void) {
    (void)CoInitializeEx(NULL, COINIT_MULTITHREADED);

    IMMDeviceEnumerator* enumerator = NULL;
    HRESULT hr = CoCreateInstance(
        &LOCAL_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL,
        &LOCAL_IID_IMMDeviceEnumerator, (void**)&enumerator
    );
    if (FAILED(hr) || !enumerator) return NULL;

    IMMDevice* device = NULL;
    hr = IMMDeviceEnumerator_GetDefaultAudioEndpoint(enumerator, eRender, eConsole, &device);
    IMMDeviceEnumerator_Release(enumerator);
    if (FAILED(hr) || !device) return NULL;

    IAudioClient* client = NULL;
    hr = IMMDevice_Activate(device, &LOCAL_IID_IAudioClient, CLSCTX_ALL, NULL, (void**)&client);
    if (FAILED(hr) || !client) {
        IMMDevice_Release(device);
        return NULL;
    }

    WAVEFORMATEX wfx;
    fill_pcm_format(&wfx);
    DWORD flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    REFERENCE_TIME hns_buf = 800000; /* 80 ms jitter buffer */
    hr = IAudioClient_Initialize(client, AUDCLNT_SHAREMODE_SHARED, flags, hns_buf, 0, &wfx, NULL);
    if (FAILED(hr)) {
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    UINT32 buf_frames = 0;
    hr = IAudioClient_GetBufferSize(client, &buf_frames);
    if (FAILED(hr) || buf_frames == 0) {
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    IAudioRenderClient* render = NULL;
    hr = IAudioClient_GetService(client, &LOCAL_IID_IAudioRenderClient, (void**)&render);
    if (FAILED(hr) || !render) {
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    if (FAILED(IAudioClient_Start(client))) {
        IAudioRenderClient_Release(render);
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }

    RmtdeskAudioPlayer* p = (RmtdeskAudioPlayer*)calloc(1, sizeof(RmtdeskAudioPlayer));
    if (!p) {
        IAudioClient_Stop(client);
        IAudioRenderClient_Release(render);
        IAudioClient_Release(client);
        IMMDevice_Release(device);
        return NULL;
    }
    p->device = device;
    p->client = client;
    p->render = render;
    p->buffer_frames = buf_frames;
    return p;
}

void rmtdesk_audio_player_destroy(RmtdeskAudioPlayer* player) {
    if (!player) return;
    if (player->client) IAudioClient_Stop(player->client);
    if (player->render) IAudioRenderClient_Release(player->render);
    if (player->client) IAudioClient_Release(player->client);
    if (player->device) IMMDevice_Release(player->device);
    free(player);
}

int32_t rmtdesk_audio_player_write(
    RmtdeskAudioPlayer* player,
    const int16_t* samples,
    uint32_t frame_count,
    float volume
) {
    if (!player || !samples || frame_count == 0) return RMTDESK_ERR_INVALID_ARG;
    if (!isfinite(volume) || volume < 0.0f) volume = 0.0f;
    if (volume > 1.5f) volume = 1.5f;

    UINT32 padding = 0;
    if (FAILED(IAudioClient_GetCurrentPadding(player->client, &padding))) {
        return RMTDESK_ERR_ACCESS_LOST;
    }
    /* Keep audio latency tightly bounded (< 70ms) */
    if (padding > (RMTDESK_AUDIO_SAMPLE_RATE * 70) / 1000) {
        return RMTDESK_OK;
    }

    UINT32 avail = player->buffer_frames > padding ? (player->buffer_frames - padding) : 0;
    if (avail == 0) return RMTDESK_OK;
    UINT32 to_write = frame_count < avail ? frame_count : avail;

    BYTE* dst_bytes = NULL;
    HRESULT ghr = IAudioRenderClient_GetBuffer(player->render, to_write, &dst_bytes);
    if (FAILED(ghr) || !dst_bytes) {
        return (ghr == AUDCLNT_E_DEVICE_INVALIDATED) ? RMTDESK_ERR_ACCESS_LOST : RMTDESK_ERR_PLATFORM;
    }

    int16_t* dst = (int16_t*)dst_bytes;
    uint32_t sample_cnt = to_write * RMTDESK_AUDIO_CHANNELS;
    if (volume >= 0.99f && volume <= 1.01f) {
        memcpy(dst, samples, (size_t)sample_cnt * sizeof(int16_t));
    } else if (volume <= 0.001f) {
        ZeroMemory(dst, (size_t)sample_cnt * sizeof(int16_t));
    } else {
        for (uint32_t i = 0; i < sample_cnt; i++) {
            float v = (float)samples[i] * volume;
            if (v > 32767.0f) v = 32767.0f;
            if (v < -32768.0f) v = -32768.0f;
            dst[i] = (int16_t)v;
        }
    }

    IAudioRenderClient_ReleaseBuffer(player->render, to_write, 0);
    return RMTDESK_OK;
}
