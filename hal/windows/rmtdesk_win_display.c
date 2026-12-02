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

    int n = WideCharToMultiByte(CP_UTF8, 0, mi.szDevice, -1, out->name, (int)sizeof(out->name), NULL, NULL);
    if (n <= 0) {
        snprintf(out->name, sizeof(out->name), "Monitor-%u", out->index + 1);
    }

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

    for (uint32_t i = 1; i < ctx.count; i++) {
        if (ctx.list[i].is_primary) {
            RmtdeskMonitorInfo tmp = ctx.list[0];
            ctx.list[0] = ctx.list[i];
            ctx.list[i] = tmp;
            break;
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
        snprintf(out->name, sizeof(out->name), "Primary");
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
