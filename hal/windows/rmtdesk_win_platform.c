#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <windows.h>
#include <commdlg.h>
#include <shellapi.h>
#include <wincrypt.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <stdio.h>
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

    HANDLE h = CreateMutexW(NULL, FALSE, wname);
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
        CloseHandle((HANDLE)handle);
    }
}

typedef struct FindWinCtx {
    wchar_t needle[128];
    DWORD self_pid;
    int32_t match_self_only;
    HWND found;
} FindWinCtx;

static BOOL CALLBACK enum_find_win_proc(HWND hwnd, LPARAM lparam) {
    FindWinCtx* ctx = (FindWinCtx*)lparam;
    if (GetWindow(hwnd, GW_OWNER) != NULL) return TRUE;
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (ctx->match_self_only) {
        if (pid != ctx->self_pid) return TRUE;
    } else {
        if (pid == ctx->self_pid) return TRUE;
    }
    wchar_t cls[64];
    if (GetClassNameW(hwnd, cls, 64) > 0 && wcscmp(cls, L"RMTDeskTrayHiddenWindowClass") == 0) {
        return TRUE;
    }
    wchar_t title[256];
    if (GetWindowTextW(hwnd, title, 256) <= 0) return TRUE;
    if (wcsstr(title, ctx->needle) != NULL) {
        ctx->found = hwnd;
        return FALSE;
    }
    return TRUE;
}

static HWND find_window_by_title(const char* title_substring, int32_t match_self_only) {
    if (!title_substring || !title_substring[0]) return NULL;
    FindWinCtx ctx;
    ZeroMemory(&ctx, sizeof(ctx));
    ctx.self_pid = GetCurrentProcessId();
    ctx.match_self_only = match_self_only;
    if (MultiByteToWideChar(CP_UTF8, 0, title_substring, -1, ctx.needle, 128) <= 0) return NULL;
    EnumWindows(enum_find_win_proc, (LPARAM)&ctx);
    return ctx.found;
}

int32_t rmtdesk_activate_existing_window(const char* title_substring) {
    HWND hwnd = find_window_by_title(title_substring, 0);
    if (!hwnd) return 0;
    ShowWindow(hwnd, IsIconic(hwnd) ? SW_RESTORE : SW_SHOW);
    SetForegroundWindow(hwnd);
    return 1;
}

int32_t rmtdesk_window_set_visible(const char* title_substring, int32_t visible) {
    HWND hwnd = find_window_by_title(title_substring, 1);
    if (!hwnd) return 0;
    if (visible) {
        ShowWindow(hwnd, IsIconic(hwnd) ? SW_RESTORE : SW_SHOW);
        SetForegroundWindow(hwnd);
    } else {
        ShowWindow(hwnd, SW_HIDE);
    }
    return 1;
}

int32_t rmtdesk_window_post_close(const char* title_substring) {
    HWND hwnd = find_window_by_title(title_substring, 1);
    if (!hwnd) return 0;
    if (!IsWindowVisible(hwnd)) {
        ShowWindow(hwnd, SW_SHOWNA);
    }
    PostMessageW(hwnd, WM_CLOSE, 0, 0);
    return 1;
}

int32_t rmtdesk_open_url(const char* url_utf8) {
    if (!url_utf8 || !url_utf8[0]) return RMTDESK_ERR_INVALID_ARG;
    for (const unsigned char* p = (const unsigned char*)url_utf8; *p; ++p) {
        if (*p < 0x20 || *p == 0x7f) return RMTDESK_ERR_INVALID_ARG;
    }
    if (_strnicmp(url_utf8, "https://", 8) != 0 && _strnicmp(url_utf8, "http://", 7) != 0) {
        return RMTDESK_ERR_INVALID_ARG;
    }
    wchar_t wurl[1024];
    int n = MultiByteToWideChar(CP_UTF8, 0, url_utf8, -1, wurl, 1024);
    if (n <= 0) return RMTDESK_ERR_INVALID_ARG;
    wurl[1023] = L'\0';
    INT_PTR rc = (INT_PTR)ShellExecuteW(NULL, L"open", wurl, NULL, NULL, SW_SHOWNORMAL);
    return rc > 32 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

static wchar_t* utf8_path_to_wide(const char* path) {
    if (!path || !path[0]) return NULL;
    int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, NULL, 0);
    if (length <= 0) return NULL;
    wchar_t* wide = (wchar_t*)malloc((size_t)length * sizeof(*wide));
    if (wide && !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, wide, length)) {
        free(wide);
        return NULL;
    }
    return wide;
}

