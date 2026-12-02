#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include "rmtdesk_hal.h"

typedef struct EnumCtx {
    RmtdeskMonitorInfo* list;
    uint32_t max_count;
    uint32_t count;
} EnumCtx;

static void resolve_friendly_monitor_name(const wchar_t* device_name, uint32_t index, char* out_utf8, size_t out_cap) {
    DISPLAY_DEVICEW dd;
    ZeroMemory(&dd, sizeof(dd));
    dd.cb = sizeof(dd);
    if (EnumDisplayDevicesW(device_name, 0, &dd, 0) && dd.DeviceString[0] != L'\0') {
        int n = WideCharToMultiByte(CP_UTF8, 0, dd.DeviceString, -1, out_utf8, (int)out_cap, NULL, NULL);
        if (n > 1) return;
    }

    const wchar_t* short_dev = device_name;
    if (wcsncmp(device_name, L"\\\\.\\", 4) == 0) {
        short_dev = device_name + 4;
    }
    int n = WideCharToMultiByte(CP_UTF8, 0, short_dev, -1, out_utf8, (int)out_cap, NULL, NULL);
    if (n <= 1) {
        snprintf(out_utf8, out_cap, "显示器 %u", index + 1);
    }
}

static BOOL CALLBACK enum_monitor_proc(HMONITOR hmon, HDC hdc, LPRECT rect, LPARAM lparam) {
    (void)hdc;
    (void)rect;
    EnumCtx* ctx = (EnumCtx*)lparam;
    if (ctx->count >= ctx->max_count) {
        return FALSE;
    }

    MONITORINFOEXW mi;
    ZeroMemory(&mi, sizeof(mi));
    mi.cbSize = sizeof(mi);
    if (!GetMonitorInfoW(hmon, (MONITORINFO*)&mi)) {
        return TRUE;
    }

    RmtdeskMonitorInfo* out = &ctx->list[ctx->count];
    ZeroMemory(out, sizeof(*out));
    out->index = ctx->count;
    out->left = mi.rcMonitor.left;
    out->top = mi.rcMonitor.top;
    out->width = (uint32_t)(mi.rcMonitor.right - mi.rcMonitor.left);
    out->height = (uint32_t)(mi.rcMonitor.bottom - mi.rcMonitor.top);
    out->is_primary = (mi.dwFlags & MONITORINFOF_PRIMARY) ? 1 : 0;

    resolve_friendly_monitor_name(mi.szDevice, out->index, out->name, sizeof(out->name));

    ctx->count++;
    return TRUE;
}

int32_t rmtdesk_enum_monitors(RmtdeskMonitorInfo* out_list, uint32_t max_count, uint32_t* out_count) {
    if (!out_list || max_count == 0 || !out_count) {
        return RMTDESK_ERR_INVALID_ARG;
    }

    EnumCtx ctx;
    ctx.list = out_list;
    ctx.max_count = max_count;
    ctx.count = 0;

    EnumDisplayMonitors(NULL, NULL, enum_monitor_proc, (LPARAM)&ctx);

    /* Place Primary monitor at index 0, then sort secondary monitors spatially left-to-right, top-to-bottom. */
    for (uint32_t i = 1; i < ctx.count; i++) {
        if (ctx.list[i].is_primary) {
            RmtdeskMonitorInfo tmp = ctx.list[0];
            ctx.list[0] = ctx.list[i];
            ctx.list[i] = tmp;
            break;
        }
    }
    for (uint32_t i = 1; i < ctx.count; i++) {
        for (uint32_t j = i + 1; j < ctx.count; j++) {
            if (ctx.list[j].left < ctx.list[i].left ||
                (ctx.list[j].left == ctx.list[i].left && ctx.list[j].top < ctx.list[i].top)) {
                RmtdeskMonitorInfo tmp = ctx.list[i];
                ctx.list[i] = ctx.list[j];
                ctx.list[j] = tmp;
            }
        }
    }
    for (uint32_t i = 0; i < ctx.count; i++) {
        ctx.list[i].index = i;
    }

    if (ctx.count == 0) {
        RmtdeskMonitorInfo* out = &out_list[0];
        ZeroMemory(out, sizeof(*out));
        out->index = 0;
        out->left = 0;
        out->top = 0;
        int w = GetSystemMetrics(SM_CXSCREEN);
        int h = GetSystemMetrics(SM_CYSCREEN);
        out->width = (uint32_t)(w > 0 ? w : 1280);
        out->height = (uint32_t)(h > 0 ? h : 720);
        out->is_primary = 1;
        snprintf(out->name, sizeof(out->name), "Primary Display");
        ctx.count = 1;
    }

    *out_count = ctx.count;
    return RMTDESK_OK;
}

void rmtdesk_get_virtual_screen(int32_t* left, int32_t* top, int32_t* width, int32_t* height) {
    int x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    int y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    int w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    int h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if (w <= 0) w = GetSystemMetrics(SM_CXSCREEN);
    if (h <= 0) h = GetSystemMetrics(SM_CYSCREEN);
    if (w <= 0) w = 1920;
    if (h <= 0) h = 1080;
    if (left) *left = x;
    if (top) *top = y;
    if (width) *width = w;
    if (height) *height = h;
}
