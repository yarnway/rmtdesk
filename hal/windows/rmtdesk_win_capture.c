#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#define CINTERFACE

#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

struct RmtdeskCapturer {
    uint32_t monitor_index;
    int32_t capture_all_monitors;
    wchar_t mon_device[32];
    int32_t mon_left;
    int32_t mon_top;
    uint32_t width;
    uint32_t height;
    int32_t backend;
    int32_t has_first_frame;
    uint32_t dxgi_retry_countdown;

    ID3D11Device* device;
    ID3D11DeviceContext* ctx;
    IDXGIOutputDuplication* dupl;
    ID3D11Texture2D* staging;
    uint32_t staging_w;
    uint32_t staging_h;

    uint8_t* raw_bgra;
    size_t raw_size;

    HDC mem_dc;
    HBITMAP dib_bmp;
    HGDIOBJ old_bmp;
    uint8_t* dib_bgra;

    POINT last_cursor_pos;
    HCURSOR last_cursor_handle;
    DWORD last_cursor_flags;
};

static void release_dxgi(RmtdeskCapturer* cap) {
    if (cap->staging) { ID3D11Texture2D_Release(cap->staging); cap->staging = NULL; }
    if (cap->dupl) { IDXGIOutputDuplication_Release(cap->dupl); cap->dupl = NULL; }
    if (cap->ctx) { ID3D11DeviceContext_Release(cap->ctx); cap->ctx = NULL; }
    if (cap->device) { ID3D11Device_Release(cap->device); cap->device = NULL; }
    cap->staging_w = 0;
    cap->staging_h = 0;
}

static void release_buffers(RmtdeskCapturer* cap) {
    if (cap->mem_dc) {
        if (cap->old_bmp) { SelectObject(cap->mem_dc, cap->old_bmp); cap->old_bmp = NULL; }
        DeleteDC(cap->mem_dc);
        cap->mem_dc = NULL;
    }
    if (cap->dib_bmp) { DeleteObject(cap->dib_bmp); cap->dib_bmp = NULL; }
    cap->dib_bgra = NULL;
    free(cap->raw_bgra);
    cap->raw_bgra = NULL;
    cap->raw_size = 0;
    cap->has_first_frame = 0;
}

static int ensure_buffers(RmtdeskCapturer* cap, uint32_t w, uint32_t h) {
    if (w == 0 || h == 0 || (size_t)w > (SIZE_MAX / 4u) / (size_t)h) return RMTDESK_ERR_INVALID_ARG;
    size_t needed = (size_t)w * (size_t)h * 4;
    if (cap->dib_bgra && cap->raw_bgra && cap->width == w && cap->height == h && cap->raw_size == needed) {
        return RMTDESK_OK;
    }

    release_buffers(cap);

    cap->raw_bgra = (uint8_t*)calloc(1, needed);
    if (!cap->raw_bgra) return RMTDESK_ERR_OOM;
    cap->raw_size = needed;

    HDC screen_dc = GetDC(NULL);
    if (!screen_dc) { release_buffers(cap); return RMTDESK_ERR_PLATFORM; }
    cap->mem_dc = CreateCompatibleDC(screen_dc);
    ReleaseDC(NULL, screen_dc);
    if (!cap->mem_dc) { release_buffers(cap); return RMTDESK_ERR_PLATFORM; }

    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = (LONG)w;
    bmi.bmiHeader.biHeight = -(LONG)h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    void* bits = NULL;
    cap->dib_bmp = CreateDIBSection(cap->mem_dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!cap->dib_bmp || !bits) { release_buffers(cap); return RMTDESK_ERR_OOM; }
    cap->old_bmp = SelectObject(cap->mem_dc, cap->dib_bmp);
    cap->dib_bgra = (uint8_t*)bits;
    cap->width = w;
    cap->height = h;
    return RMTDESK_OK;
}

