#import <CoreGraphics/CoreGraphics.h>
#import <Carbon/Carbon.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

struct RmtdeskInputState {
    int32_t enabled;
    int32_t mon_left;
    int32_t mon_top;
    uint32_t mon_width;
    uint32_t mon_height;
    uint8_t keys_down[256];
    uint8_t buttons_down[5];
    CGPoint last_pos;
};

/* Maps standard Windows Virtual-Key codes (wire format) to macOS CGKeyCode */
static int vk_to_mac_keycode(uint16_t vk) {
    switch (vk) {
        case 0x08: return kVK_Delete;
        case 0x09: return kVK_Tab;
        case 0x0D: return kVK_Return;
        case 0x10: case 0xA0: return kVK_Shift;
        case 0xA1: return kVK_RightShift;
        case 0x11: case 0xA2: return kVK_Control;
        case 0xA3: return kVK_RightControl;
        case 0x12: case 0xA4: return kVK_Option;
        case 0xA5: return kVK_RightOption;
        case 0x1B: return kVK_Escape;
        case 0x20: return kVK_Space;
        case 0x21: return kVK_PageUp;
        case 0x22: return kVK_PageDown;
        case 0x23: return kVK_End;
        case 0x24: return kVK_Home;
        case 0x25: return kVK_LeftArrow;
        case 0x26: return kVK_UpArrow;
        case 0x27: return kVK_RightArrow;
        case 0x28: return kVK_DownArrow;
        case 0x2E: return kVK_ForwardDelete;
        case 0x5B: return kVK_Command;
        case 0x5C: return kVK_RightCommand;
        case '0': return kVK_ANSI_0; case '1': return kVK_ANSI_1; case '2': return kVK_ANSI_2;
        case '3': return kVK_ANSI_3; case '4': return kVK_ANSI_4; case '5': return kVK_ANSI_5;
        case '6': return kVK_ANSI_6; case '7': return kVK_ANSI_7; case '8': return kVK_ANSI_8;
        case '9': return kVK_ANSI_9;
        case 'A': return kVK_ANSI_A; case 'B': return kVK_ANSI_B; case 'C': return kVK_ANSI_C;
        case 'D': return kVK_ANSI_D; case 'E': return kVK_ANSI_E; case 'F': return kVK_ANSI_F;
        case 'G': return kVK_ANSI_G; case 'H': return kVK_ANSI_H; case 'I': return kVK_ANSI_I;
        case 'J': return kVK_ANSI_J; case 'K': return kVK_ANSI_K; case 'L': return kVK_ANSI_L;
        case 'M': return kVK_ANSI_M; case 'N': return kVK_ANSI_N; case 'O': return kVK_ANSI_O;
        case 'P': return kVK_ANSI_P; case 'Q': return kVK_ANSI_Q; case 'R': return kVK_ANSI_R;
        case 'S': return kVK_ANSI_S; case 'T': return kVK_ANSI_T; case 'U': return kVK_ANSI_U;
        case 'V': return kVK_ANSI_V; case 'W': return kVK_ANSI_W; case 'X': return kVK_ANSI_X;
        case 'Y': return kVK_ANSI_Y; case 'Z': return kVK_ANSI_Z;
        case 0x70: return kVK_F1; case 0x71: return kVK_F2; case 0x72: return kVK_F3;
        case 0x73: return kVK_F4; case 0x74: return kVK_F5; case 0x75: return kVK_F6;
        case 0x76: return kVK_F7; case 0x77: return kVK_F8; case 0x78: return kVK_F9;
        case 0x79: return kVK_F10; case 0x7A: return kVK_F11; case 0x7B: return kVK_F12;
        default: return -1;
    }
}

static CGPoint map_point(const RmtdeskInputState* st, float nx, float ny) {
    if (!isfinite(nx) || nx < 0.0f) nx = 0.0f;
    if (nx > 1.0f) nx = 1.0f;
    if (!isfinite(ny) || ny < 0.0f) ny = 0.0f;
    if (ny > 1.0f) ny = 1.0f;
    return CGPointMake(
        (CGFloat)st->mon_left + (CGFloat)nx * (CGFloat)st->mon_width,
        (CGFloat)st->mon_top + (CGFloat)ny * (CGFloat)st->mon_height
    );
}

RmtdeskInputState* rmtdesk_input_create(void) {
    RmtdeskInputState* st = (RmtdeskInputState*)calloc(1, sizeof(RmtdeskInputState));
    if (!st) return NULL;
    st->mon_width = 1920;
    st->mon_height = 1080;
    return st;
}

void rmtdesk_input_release_all(RmtdeskInputState* st) {
    if (!st) return;
    for (int vk = 0; vk < 256; vk++) {
        if (st->keys_down[vk]) {
            int kc = vk_to_mac_keycode((uint16_t)vk);
            if (kc >= 0) {
                CGEventRef ev = CGEventCreateKeyboardEvent(NULL, (CGKeyCode)kc, false);
                if (ev) { CGEventPost(kCGHIDEventTap, ev); CFRelease(ev); }
            }
            st->keys_down[vk] = 0;
        }
    }
    for (uint8_t b = 0; b < 5; b++) st->buttons_down[b] = 0;
}

