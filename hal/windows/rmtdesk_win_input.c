#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include "rmtdesk_hal.h"

struct RmtdeskInputState {
    int32_t enabled;
    int32_t mon_left;
    int32_t mon_top;
    uint32_t mon_width;
    uint32_t mon_height;
    uint8_t keys_down[256];
    uint8_t buttons_down[5];
};

static const DWORD BTN_DOWN_FLAGS[5] = {
    MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XDOWN
};

static const DWORD BTN_UP_FLAGS[5] = {
    MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_XUP,
    MOUSEEVENTF_XUP
};

static DWORD button_x_data(uint8_t button) {
    if (button == 3) return XBUTTON1;
    if (button == 4) return XBUTTON2;
    return 0;
}

static void map_normalized_to_virtual(
    const RmtdeskInputState* st,
    float nx,
    float ny,
    LONG* out_abs_x,
    LONG* out_abs_y
) {
    if (!isfinite(nx) || nx < 0.0f) nx = 0.0f;
    if (nx > 1.0f) nx = 1.0f;
    if (!isfinite(ny) || ny < 0.0f) ny = 0.0f;
    if (ny > 1.0f) ny = 1.0f;

    int32_t vx = 0, vy = 0, vw = 1920, vh = 1080;
    rmtdesk_get_virtual_screen(&vx, &vy, &vw, &vh);
    if (vw <= 1) vw = 2;
    if (vh <= 1) vh = 2;

    double px = (double)st->mon_left + (double)nx * (double)(st->mon_width > 1 ? st->mon_width - 1 : 1);
    double py = (double)st->mon_top + (double)ny * (double)(st->mon_height > 1 ? st->mon_height - 1 : 1);

    double ax = ((px - (double)vx) * 65535.0) / (double)(vw - 1);
    double ay = ((py - (double)vy) * 65535.0) / (double)(vh - 1);

    if (ax < 0.0) ax = 0.0;
    if (ax > 65535.0) ax = 65535.0;
    if (ay < 0.0) ay = 0.0;
    if (ay > 65535.0) ay = 65535.0;

    *out_abs_x = (LONG)llround(ax);
    *out_abs_y = (LONG)llround(ay);
}