static int init_dxgi(RmtdeskCapturer* cap) {
    release_dxgi(cap);

    IDXGIFactory1* factory = NULL;
    HRESULT hr = CreateDXGIFactory1(&IID_IDXGIFactory1, (void**)&factory);
    if (FAILED(hr) || !factory) return RMTDESK_ERR_PLATFORM;

    IDXGIAdapter1* best_adapter = NULL;
    IDXGIOutput* best_output = NULL;
    DXGI_OUTPUT_DESC best_desc;
    ZeroMemory(&best_desc, sizeof(best_desc));

    for (UINT ai = 0; ; ai++) {
        IDXGIAdapter1* adapter = NULL;
        hr = IDXGIFactory1_EnumAdapters1(factory, ai, &adapter);
        if (hr == DXGI_ERROR_NOT_FOUND || FAILED(hr) || !adapter) break;

        for (UINT oi = 0; ; oi++) {
            IDXGIOutput* output = NULL;
            hr = IDXGIAdapter1_EnumOutputs(adapter, oi, &output);
            if (hr == DXGI_ERROR_NOT_FOUND || FAILED(hr) || !output) break;

            DXGI_OUTPUT_DESC desc;
            ZeroMemory(&desc, sizeof(desc));
            if (SUCCEEDED(IDXGIOutput_GetDesc(output, &desc)) && desc.AttachedToDesktop) {
                uint32_t dw = (uint32_t)(desc.DesktopCoordinates.right - desc.DesktopCoordinates.left);
                uint32_t dh = (uint32_t)(desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top);
                int dev_match = (cap->mon_device[0] != L'\0' && wcscmp(desc.DeviceName, cap->mon_device) == 0);
                int rect_match = (desc.DesktopCoordinates.left == cap->mon_left &&
                                  desc.DesktopCoordinates.top == cap->mon_top &&
                                  dw == cap->width && dh == cap->height);
                if ((cap->mon_device[0] != L'\0' ? dev_match : rect_match) && !best_output) {
                    best_adapter = adapter;
                    IDXGIAdapter1_AddRef(best_adapter);
                    best_output = output;
                    best_desc = desc;
                    output = NULL;
                }
            }
            if (output) IDXGIOutput_Release(output);
            if (best_output) break;
        }
        IDXGIAdapter1_Release(adapter);
        if (best_output) break;
    }

    IDXGIFactory1_Release(factory);

    IDXGIAdapter1* chosen_adapter = best_adapter;
    IDXGIOutput* chosen_output = best_output;
    DXGI_OUTPUT_DESC chosen_desc = best_desc;

    if (!chosen_adapter || !chosen_output) {
        if (chosen_output) IDXGIOutput_Release(chosen_output);
        if (chosen_adapter) IDXGIAdapter1_Release(chosen_adapter);
        return RMTDESK_ERR_PLATFORM;
    }

    D3D_FEATURE_LEVEL levels[] = { D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0 };
    D3D_FEATURE_LEVEL chosen_level = D3D_FEATURE_LEVEL_11_0;
    hr = D3D11CreateDevice(
        (IDXGIAdapter*)chosen_adapter, D3D_DRIVER_TYPE_UNKNOWN, NULL,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, levels, (UINT)(sizeof(levels) / sizeof(levels[0])),
        D3D11_SDK_VERSION, &cap->device, &chosen_level, &cap->ctx
    );
    if (hr == E_INVALIDARG) {
        /* The Windows 7 D3D runtime can reject a list containing feature level 11.1. */
        hr = D3D11CreateDevice(
            (IDXGIAdapter*)chosen_adapter, D3D_DRIVER_TYPE_UNKNOWN, NULL,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, levels + 1, (UINT)(sizeof(levels) / sizeof(levels[0]) - 1),
            D3D11_SDK_VERSION, &cap->device, &chosen_level, &cap->ctx
        );
    }
    IDXGIAdapter1_Release(chosen_adapter);
    if (FAILED(hr) || !cap->device || !cap->ctx) {
        IDXGIOutput_Release(chosen_output);
        release_dxgi(cap);
        return RMTDESK_ERR_PLATFORM;
    }

    IDXGIOutput1* output1 = NULL;
    hr = IDXGIOutput_QueryInterface(chosen_output, &IID_IDXGIOutput1, (void**)&output1);
    IDXGIOutput_Release(chosen_output);
    if (FAILED(hr) || !output1) { release_dxgi(cap); return RMTDESK_ERR_PLATFORM; }

    hr = IDXGIOutput1_DuplicateOutput(output1, (IUnknown*)cap->device, &cap->dupl);
    IDXGIOutput1_Release(output1);
    if (FAILED(hr) || !cap->dupl) { release_dxgi(cap); return RMTDESK_ERR_PLATFORM; }

    uint32_t phys_w = (uint32_t)(chosen_desc.DesktopCoordinates.right - chosen_desc.DesktopCoordinates.left);
    uint32_t phys_h = (uint32_t)(chosen_desc.DesktopCoordinates.bottom - chosen_desc.DesktopCoordinates.top);
    if (phys_w > 0 && phys_h > 0) {
        cap->mon_left = chosen_desc.DesktopCoordinates.left;
        cap->mon_top = chosen_desc.DesktopCoordinates.top;
        if (ensure_buffers(cap, phys_w, phys_h) != RMTDESK_OK) {
            release_dxgi(cap);
            return RMTDESK_ERR_PLATFORM;
        }
    }

    cap->backend = RMTDESK_CAP_DXGI;
    cap->dxgi_retry_countdown = 0;
    return RMTDESK_OK;
}

