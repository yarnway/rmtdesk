#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <commdlg.h>
#include <wincrypt.h>
#include <shlobj.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

typedef BOOL (WINAPI *PFN_SetProcessDpiAwarenessContext)(HANDLE);

void rmtdesk_init_dpi_awareness(void) {
    HMODULE user32 = GetModuleHandleW(L"user32.dll");
    if (user32) {
        PFN_SetProcessDpiAwarenessContext fn =
            (PFN_SetProcessDpiAwarenessContext)GetProcAddress(user32, "SetProcessDpiAwarenessContext");
        if (fn && fn((HANDLE)(intptr_t)-4)) {
            return;
        }
    }
    SetProcessDPIAware();
}

void* rmtdesk_single_instance_acquire(const char* mutex_name) {
    if (!mutex_name || !mutex_name[0]) return NULL;
    int wlen = MultiByteToWideChar(CP_UTF8, 0, mutex_name, -1, NULL, 0);
    if (wlen <= 0) return NULL;
    wchar_t* wname = (wchar_t*)malloc((size_t)wlen * sizeof(wchar_t));
    if (!wname) return NULL;
    MultiByteToWideChar(CP_UTF8, 0, mutex_name, -1, wname, wlen);

    HANDLE h = CreateMutexW(NULL, TRUE, wname);
    DWORD err = GetLastError();
    free(wname);

    if (!h) return NULL;
    if (err == ERROR_ALREADY_EXISTS) {
        CloseHandle(h);
        return NULL;
    }
    return (void*)h;
}

void rmtdesk_single_instance_release(void* handle) {
    if (handle) {
        ReleaseMutex((HANDLE)handle);
        CloseHandle((HANDLE)handle);
    }
}

typedef struct ActivateWinCtx {
    wchar_t needle[128];
    DWORD self_pid;
    int32_t found;
} ActivateWinCtx;

static BOOL CALLBACK enum_activate_proc(HWND hwnd, LPARAM lparam) {
    ActivateWinCtx* ctx = (ActivateWinCtx*)lparam;
    if (!IsWindowVisible(hwnd)) return TRUE;
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid == ctx->self_pid) return TRUE;
    wchar_t title[256];
    if (GetWindowTextW(hwnd, title, 256) <= 0) return TRUE;
    if (wcsstr(title, ctx->needle) != NULL) {
        if (IsIconic(hwnd)) {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd);
        ctx->found = 1;
        return FALSE;
    }
    return TRUE;
}

int32_t rmtdesk_activate_existing_window(const char* title_substring) {
    if (!title_substring || !title_substring[0]) return 0;
    ActivateWinCtx ctx;
    ZeroMemory(&ctx, sizeof(ctx));
    ctx.self_pid = GetCurrentProcessId();
    if (MultiByteToWideChar(CP_UTF8, 0, title_substring, -1, ctx.needle, 128) <= 0) return 0;
    EnumWindows(enum_activate_proc, (LPARAM)&ctx);
    return ctx.found;
}

void rmtdesk_show_error_dialog(const char* title_utf8, const char* message_utf8) {
    wchar_t wtitle[128] = L"RMTDesk";
    wchar_t wmsg[1024] = L"RMTDesk encountered an error.";
    if (title_utf8 && title_utf8[0]) {
        MultiByteToWideChar(CP_UTF8, 0, title_utf8, -1, wtitle, 128);
    }
    if (message_utf8 && message_utf8[0]) {
        MultiByteToWideChar(CP_UTF8, 0, message_utf8, -1, wmsg, 1024);
    }
    MessageBoxW(NULL, wmsg, wtitle, MB_OK | MB_ICONERROR | MB_TOPMOST);
}