int32_t rmtdesk_open_folder(const char* path_utf8) {
    wchar_t* path = utf8_path_to_wide(path_utf8);
    if (!path) return RMTDESK_ERR_INVALID_ARG;
    DWORD attributes = GetFileAttributesW(path);
    INT_PTR result = 0;
    if (attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY)) {
        result = (INT_PTR)ShellExecuteW(NULL, L"open", path, NULL, NULL, SW_SHOWNORMAL);
    }
    free(path);
    return result > 32 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_pick_folder_utf8(const char* initial_path, char* out_path, uint32_t cap) {
    if (!out_path || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    HRESULT init = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(init)) return RMTDESK_ERR_PLATFORM;

    IFileOpenDialog* dialog = NULL;
    IShellItem* selected = NULL;
    wchar_t* path = NULL;
    HRESULT hr = CoCreateInstance(&CLSID_FileOpenDialog, NULL, CLSCTX_INPROC_SERVER,
                                  &IID_IFileOpenDialog, (void**)&dialog);
    if (SUCCEEDED(hr)) {
        FILEOPENDIALOGOPTIONS options;
        hr = IFileOpenDialog_GetOptions(dialog, &options);
        if (SUCCEEDED(hr)) {
            hr = IFileOpenDialog_SetOptions(dialog, options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        }
    }
    if (SUCCEEDED(hr)) {
        wchar_t* initial = utf8_path_to_wide(initial_path);
        IShellItem* start = NULL;
        if (initial && SUCCEEDED(SHCreateItemFromParsingName(initial, NULL, &IID_IShellItem, (void**)&start))) {
            IFileOpenDialog_SetFolder(dialog, start);
            IShellItem_Release(start);
        }
        free(initial);
        hr = IFileOpenDialog_Show(dialog, find_window_by_title("RMTDesk", 1));
    }
    if (SUCCEEDED(hr)) hr = IFileOpenDialog_GetResult(dialog, &selected);
    if (SUCCEEDED(hr)) hr = IShellItem_GetDisplayName(selected, SIGDN_FILESYSPATH, &path);

    int32_t result = RMTDESK_ERR_PLATFORM;
    if (SUCCEEDED(hr) && WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, path, -1,
                                            out_path, (int)cap, NULL, NULL) > 0) {
        result = RMTDESK_OK;
    } else if (hr == HRESULT_FROM_WIN32(ERROR_CANCELLED)) {
        result = RMTDESK_ERR_NO_FRAME;
    }
    CoTaskMemFree(path);
    if (selected) IShellItem_Release(selected);
    if (dialog) IFileOpenDialog_Release(dialog);
    CoUninitialize();
    return result;
}

int32_t rmtdesk_launch_msi_installer(const char* msi_path_utf8) {
    if (!msi_path_utf8 || !msi_path_utf8[0]) return RMTDESK_ERR_INVALID_ARG;
    wchar_t wpath[1024];
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, msi_path_utf8, -1, wpath, 1024);
    if (n <= 0) return RMTDESK_ERR_INVALID_ARG;
    wpath[1023] = L'\0';
    for (const wchar_t* p = wpath; *p; ++p) {
        if (*p == L'"' || *p < 0x20) return RMTDESK_ERR_INVALID_ARG;
    }
    size_t wlen = wcslen(wpath);
    if (wlen < 4 || _wcsicmp(wpath + wlen - 4, L".msi") != 0) {
        return RMTDESK_ERR_INVALID_ARG;
    }
    DWORD attrs = GetFileAttributesW(wpath);
    if (attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY)) {
        return RMTDESK_ERR_INVALID_ARG;
    }
    wchar_t sysdir[MAX_PATH];
    UINT slen = GetSystemDirectoryW(sysdir, MAX_PATH);
    if (slen == 0 || slen >= MAX_PATH - 16) return RMTDESK_ERR_PLATFORM;
    wchar_t msiexec_path[MAX_PATH];
    _snwprintf_s(msiexec_path, MAX_PATH, _TRUNCATE, L"%s\\msiexec.exe", sysdir);

    wchar_t params[1200];
    _snwprintf_s(params, 1200, _TRUNCATE, L"/i \"%s\" /passive /norestart", wpath);
    INT_PTR rc = (INT_PTR)ShellExecuteW(NULL, L"open", msiexec_path, params, NULL, SW_SHOWNORMAL);
    return rc > 32 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