static int selected_gdi_display_is_available(const RmtdeskCapturer* cap) {
    POINT center = {
        cap->mon_left + (LONG)(cap->width / 2),
        cap->mon_top + (LONG)(cap->height / 2)
    };
    HMONITOR monitor = MonitorFromPoint(center, MONITOR_DEFAULTTONULL);
    MONITORINFOEXW info;
    ZeroMemory(&info, sizeof(info));
    info.cbSize = sizeof(info);
    if (!monitor || !GetMonitorInfoW(monitor, (MONITORINFO*)&info)) return 0;
    RECT rect = info.rcMonitor;
    return (cap->mon_device[0] == L'\0' || wcscmp(cap->mon_device, info.szDevice) == 0)
        && rect.left == cap->mon_left && rect.top == cap->mon_top
        && (uint32_t)(rect.right - rect.left) == cap->width
        && (uint32_t)(rect.bottom - rect.top) == cap->height;
}

static void overlay_cursor(RmtdeskCapturer* cap) {
    CURSORINFO ci;
    ZeroMemory(&ci, sizeof(ci));
    ci.cbSize = sizeof(ci);
    if (!GetCursorInfo(&ci)) return;

    cap->last_cursor_pos = ci.ptScreenPos;
    cap->last_cursor_handle = ci.hCursor;
    cap->last_cursor_flags = ci.flags;

    if (!(ci.flags & CURSOR_SHOWING) || !ci.hCursor) return;

    int cx = ci.ptScreenPos.x - cap->mon_left;
    int cy = ci.ptScreenPos.y - cap->mon_top;

    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    if (GetIconInfo(ci.hCursor, &ii)) {
        cx -= (int)ii.xHotspot;
        cy -= (int)ii.yHotspot;
        if (ii.hbmMask) DeleteObject(ii.hbmMask);
        if (ii.hbmColor) DeleteObject(ii.hbmColor);
    }

    if (cx >= -64 && cy >= -64 && cx < (int)cap->width + 64 && cy < (int)cap->height + 64) {
        DrawIconEx(cap->mem_dc, cx, cy, ci.hCursor, 0, 0, 0, NULL, DI_NORMAL | DI_DEFAULTSIZE);
        GdiFlush();
    }
}

static int capture_gdi_into_raw(RmtdeskCapturer* cap) {
    if (!cap->capture_all_monitors && !selected_gdi_display_is_available(cap)) {
        return RMTDESK_ERR_ACCESS_LOST;
    }
    HDC screen_dc = GetDC(NULL);
    if (!screen_dc) return RMTDESK_ERR_PLATFORM;
    BOOL ok = BitBlt(cap->mem_dc, 0, 0, (int)cap->width, (int)cap->height,
                     screen_dc, cap->mon_left, cap->mon_top, SRCCOPY | CAPTUREBLT);
    if (!ok) {
        ok = BitBlt(cap->mem_dc, 0, 0, (int)cap->width, (int)cap->height,
                    screen_dc, cap->mon_left, cap->mon_top, SRCCOPY);
    }
    ReleaseDC(NULL, screen_dc);
    if (!ok) return RMTDESK_ERR_PLATFORM;
    GdiFlush();
    memcpy(cap->raw_bgra, cap->dib_bgra, cap->raw_size);
    return RMTDESK_OK;
}