int32_t rmtdesk_pick_file_utf8(char* out_path, uint32_t cap) {
    if (!out_path || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    wchar_t wbuf[1024];
    wbuf[0] = L'\0';
    OPENFILENAMEW ofn;
    ZeroMemory(&ofn, sizeof(ofn));
    ofn.lStructSize = sizeof(ofn);
    ofn.lpstrFile = wbuf;
    ofn.nMaxFile = 1024;
    ofn.lpstrFilter = L"All Files (*.*)\0*.*\0";
    ofn.nFilterIndex = 1;
    ofn.lpstrTitle = L"选择要发送给远端设备的文件";
    ofn.Flags = OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR;
    if (!GetOpenFileNameW(&ofn)) {
        return RMTDESK_ERR_NO_FRAME;
    }
    int n = WideCharToMultiByte(CP_UTF8, 0, wbuf, -1, out_path, (int)cap, NULL, NULL);
    return (n > 1) ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_secret_protect(const uint8_t* plain, uint32_t plain_len, uint8_t** out_cipher, uint32_t* out_len) {
    if (!plain || plain_len == 0 || !out_cipher || !out_len) return RMTDESK_ERR_INVALID_ARG;
    DATA_BLOB in_blob = { plain_len, (BYTE*)plain };
    DATA_BLOB out_blob = { 0, NULL };
    if (!CryptProtectData(&in_blob, L"RMTDesk-Identity", NULL, NULL, NULL, CRYPTPROTECT_UI_FORBIDDEN, &out_blob)) {
        return RMTDESK_ERR_PLATFORM;
    }
    uint8_t* copy = (uint8_t*)malloc(out_blob.cbData);
    if (!copy) {
        LocalFree(out_blob.pbData);
        return RMTDESK_ERR_OOM;
    }
    memcpy(copy, out_blob.pbData, out_blob.cbData);
    *out_cipher = copy;
    *out_len = out_blob.cbData;
    LocalFree(out_blob.pbData);
    return RMTDESK_OK;
}

int32_t rmtdesk_secret_unprotect(const uint8_t* cipher, uint32_t cipher_len, uint8_t** out_plain, uint32_t* out_len) {
    if (!cipher || cipher_len == 0 || !out_plain || !out_len) return RMTDESK_ERR_INVALID_ARG;
    DATA_BLOB in_blob = { cipher_len, (BYTE*)cipher };
    DATA_BLOB out_blob = { 0, NULL };
    if (!CryptUnprotectData(&in_blob, NULL, NULL, NULL, NULL, CRYPTPROTECT_UI_FORBIDDEN, &out_blob)) {
        return RMTDESK_ERR_PLATFORM;
    }
    uint8_t* copy = (uint8_t*)malloc(out_blob.cbData);
    if (!copy) {
        SecureZeroMemory(out_blob.pbData, out_blob.cbData);
        LocalFree(out_blob.pbData);
        return RMTDESK_ERR_OOM;
    }
    memcpy(copy, out_blob.pbData, out_blob.cbData);
    *out_plain = copy;
    *out_len = out_blob.cbData;
    SecureZeroMemory(out_blob.pbData, out_blob.cbData);
    LocalFree(out_blob.pbData);
    return RMTDESK_OK;
}

void rmtdesk_free(void* ptr) {
    free(ptr);
}

uint32_t rmtdesk_clipboard_sequence(void) {
    return (uint32_t)GetClipboardSequenceNumber();
}

int32_t rmtdesk_clipboard_set_utf8(const char* utf8_text) {
    if (!utf8_text) return RMTDESK_ERR_INVALID_ARG;
    int wlen = MultiByteToWideChar(CP_UTF8, 0, utf8_text, -1, NULL, 0);
    if (wlen <= 0) return RMTDESK_ERR_PLATFORM;

    HGLOBAL hmem = GlobalAlloc(GMEM_MOVEABLE, (size_t)wlen * sizeof(wchar_t));
    if (!hmem) return RMTDESK_ERR_OOM;

    wchar_t* dst = (wchar_t*)GlobalLock(hmem);
    if (!dst) {
        GlobalFree(hmem);
        return RMTDESK_ERR_PLATFORM;
    }
    MultiByteToWideChar(CP_UTF8, 0, utf8_text, -1, dst, wlen);
    GlobalUnlock(hmem);

    if (!OpenClipboard(NULL)) {
        GlobalFree(hmem);
        return RMTDESK_ERR_PLATFORM;
    }
    EmptyClipboard();
    if (!SetClipboardData(CF_UNICODETEXT, hmem)) {
        CloseClipboard();
        GlobalFree(hmem);
        return RMTDESK_ERR_PLATFORM;
    }
    CloseClipboard();
    return RMTDESK_OK;
}

int32_t rmtdesk_clipboard_get_utf8(char** out_utf8) {
    if (!out_utf8) return RMTDESK_ERR_INVALID_ARG;
    *out_utf8 = NULL;
    if (!OpenClipboard(NULL)) return RMTDESK_ERR_PLATFORM;

    HANDLE hdata = GetClipboardData(CF_UNICODETEXT);
    if (!hdata) {
        CloseClipboard();
        return RMTDESK_ERR_NO_FRAME;
    }
    const wchar_t* src = (const wchar_t*)GlobalLock(hdata);
    if (!src) {
        CloseClipboard();
        return RMTDESK_ERR_PLATFORM;
    }

    int u8len = WideCharToMultiByte(CP_UTF8, 0, src, -1, NULL, 0, NULL, NULL);
    char* out = NULL;
    if (u8len > 0) {
        out = (char*)malloc((size_t)u8len);
        if (out) {
            WideCharToMultiByte(CP_UTF8, 0, src, -1, out, u8len, NULL, NULL);
        }
    }
    GlobalUnlock(hdata);
    CloseClipboard();

    if (!out) return RMTDESK_ERR_OOM;
    *out_utf8 = out;
    return RMTDESK_OK;
}

int32_t rmtdesk_get_computer_name_utf8(char* buf, uint32_t cap) {
    if (!buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    wchar_t wbuf[256];
    DWORD size = 256;
    if (!GetComputerNameW(wbuf, &size)) return RMTDESK_ERR_PLATFORM;
    int n = WideCharToMultiByte(CP_UTF8, 0, wbuf, -1, buf, (int)cap, NULL, NULL);
    return (n > 0) ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_get_local_appdata_utf8(char* buf, uint32_t cap) {
    if (!buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    wchar_t wpath[MAX_PATH];
    if (FAILED(SHGetFolderPathW(NULL, CSIDL_LOCAL_APPDATA, NULL, SHGFP_TYPE_CURRENT, wpath))) {
        return RMTDESK_ERR_PLATFORM;
    }
    int n = WideCharToMultiByte(CP_UTF8, 0, wpath, -1, buf, (int)cap, NULL, NULL);
    return (n > 0) ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}