void rmtdesk_input_destroy(RmtdeskInputState* st) {
    if (!st) return;
    st->enabled = 0;
    rmtdesk_input_release_all(st);
    free(st);
}

void rmtdesk_input_set_enabled(RmtdeskInputState* st, int32_t enabled) {
    if (!st) return;
    rmtdesk_input_release_all(st);
    st->enabled = enabled ? 1 : 0;
}

void rmtdesk_input_set_monitor_rect(RmtdeskInputState* st, int32_t left, int32_t top, uint32_t width, uint32_t height) {
    if (!st || width == 0 || height == 0) return;
    st->mon_left = left;
    st->mon_top = top;
    st->mon_width = width;
    st->mon_height = height;
}

int32_t rmtdesk_input_mouse_move(RmtdeskInputState* st, float nx, float ny) {
    if (!st || !st->enabled) return RMTDESK_OK;
    CGPoint pt = map_point(st, nx, ny);
    st->last_pos = pt;
    CGEventType t = st->buttons_down[0] ? kCGEventLeftMouseDragged
                  : (st->buttons_down[2] ? kCGEventRightMouseDragged : kCGEventMouseMoved);
    CGEventRef ev = CGEventCreateMouseEvent(NULL, t, pt, kCGMouseButtonLeft);
    if (!ev) return RMTDESK_ERR_PLATFORM;
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return RMTDESK_OK;
}

int32_t rmtdesk_input_mouse_move_relative(RmtdeskInputState* st, int32_t dx, int32_t dy) {
    if (!st || !st->enabled) return RMTDESK_OK;
    st->last_pos.x += dx;
    st->last_pos.y += dy;
    CGEventRef ev = CGEventCreateMouseEvent(NULL, kCGEventMouseMoved, st->last_pos, kCGMouseButtonLeft);
    if (!ev) return RMTDESK_ERR_PLATFORM;
    CGEventSetIntegerValueField(ev, kCGMouseEventDeltaX, dx);
    CGEventSetIntegerValueField(ev, kCGMouseEventDeltaY, dy);
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return RMTDESK_OK;
}

int32_t rmtdesk_input_mouse_button(RmtdeskInputState* st, uint8_t button, int32_t pressed, float nx, float ny) {
    if (!st || !st->enabled || button >= 5) return RMTDESK_ERR_INVALID_ARG;
    CGPoint pt = map_point(st, nx, ny);
    st->last_pos = pt;
    CGMouseButton btn = (button == 0) ? kCGMouseButtonLeft
                      : (button == 2 ? kCGMouseButtonRight : kCGMouseButtonCenter);
    CGEventType type = (button == 0)
        ? (pressed ? kCGEventLeftMouseDown : kCGEventLeftMouseUp)
        : (button == 2
            ? (pressed ? kCGEventRightMouseDown : kCGEventRightMouseUp)
            : (pressed ? kCGEventOtherMouseDown : kCGEventOtherMouseUp));
    CGEventRef ev = CGEventCreateMouseEvent(NULL, type, pt, btn);
    if (!ev) return RMTDESK_ERR_PLATFORM;
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    st->buttons_down[button] = pressed ? 1 : 0;
    return RMTDESK_OK;
}

int32_t rmtdesk_input_mouse_wheel(RmtdeskInputState* st, int32_t delta_x, int32_t delta_y, float nx, float ny) {
    if (!st || !st->enabled) return RMTDESK_OK;
    (void)nx; (void)ny;
    CGEventRef ev = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 2, delta_y / 4, -delta_x / 4);
    if (!ev) return RMTDESK_ERR_PLATFORM;
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    return RMTDESK_OK;
}

int32_t rmtdesk_input_key(RmtdeskInputState* st, uint16_t vk, int32_t extended, int32_t pressed) {
    (void)extended;
    if (!st || !st->enabled) return RMTDESK_OK;
    int kc = vk_to_mac_keycode(vk);
    if (kc < 0) return RMTDESK_OK;
    CGEventRef ev = CGEventCreateKeyboardEvent(NULL, (CGKeyCode)kc, pressed != 0);
    if (!ev) return RMTDESK_ERR_PLATFORM;
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
    if (vk < 256) st->keys_down[vk] = pressed ? 1 : 0;
    return RMTDESK_OK;
}

int32_t rmtdesk_input_shortcut(RmtdeskInputState* st, uint32_t shortcut_id) {
    if (!st || !st->enabled) return RMTDESK_OK;
    switch (shortcut_id) {
        case RMTDESK_SHORTCUT_ESCAPE:
            rmtdesk_input_key(st, 0x1B, 0, 1);
            rmtdesk_input_key(st, 0x1B, 0, 0);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_ALT_TAB: /* Cmd+Tab on macOS */
            rmtdesk_input_key(st, 0x5B, 0, 1);
            rmtdesk_input_key(st, 0x09, 0, 1);
            rmtdesk_input_key(st, 0x09, 0, 0);
            rmtdesk_input_key(st, 0x5B, 0, 0);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_WIN_D: /* F11 / Show Desktop */
            rmtdesk_input_key(st, 0x7A, 0, 1);
            rmtdesk_input_key(st, 0x7A, 0, 0);
            return RMTDESK_OK;
        default:
            return RMTDESK_OK;
    }
}