RmtdeskCapturer* rmtdesk_capture_create(uint32_t monitor_index) {
    rmtdesk_init_dpi_awareness();
    RmtdeskCapturer* cap = (RmtdeskCapturer*)calloc(1, sizeof(RmtdeskCapturer));
    if (!cap) return NULL;
    cap->backend = RMTDESK_CAP_GDI;

    if (monitor_index == RMTDESK_MONITOR_ALL) {
        int32_t vx = 0, vy = 0, vw = 1920, vh = 1080;
        rmtdesk_get_virtual_screen(&vx, &vy, &vw, &vh);
        cap->monitor_index = RMTDESK_MONITOR_ALL;
        cap->capture_all_monitors = 1;
        cap->mon_left = vx;
        cap->mon_top = vy;
        cap->width = (uint32_t)(vw > 0 ? vw : 1920);
        cap->height = (uint32_t)(vh > 0 ? vh : 1080);
        if (ensure_buffers(cap, cap->width, cap->height) != RMTDESK_OK) {
            free(cap);
            return NULL;
        }
        /* Virtual-desktop panoramic capture spans heterogeneous adapters cleanly via GDI BitBlt. */
        return cap;
    }

    RmtdeskMonitorInfo mons[16];
    uint32_t count = 0;
    if (rmtdesk_enum_monitors(mons, 16, &count) != RMTDESK_OK || count == 0) {
        free(cap);
        return NULL;
    }
    if (monitor_index >= count) {
        free(cap);
        return NULL;
    }

    cap->monitor_index = monitor_index;
    cap->mon_left = mons[monitor_index].left;
    cap->mon_top = mons[monitor_index].top;
    cap->width = mons[monitor_index].width;
    cap->height = mons[monitor_index].height;

    POINT center = {
        cap->mon_left + (LONG)(cap->width / 2),
        cap->mon_top + (LONG)(cap->height / 2)
    };
    HMONITOR hmon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
    if (hmon) {
        MONITORINFOEXW mi;
        ZeroMemory(&mi, sizeof(mi));
        mi.cbSize = sizeof(mi);
        if (GetMonitorInfoW(hmon, (MONITORINFO*)&mi)) {
            wcsncpy_s(cap->mon_device, 32, mi.szDevice, _TRUNCATE);
        }
    }

    if (ensure_buffers(cap, cap->width, cap->height) != RMTDESK_OK) {
        free(cap);
        return NULL;
    }
    if (init_dxgi(cap) != RMTDESK_OK) {
        cap->backend = RMTDESK_CAP_GDI;
    }
    return cap;
}

void rmtdesk_capture_destroy(RmtdeskCapturer* cap) {
    if (!cap) return;
    release_dxgi(cap);
    release_buffers(cap);
    free(cap);
}

int32_t rmtdesk_capture_backend(const RmtdeskCapturer* cap) {
    return cap ? cap->backend : 0;
}

void rmtdesk_capture_dimensions(const RmtdeskCapturer* cap, uint32_t* width, uint32_t* height) {
    if (!cap) return;
    if (width) *width = cap->width;
    if (height) *height = cap->height;
}

