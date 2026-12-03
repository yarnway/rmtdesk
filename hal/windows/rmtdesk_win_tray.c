#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

#define WM_RMTDESK_TRAY         (WM_APP + 42)
#define WM_RMTDESK_SET_TIP      (WM_APP + 43)
#define WM_RMTDESK_QUIT_TRAY    (WM_APP + 44)
#define WM_RMTDESK_TRIGGER_QUIT (WM_APP + 45)

#define ID_TRAY_ICON          1001
#define ID_MENU_OPEN          2001
#define ID_MENU_COPY_ID       2002
#define ID_MENU_EXIT          2003

struct RmtdeskTray {
    HANDLE thread;
    DWORD thread_id;
    HANDLE ready_event;
    HWND hwnd;
    HICON hicon;
    RmtdeskTrayCallback cb;
    void* user_data;
    wchar_t tooltip[128];
    wchar_t menu_open[64];
    wchar_t menu_copy_id[64];
    wchar_t menu_quit[64];
    CRITICAL_SECTION lock;
};

static HICON create_hicon_from_rgba(const uint8_t* rgba, uint32_t size) {
    if (!rgba || size == 0 || size > 256) {
        return LoadIconW(NULL, IDI_APPLICATION);
    }

    BITMAPV5HEADER bi;
    ZeroMemory(&bi, sizeof(bi));
    bi.bV5Size = sizeof(BITMAPV5HEADER);
    bi.bV5Width = (LONG)size;
    bi.bV5Height = -(LONG)size; /* top-down */
    bi.bV5Planes = 1;
    bi.bV5BitCount = 32;
    bi.bV5Compression = BI_BITFIELDS;
    bi.bV5RedMask = 0x00FF0000;
    bi.bV5GreenMask = 0x0000FF00;
    bi.bV5BlueMask = 0x000000FF;
    bi.bV5AlphaMask = 0xFF000000;

    HDC hdc = GetDC(NULL);
    void* bits = NULL;
    HBITMAP color_bmp = CreateDIBSection(hdc, (BITMAPINFO*)&bi, DIB_RGB_COLORS, &bits, NULL, 0);
    ReleaseDC(NULL, hdc);
    if (!color_bmp || !bits) {
        if (color_bmp) DeleteObject(color_bmp);
        return LoadIconW(NULL, IDI_APPLICATION);
    }

    /* Convert RGBA -> premultiplied BGRA for crisp Win32 tray rendering */
    uint8_t* dst = (uint8_t*)bits;
    size_t px_count = (size_t)size * (size_t)size;
    for (size_t i = 0; i < px_count; i++) {
        uint8_t r = rgba[i * 4 + 0];
        uint8_t g = rgba[i * 4 + 1];
        uint8_t b = rgba[i * 4 + 2];
        uint8_t a = rgba[i * 4 + 3];
        dst[i * 4 + 0] = (uint8_t)(((uint32_t)b * a) / 255);
        dst[i * 4 + 1] = (uint8_t)(((uint32_t)g * a) / 255);
        dst[i * 4 + 2] = (uint8_t)(((uint32_t)r * a) / 255);
        dst[i * 4 + 3] = a;
    }

    HBITMAP mask_bmp = CreateBitmap((int)size, (int)size, 1, 1, NULL);
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    ii.fIcon = TRUE;
    ii.hbmColor = color_bmp;
    ii.hbmMask = mask_bmp;

    HICON icon = CreateIconIndirect(&ii);
    DeleteObject(color_bmp);
    if (mask_bmp) DeleteObject(mask_bmp);
    return icon ? icon : LoadIconW(NULL, IDI_APPLICATION);
}