static const wchar_t* RMTDESK_RUN_KEY = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
static const wchar_t* RMTDESK_RUN_VALUE = L"RMTDesk";

int32_t rmtdesk_autostart_get(void) {
    HKEY hkey = NULL;
    if (RegOpenKeyExW(HKEY_CURRENT_USER, RMTDESK_RUN_KEY, 0, KEY_QUERY_VALUE, &hkey) != ERROR_SUCCESS) {
        return 0;
    }
    DWORD type = 0;
    DWORD bytes = 0;
    LONG rc = RegQueryValueExW(hkey, RMTDESK_RUN_VALUE, NULL, &type, NULL, &bytes);
    RegCloseKey(hkey);
    return (rc == ERROR_SUCCESS && type == REG_SZ && bytes > sizeof(wchar_t)) ? 1 : 0;
}

int32_t rmtdesk_autostart_set(int32_t enable) {
    HKEY hkey = NULL;
    if (RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RMTDESK_RUN_KEY,
            0,
            NULL,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            NULL,
            &hkey,
            NULL
        ) != ERROR_SUCCESS) {
        return RMTDESK_ERR_PLATFORM;
    }
    LONG rc;
    if (enable) {
        wchar_t exe_path[MAX_PATH];
        DWORD n = GetModuleFileNameW(NULL, exe_path, MAX_PATH);
        if (n == 0 || n >= MAX_PATH) {
            RegCloseKey(hkey);
            return RMTDESK_ERR_PLATFORM;
        }
        wchar_t cmd[MAX_PATH + 32];
        _snwprintf_s(cmd, MAX_PATH + 32, _TRUNCATE, L"\"%s\" --minimized", exe_path);
        DWORD cb = (DWORD)((wcslen(cmd) + 1) * sizeof(wchar_t));
        rc = RegSetValueExW(hkey, RMTDESK_RUN_VALUE, 0, REG_SZ, (const BYTE*)cmd, cb);
    } else {
        rc = RegDeleteValueW(hkey, RMTDESK_RUN_VALUE);
        if (rc == ERROR_FILE_NOT_FOUND) rc = ERROR_SUCCESS;
    }
    RegCloseKey(hkey);
    return (rc == ERROR_SUCCESS) ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_set_prevent_sleep(int32_t enable) {
    EXECUTION_STATE flags = enable
        ? (ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
        : ES_CONTINUOUS;
    EXECUTION_STATE prev = SetThreadExecutionState(flags);
    return prev != 0 ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}

void rmtdesk_show_error_dialog(const char* title_utf8, const char* message_utf8) {
    wchar_t wtitle[128] = L"RMTDesk";
    wchar_t wmsg[1024] = L"RMTDesk encountered an error.";
    if (title_utf8 && title_utf8[0]) {
        wchar_t tmp[128];
        if (MultiByteToWideChar(CP_UTF8, 0, title_utf8, -1, tmp, 128) > 0) {
            tmp[127] = L'\0';
            wcscpy_s(wtitle, 128, tmp);
        }
    }
    if (message_utf8 && message_utf8[0]) {
        wchar_t tmp[1024];
        if (MultiByteToWideChar(CP_UTF8, 0, message_utf8, -1, tmp, 1024) > 0) {
            tmp[1023] = L'\0';
            wcscpy_s(wmsg, 1024, tmp);
        }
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