int32_t rmtdesk_capture_frame(
    RmtdeskCapturer* cap,
    uint32_t timeout_ms,
    int32_t refresh_if_idle,
    uint8_t** out_bgra,
    uint32_t* out_width,
    uint32_t* out_height,
    uint32_t* out_stride
) {
    if (!cap || !out_bgra || !out_width || !out_height || !out_stride) return RMTDESK_ERR_INVALID_ARG;

    if (cap->backend == RMTDESK_CAP_DXGI && cap->dupl) {
        DXGI_OUTDUPL_FRAME_INFO info;
        ZeroMemory(&info, sizeof(info));
        IDXGIResource* res = NULL;
        HRESULT hr = IDXGIOutputDuplication_AcquireNextFrame(cap->dupl, timeout_ms, &info, &res);

        if (hr == DXGI_ERROR_WAIT_TIMEOUT) {
            if (!cap->has_first_frame && capture_gdi_into_raw(cap) == RMTDESK_OK) {
                cap->has_first_frame = 1;
                memcpy(cap->dib_bgra, cap->raw_bgra, cap->raw_size);
                overlay_cursor(cap);
                *out_bgra = cap->dib_bgra;
                *out_width = cap->width;
                *out_height = cap->height;
                *out_stride = cap->width * 4;
                return RMTDESK_OK;
            }
            CURSORINFO ci;
            ZeroMemory(&ci, sizeof(ci));
            ci.cbSize = sizeof(ci);
            BOOL cursor_changed = GetCursorInfo(&ci) &&
                (ci.ptScreenPos.x != cap->last_cursor_pos.x ||
                 ci.ptScreenPos.y != cap->last_cursor_pos.y ||
                 ci.hCursor != cap->last_cursor_handle);
            if (cap->has_first_frame && (refresh_if_idle || cursor_changed)) {
                memcpy(cap->dib_bgra, cap->raw_bgra, cap->raw_size);
                overlay_cursor(cap);
                *out_bgra = cap->dib_bgra;
                *out_width = cap->width;
                *out_height = cap->height;
                *out_stride = cap->width * 4;
                return RMTDESK_OK;
            }
            return RMTDESK_ERR_NO_FRAME;
        }

        if (hr == DXGI_ERROR_ACCESS_LOST || hr == DXGI_ERROR_INVALID_CALL) {
            if (init_dxgi(cap) != RMTDESK_OK) {
                cap->backend = RMTDESK_CAP_GDI;
                cap->dxgi_retry_countdown = 60;
            }
            return RMTDESK_ERR_ACCESS_LOST;
        }

        if (FAILED(hr) || !res) {
            release_dxgi(cap);
            cap->backend = RMTDESK_CAP_GDI;
            cap->dxgi_retry_countdown = 60;
        } else {
            ID3D11Texture2D* tex = NULL;
            hr = IDXGIResource_QueryInterface(res, &IID_ID3D11Texture2D, (void**)&tex);
            IDXGIResource_Release(res);

            int unsupported_fmt = 0;
            if (SUCCEEDED(hr) && tex) {
                D3D11_TEXTURE2D_DESC desc;
                ID3D11Texture2D_GetDesc(tex, &desc);
                if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM &&
                    desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB) {
                    unsupported_fmt = 1;
                } else {
                    if (desc.Width != cap->width || desc.Height != cap->height) {
                        if (ensure_buffers(cap, desc.Width, desc.Height) != RMTDESK_OK) {
                            ID3D11Texture2D_Release(tex);
                            IDXGIOutputDuplication_ReleaseFrame(cap->dupl);
                            return RMTDESK_ERR_OOM;
                        }
                    }
                    if (!cap->staging || cap->staging_w != desc.Width || cap->staging_h != desc.Height) {
                        if (cap->staging) { ID3D11Texture2D_Release(cap->staging); cap->staging = NULL; }
                        D3D11_TEXTURE2D_DESC sdesc = desc;
                        sdesc.Usage = D3D11_USAGE_STAGING;
                        sdesc.BindFlags = 0;
                        sdesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
                        sdesc.MiscFlags = 0;
                        if (SUCCEEDED(ID3D11Device_CreateTexture2D(cap->device, &sdesc, NULL, &cap->staging))) {
                            cap->staging_w = desc.Width;
                            cap->staging_h = desc.Height;
                        }
                    }
                    if (cap->staging && cap->raw_bgra && cap->dib_bgra) {
                        if (info.AccumulatedFrames > 0 || !cap->has_first_frame) {
                            ID3D11DeviceContext_CopyResource(cap->ctx, (ID3D11Resource*)cap->staging, (ID3D11Resource*)tex);
                            D3D11_MAPPED_SUBRESOURCE mapped;
                            ZeroMemory(&mapped, sizeof(mapped));
                            if (SUCCEEDED(ID3D11DeviceContext_Map(cap->ctx, (ID3D11Resource*)cap->staging, 0, D3D11_MAP_READ, 0, &mapped))) {
                                uint32_t row_bytes = cap->width * 4;
                                if (mapped.pData && mapped.RowPitch >= row_bytes) {
                                    const uint8_t* src = (const uint8_t*)mapped.pData;
                                    uint8_t* dst = cap->raw_bgra;
                                    for (uint32_t y = 0; y < cap->height; y++) {
                                        memcpy(dst + (size_t)y * row_bytes, src + (size_t)y * mapped.RowPitch, row_bytes);
                                    }
                                    cap->has_first_frame = 1;
                                }
                                ID3D11DeviceContext_Unmap(cap->ctx, (ID3D11Resource*)cap->staging, 0);
                            }
                        }
                    }
                }
                ID3D11Texture2D_Release(tex);
            }
            IDXGIOutputDuplication_ReleaseFrame(cap->dupl);

            if (unsupported_fmt) {
                release_dxgi(cap);
                cap->backend = RMTDESK_CAP_GDI;
                cap->dxgi_retry_countdown = 120;
            } else if (cap->has_first_frame && cap->dib_bgra && cap->raw_bgra) {
                memcpy(cap->dib_bgra, cap->raw_bgra, cap->raw_size);
                overlay_cursor(cap);
                *out_bgra = cap->dib_bgra;
                *out_width = cap->width;
                *out_height = cap->height;
                *out_stride = cap->width * 4;
                return RMTDESK_OK;
            } else {
                return RMTDESK_ERR_NO_FRAME;
            }
        }
    }

    if (cap->backend == RMTDESK_CAP_GDI && !cap->capture_all_monitors && cap->dxgi_retry_countdown > 0) {
        if (--cap->dxgi_retry_countdown == 0) {
            (void)init_dxgi(cap);
        }
    }

    if (!cap->raw_bgra || !cap->dib_bgra) return RMTDESK_ERR_OOM;
    int rc = capture_gdi_into_raw(cap);
    if (rc != RMTDESK_OK) return rc;
    cap->has_first_frame = 1;
    memcpy(cap->dib_bgra, cap->raw_bgra, cap->raw_size);
    overlay_cursor(cap);
    *out_bgra = cap->dib_bgra;
    *out_width = cap->width;
    *out_height = cap->height;
    *out_stride = cap->width * 4;
    return RMTDESK_OK;
}