static int send_mouse_raw(DWORD flags, DWORD data, LONG dx, LONG dy) {
    INPUT inp;
    ZeroMemory(&inp, sizeof(inp));
    inp.type = INPUT_MOUSE;
    inp.mi.dx = dx;
    inp.mi.dy = dy;
    inp.mi.mouseData = data;
    inp.mi.dwFlags = flags;
    return SendInput(1, &inp, sizeof(INPUT)) == 1 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

static int send_key_raw(uint16_t vk, int32_t extended, int32_t released) {
    INPUT inp;
    ZeroMemory(&inp, sizeof(inp));
    inp.type = INPUT_KEYBOARD;
    inp.ki.wVk = vk;
    inp.ki.wScan = (WORD)MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
    inp.ki.dwFlags = (extended ? KEYEVENTF_EXTENDEDKEY : 0) | (released ? KEYEVENTF_KEYUP : 0);
    return SendInput(1, &inp, sizeof(INPUT)) == 1 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

RmtdeskInputState* rmtdesk_input_create(void) {
    RmtdeskInputState* st = (RmtdeskInputState*)calloc(1, sizeof(RmtdeskInputState));
    if (!st) return NULL;
    int32_t l = 0, t = 0, w = 1920, h = 1080;
    rmtdesk_get_virtual_screen(&l, &t, &w, &h);
    st->mon_left = l;
    st->mon_top = t;
    st->mon_width = (uint32_t)w;
    st->mon_height = (uint32_t)h;
    return st;
}

void rmtdesk_input_release_all(RmtdeskInputState* st) {
    if (!st) return;
    for (int vk = 0; vk < 256; vk++) {
        if (st->keys_down[vk]) {
            send_key_raw((uint16_t)vk, st->keys_down[vk] == 2 ? 1 : 0, 1);
            st->keys_down[vk] = 0;
        }
    }
    for (uint8_t b = 0; b < 5; b++) {
        if (st->buttons_down[b]) {
            send_mouse_raw(BTN_UP_FLAGS[b], button_x_data(b), 0, 0);
            st->buttons_down[b] = 0;
        }
    }
}

void rmtdesk_input_destroy(RmtdeskInputState* st) {
    if (!st) return;
    st->enabled = 0;
    rmtdesk_input_release_all(st);
    free(st);
}

void rmtdesk_input_set_enabled(RmtdeskInputState* st, int32_t enabled) {
    if (!st) return;
    if (!enabled) {
        st->enabled = 0;
        rmtdesk_input_release_all(st);
    } else {
        rmtdesk_input_release_all(st);
        st->enabled = 1;
    }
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
    LONG ax = 0, ay = 0;
    map_normalized_to_virtual(st, nx, ny, &ax, &ay);
    return send_mouse_raw(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, 0, ax, ay);
}

int32_t rmtdesk_input_mouse_move_relative(RmtdeskInputState* st, int32_t dx, int32_t dy) {
    if (!st || !st->enabled) return RMTDESK_OK;
    return send_mouse_raw(MOUSEEVENTF_MOVE, 0, (LONG)dx, (LONG)dy);
}

int32_t rmtdesk_input_mouse_button(RmtdeskInputState* st, uint8_t button, int32_t pressed, float nx, float ny) {
    if (!st || !st->enabled || button >= 5) return RMTDESK_ERR_INVALID_ARG;
    LONG ax = 0, ay = 0;
    map_normalized_to_virtual(st, nx, ny, &ax, &ay);
    DWORD pos_flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    if (pressed) {
        int32_t rc = send_mouse_raw(pos_flags | BTN_DOWN_FLAGS[button], button_x_data(button), ax, ay);
        if (rc == RMTDESK_OK) st->buttons_down[button] = 1;
        return rc;
    } else {
        int32_t rc = send_mouse_raw(pos_flags | BTN_UP_FLAGS[button], button_x_data(button), ax, ay);
        if (rc == RMTDESK_OK) st->buttons_down[button] = 0;
        return rc;
    }
}

int32_t rmtdesk_input_mouse_wheel(RmtdeskInputState* st, int32_t delta_x, int32_t delta_y, float nx, float ny) {
    if (!st || !st->enabled) return RMTDESK_OK;
    LONG ax = 0, ay = 0;
    map_normalized_to_virtual(st, nx, ny, &ax, &ay);
    DWORD pos_flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    int32_t rc = RMTDESK_OK;
    if (delta_y != 0) {
        if (delta_y > 1200) delta_y = 1200;
        if (delta_y < -1200) delta_y = -1200;
        rc = send_mouse_raw(pos_flags | MOUSEEVENTF_WHEEL, (DWORD)delta_y, ax, ay);
    }
    if (delta_x != 0) {
        if (delta_x > 1200) delta_x = 1200;
        if (delta_x < -1200) delta_x = -1200;
        rc = send_mouse_raw(pos_flags | MOUSEEVENTF_HWHEEL, (DWORD)delta_x, ax, ay);
    }
    return rc;
}

int32_t rmtdesk_input_key(RmtdeskInputState* st, uint16_t vk, int32_t extended, int32_t pressed) {
    if (!st || !st->enabled) return RMTDESK_OK;
    if (vk < 8 || vk > 254) return RMTDESK_ERR_INVALID_ARG;

    if (!extended) {
        if (vk == VK_RCONTROL || vk == VK_RMENU || vk == VK_LWIN || vk == VK_RWIN ||
            vk == VK_INSERT || vk == VK_DELETE || vk == VK_HOME || vk == VK_END ||
            vk == VK_PRIOR || vk == VK_NEXT ||
            (vk >= VK_LEFT && vk <= VK_DOWN)) {
            extended = 1;
        }
    }

    if (pressed) {
        int32_t rc = send_key_raw(vk, extended, 0);
        if (rc == RMTDESK_OK) st->keys_down[vk] = extended ? 2 : 1;
        return rc;
    } else {
        int32_t rc = send_key_raw(vk, extended, 1);
        if (rc == RMTDESK_OK) st->keys_down[vk] = 0;
        return rc;
    }
}

int32_t rmtdesk_input_shortcut(RmtdeskInputState* st, uint32_t shortcut_id) {
    if (!st || !st->enabled) return RMTDESK_OK;
    switch (shortcut_id) {
        case RMTDESK_SHORTCUT_ESCAPE:
            send_key_raw(VK_ESCAPE, 0, 0);
            send_key_raw(VK_ESCAPE, 0, 1);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_ALT_TAB:
            send_key_raw(VK_LMENU, 0, 0);
            send_key_raw(VK_TAB, 0, 0);
            send_key_raw(VK_TAB, 0, 1);
            send_key_raw(VK_LMENU, 0, 1);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_WIN_D:
            send_key_raw(VK_LWIN, 1, 0);
            send_key_raw('D', 0, 0);
            send_key_raw('D', 0, 1);
            send_key_raw(VK_LWIN, 1, 1);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_CTRL_SHIFT_ESC:
            send_key_raw(VK_LCONTROL, 0, 0);
            send_key_raw(VK_LSHIFT, 0, 0);
            send_key_raw(VK_ESCAPE, 0, 0);
            send_key_raw(VK_ESCAPE, 0, 1);
            send_key_raw(VK_LSHIFT, 0, 1);
            send_key_raw(VK_LCONTROL, 0, 1);
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_LOCK_SCREEN:
            LockWorkStation();
            return RMTDESK_OK;
        case RMTDESK_SHORTCUT_FILE_EXPLORER:
            send_key_raw(VK_LWIN, 1, 0);
            send_key_raw('E', 0, 0);
            send_key_raw('E', 0, 1);
            send_key_raw(VK_LWIN, 1, 1);
            return RMTDESK_OK;
        default:
            return RMTDESK_ERR_INVALID_ARG;
    }
}