static void show_tray_context_menu(RmtdeskTray* tray) {
    HMENU menu = CreatePopupMenu();
    if (!menu) return;
    EnterCriticalSection(&tray->lock);
    AppendMenuW(menu, MF_STRING, ID_MENU_OPEN, tray->menu_open[0] ? tray->menu_open : L"打开 RMTDesk");
    AppendMenuW(menu, MF_STRING, ID_MENU_COPY_ID, tray->menu_copy_id[0] ? tray->menu_copy_id : L"复制设备 ID");
    AppendMenuW(menu, MF_SEPARATOR, 0, NULL);
    AppendMenuW(menu, MF_STRING, ID_MENU_EXIT, tray->menu_quit[0] ? tray->menu_quit : L"退出 RMTDesk");
    LeaveCriticalSection(&tray->lock);
    SetMenuDefaultItem(menu, ID_MENU_OPEN, FALSE);

    POINT pt;
    GetCursorPos(&pt);
    SetForegroundWindow(tray->hwnd);
    UINT cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        tray->hwnd,
        NULL
    );
    PostMessageW(tray->hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    if (tray->cb) {
        if (cmd == ID_MENU_OPEN) {
            tray->cb(RMTDESK_TRAY_EVENT_SHOW, tray->user_data);
        } else if (cmd == ID_MENU_COPY_ID) {
            tray->cb(RMTDESK_TRAY_EVENT_COPY_ID, tray->user_data);
        } else if (cmd == ID_MENU_EXIT) {
            tray->cb(RMTDESK_TRAY_EVENT_QUIT, tray->user_data);
        }
    }
}

static LRESULT CALLBACK tray_wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    RmtdeskTray* tray = (RmtdeskTray*)GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    switch (msg) {
        case WM_RMTDESK_TRAY: {
            UINT ev = LOWORD(lp);
            if (tray && (ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK)) {
                if (tray->cb) tray->cb(RMTDESK_TRAY_EVENT_SHOW, tray->user_data);
            } else if (tray && (ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU)) {
                show_tray_context_menu(tray);
            }
            return 0;
        }
        case WM_RMTDESK_SET_TIP: {
            if (tray) {
                NOTIFYICONDATAW nid;
                ZeroMemory(&nid, sizeof(nid));
                nid.cbSize = sizeof(nid);
                nid.hWnd = hwnd;
                nid.uID = ID_TRAY_ICON;
                nid.uFlags = NIF_TIP;
                EnterCriticalSection(&tray->lock);
                wcsncpy_s(nid.szTip, 128, tray->tooltip, _TRUNCATE);
                LeaveCriticalSection(&tray->lock);
                Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
            return 0;
        }
        case WM_RMTDESK_QUIT_TRAY: {
            DestroyWindow(hwnd);
            return 0;
        }
        case WM_RMTDESK_TRIGGER_QUIT: {
            if (tray && tray->cb) {
                tray->cb(RMTDESK_TRAY_EVENT_QUIT, tray->user_data);
            }
            return 0;
        }
        case WM_DESTROY: {
            NOTIFYICONDATAW nid;
            ZeroMemory(&nid, sizeof(nid));
            nid.cbSize = sizeof(nid);
            nid.hWnd = hwnd;
            nid.uID = ID_TRAY_ICON;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            return 0;
        }
        default:
            return DefWindowProcW(hwnd, msg, wp, lp);
    }
}

