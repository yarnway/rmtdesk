#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#include <stdio.h>
#include <string.h>
#include "rmtdesk_hal.h"

int32_t rmtdesk_enum_monitors(RmtdeskMonitorInfo* out_list, uint32_t max_count, uint32_t* out_count) {
    if (!out_list || max_count == 0 || !out_count) return RMTDESK_ERR_INVALID_ARG;

    CGDirectDisplayID ids[16];
    uint32_t active = 0;
    uint32_t cap = max_count < 16 ? max_count : 16;
    if (CGGetActiveDisplayList(cap, ids, &active) != kCGErrorSuccess || active == 0) {
        return RMTDESK_ERR_PLATFORM;
    }

    CGDirectDisplayID main_id = CGMainDisplayID();
    for (uint32_t i = 0; i < active; i++) {
        CGRect bounds = CGDisplayBounds(ids[i]);
        RmtdeskMonitorInfo* out = &out_list[i];
        memset(out, 0, sizeof(*out));
        out->index = i;
        out->left = (int32_t)bounds.origin.x;
        out->top = (int32_t)bounds.origin.y;
        out->width = (uint32_t)bounds.size.width;
        out->height = (uint32_t)bounds.size.height;
        out->is_primary = (ids[i] == main_id) ? 1 : 0;
        snprintf(out->name, sizeof(out->name), "Display-%u", i + 1);
    }

    /* Sort primary display to index 0 */
    for (uint32_t i = 1; i < active; i++) {
        if (out_list[i].is_primary) {
            RmtdeskMonitorInfo tmp = out_list[0];
            out_list[0] = out_list[i];
            out_list[i] = tmp;
            break;
        }
    }
    for (uint32_t i = 0; i < active; i++) out_list[i].index = i;

    *out_count = active;
    return RMTDESK_OK;
}

void rmtdesk_get_virtual_screen(int32_t* left, int32_t* top, int32_t* width, int32_t* height) {
    RmtdeskMonitorInfo mons[16];
    uint32_t count = 0;
    if (rmtdesk_enum_monitors(mons, 16, &count) != RMTDESK_OK || count == 0) {
        if (left) *left = 0;
        if (top) *top = 0;
        if (width) *width = 1920;
        if (height) *height = 1080;
        return;
    }
    int32_t min_x = mons[0].left, min_y = mons[0].top;
    int32_t max_x = mons[0].left + (int32_t)mons[0].width;
    int32_t max_y = mons[0].top + (int32_t)mons[0].height;
    for (uint32_t i = 1; i < count; i++) {
        if (mons[i].left < min_x) min_x = mons[i].left;
        if (mons[i].top < min_y) min_y = mons[i].top;
        if (mons[i].left + (int32_t)mons[i].width > max_x) max_x = mons[i].left + (int32_t)mons[i].width;
        if (mons[i].top + (int32_t)mons[i].height > max_y) max_y = mons[i].top + (int32_t)mons[i].height;
    }
    if (left) *left = min_x;
    if (top) *top = min_y;
    if (width) *width = max_x - min_x;
    if (height) *height = max_y - min_y;
}
