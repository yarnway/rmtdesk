#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

struct RmtdeskCapturer {
    CGDirectDisplayID display_id;
    int32_t capture_all;
    uint32_t width;
    uint32_t height;
    uint8_t* bgra;
    size_t bgra_cap;
};

RmtdeskCapturer* rmtdesk_capture_create(uint32_t monitor_index) {
    CGDirectDisplayID ids[16];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(16, ids, &count) != kCGErrorSuccess || count == 0) return NULL;

    /* Match rmtdesk_enum_monitors order: primary display first. */
    CGDirectDisplayID main_id = CGMainDisplayID();
    for (uint32_t i = 1; i < count; i++) {
        if (ids[i] == main_id) {
            CGDirectDisplayID tmp = ids[0];
            ids[0] = ids[i];
            ids[i] = tmp;
            break;
        }
    }

    RmtdeskCapturer* cap = (RmtdeskCapturer*)calloc(1, sizeof(RmtdeskCapturer));
    if (!cap) return NULL;
    if (monitor_index == RMTDESK_MONITOR_ALL) {
        int32_t vx = 0, vy = 0, vw = 1920, vh = 1080;
        rmtdesk_get_virtual_screen(&vx, &vy, &vw, &vh);
        cap->capture_all = 1;
        cap->display_id = ids[0];
        cap->width = (uint32_t)(vw > 0 ? vw : 1920);
        cap->height = (uint32_t)(vh > 0 ? vh : 1080);
        return cap;
    }
    if (monitor_index >= count) {
        free(cap);
        return NULL;
    }
    cap->display_id = ids[monitor_index];
    cap->width = (uint32_t)CGDisplayPixelsWide(cap->display_id);
    cap->height = (uint32_t)CGDisplayPixelsHigh(cap->display_id);
    return cap;
}

void rmtdesk_capture_destroy(RmtdeskCapturer* cap) {
    if (!cap) return;
    free(cap->bgra);
    free(cap);
}

int32_t rmtdesk_capture_backend(const RmtdeskCapturer* cap) {
    return cap ? RMTDESK_CAP_SCREENCAPTURE : 0;
}

void rmtdesk_capture_dimensions(const RmtdeskCapturer* cap, uint32_t* width, uint32_t* height) {
    if (!cap) return;
    if (width) *width = cap->width;
    if (height) *height = cap->height;
}

int32_t rmtdesk_capture_frame(
    RmtdeskCapturer* cap, uint32_t timeout_ms, int32_t refresh_if_idle,
    uint8_t** out_bgra, uint32_t* out_width, uint32_t* out_height, uint32_t* out_stride
) {
    (void)timeout_ms;
    (void)refresh_if_idle;
    if (!cap || !out_bgra || !out_width || !out_height || !out_stride) return RMTDESK_ERR_INVALID_ARG;

    CGImageRef image = cap->capture_all
        ? CGWindowListCreateImage(CGRectInfinite, kCGWindowListOptionOnScreenOnly, kCGNullWindowID, kCGWindowImageDefault)
        : CGDisplayCreateImage(cap->display_id);
    if (!image) return RMTDESK_ERR_PLATFORM;

    uint32_t w = (uint32_t)CGImageGetWidth(image);
    uint32_t h = (uint32_t)CGImageGetHeight(image);
    size_t stride = (size_t)w * 4;
    size_t needed = stride * h;

    if (needed > cap->bgra_cap) {
        uint8_t* p = (uint8_t*)realloc(cap->bgra, needed);
        if (!p) { CGImageRelease(image); return RMTDESK_ERR_OOM; }
        cap->bgra = p;
        cap->bgra_cap = needed;
    }

    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(
        cap->bgra, w, h, 8, stride, cs,
        kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst
    );
    CGColorSpaceRelease(cs);
    if (!ctx) { CGImageRelease(image); return RMTDESK_ERR_PLATFORM; }

    CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), image);
    CGContextRelease(ctx);
    CGImageRelease(image);

    cap->width = w;
    cap->height = h;
    *out_bgra = cap->bgra;
    *out_width = w;
    *out_height = h;
    *out_stride = (uint32_t)stride;
    return RMTDESK_OK;
}