static DWORD WINAPI tray_thread_proc(LPVOID param) {
    RmtdeskTray* tray = (RmtdeskTray*)param;
    HINSTANCE hinst = GetModuleHandleW(NULL);

    WNDCLASSEXW wc;
    ZeroMemory(&wc, sizeof(wc));
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = tray_wnd_proc;
    wc.hInstance = hinst;
    wc.lpszClassName = L"RMTDeskTrayHiddenWindowClass";
    RegisterClassExW(&wc);

    tray->hwnd = CreateWindowExW(
        0,
        wc.lpszClassName,
        L"TrayMessageSink",
        0,
        0, 0, 0, 0,
        NULL,
        NULL,
        hinst,
        NULL
    );

    if (tray->hwnd) {
        SetWindowLongPtrW(tray->hwnd, GWLP_USERDATA, (LONG_PTR)tray);
        NOTIFYICONDATAW nid;
        ZeroMemory(&nid, sizeof(nid));
        nid.cbSize = sizeof(nid);
        nid.hWnd = tray->hwnd;
        nid.uID = ID_TRAY_ICON;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_RMTDESK_TRAY;
        nid.hIcon = tray->hicon;
        EnterCriticalSection(&tray->lock);
        wcsncpy_s(nid.szTip, 128, tray->tooltip, _TRUNCATE);
        LeaveCriticalSection(&tray->lock);
        Shell_NotifyIconW(NIM_ADD, &nid);
    }

    SetEvent(tray->ready_event);

    MSG msg;
    while (GetMessageW(&msg, NULL, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    return 0;
}

RmtdeskTray* rmtdesk_tray_create(
    const uint8_t* icon_rgba,
    uint32_t icon_size,
    const char* tooltip_utf8,
    RmtdeskTrayCallback cb,
    void* user_data
) {
    RmtdeskTray* tray = (RmtdeskTray*)calloc(1, sizeof(RmtdeskTray));
    if (!tray) return NULL;

    InitializeCriticalSection(&tray->lock);
    tray->cb = cb;
    tray->user_data = user_data;
    tray->hicon = create_hicon_from_rgba(icon_rgba, icon_size);
    if (tooltip_utf8 && tooltip_utf8[0]) {
        MultiByteToWideChar(CP_UTF8, 0, tooltip_utf8, -1, tray->tooltip, 128);
    } else {
        wcsncpy_s(tray->tooltip, 128, L"RMTDesk 远程桌面", _TRUNCATE);
    }

    tray->ready_event = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!tray->ready_event) {
        if (tray->hicon) DestroyIcon(tray->hicon);
        DeleteCriticalSection(&tray->lock);
        free(tray);
        return NULL;
    }
    tray->thread = CreateThread(NULL, 0, tray_thread_proc, tray, 0, &tray->thread_id);
    if (!tray->thread) {
        CloseHandle(tray->ready_event);
        if (tray->hicon) DestroyIcon(tray->hicon);
        DeleteCriticalSection(&tray->lock);
        free(tray);
        return NULL;
    }

    HANDLE wait_handles[2] = { tray->ready_event, tray->thread };
    DWORD wait_rc = WaitForMultipleObjects(2, wait_handles, FALSE, INFINITE);
    CloseHandle(tray->ready_event);
    tray->ready_event = NULL;
    if (wait_rc == WAIT_OBJECT_0 + 1) {
        CloseHandle(tray->thread);
        if (tray->hicon) DestroyIcon(tray->hicon);
        DeleteCriticalSection(&tray->lock);
        free(tray);
        return NULL;
    }
    return tray;
}

void rmtdesk_tray_set_tooltip(RmtdeskTray* tray, const char* tooltip_utf8) {
    if (!tray || !tooltip_utf8 || !tray->hwnd) return;
    EnterCriticalSection(&tray->lock);
    MultiByteToWideChar(CP_UTF8, 0, tooltip_utf8, -1, tray->tooltip, 128);
    LeaveCriticalSection(&tray->lock);
    PostMessageW(tray->hwnd, WM_RMTDESK_SET_TIP, 0, 0);
}

void rmtdesk_tray_set_menu_labels(RmtdeskTray* tray, const char* open, const char* copy_id, const char* quit) {
    if (!tray || !open || !copy_id || !quit) return;

    wchar_t labels[3][64];
    if (!MultiByteToWideChar(CP_UTF8, 0, open, -1, labels[0], 64)
        || !MultiByteToWideChar(CP_UTF8, 0, copy_id, -1, labels[1], 64)
        || !MultiByteToWideChar(CP_UTF8, 0, quit, -1, labels[2], 64)) return;

    EnterCriticalSection(&tray->lock);
    wcscpy_s(tray->menu_open, 64, labels[0]);
    wcscpy_s(tray->menu_copy_id, 64, labels[1]);
    wcscpy_s(tray->menu_quit, 64, labels[2]);
    LeaveCriticalSection(&tray->lock);
}

void rmtdesk_tray_destroy(RmtdeskTray* tray) {
    if (!tray) return;
    if (tray->hwnd) {
        PostMessageW(tray->hwnd, WM_CANCELMODE, 0, 0);
        PostMessageW(tray->hwnd, WM_RMTDESK_QUIT_TRAY, 0, 0);
    }
    if (tray->thread) {
        if (GetCurrentThreadId() != tray->thread_id) {
            WaitForSingleObject(tray->thread, INFINITE);
        }
        CloseHandle(tray->thread);
    }
    if (tray->hicon) DestroyIcon(tray->hicon);
    DeleteCriticalSection(&tray->lock);
    free(tray);
}
