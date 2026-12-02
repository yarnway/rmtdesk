#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <winhttp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

static wchar_t* utf8_to_wide_alloc(const char* utf8) {
    if (!utf8) return NULL;
    int len = MultiByteToWideChar(CP_UTF8, 0, utf8, -1, NULL, 0);
    if (len <= 0) return NULL;
    wchar_t* out = (wchar_t*)malloc((size_t)len * sizeof(wchar_t));
    if (!out) return NULL;
    MultiByteToWideChar(CP_UTF8, 0, utf8, -1, out, len);
    return out;
}

static int open_http_request(
    const char* url_utf8,
    const char* user_agent_utf8,
    HINTERNET* out_session,
    HINTERNET* out_connect,
    HINTERNET* out_request,
    uint64_t* out_content_length
) {
    wchar_t* wurl = utf8_to_wide_alloc(url_utf8);
    wchar_t* wua = utf8_to_wide_alloc(user_agent_utf8 ? user_agent_utf8 : "RMTDesk/0.7");
    if (!wurl || !wua) {
        free(wurl);
        free(wua);
        return RMTDESK_ERR_INVALID_ARG;
    }

    URL_COMPONENTS uc;
    ZeroMemory(&uc, sizeof(uc));
    uc.dwStructSize = sizeof(uc);
    wchar_t host[256];
    wchar_t path[1024];
    uc.lpszHostName = host;
    uc.dwHostNameLength = 256;
    uc.lpszUrlPath = path;
    uc.dwUrlPathLength = 1024;

    if (!WinHttpCrackUrl(wurl, 0, 0, &uc)) {
        free(wurl);
        free(wua);
        return RMTDESK_ERR_INVALID_ARG;
    }
    free(wurl);

    HINTERNET hSession = WinHttpOpen(
        wua,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_NO_PROXY_NAME,
        WINHTTP_NO_PROXY_BYPASS,
        0
    );
    if (!hSession && GetLastError() == ERROR_INVALID_PARAMETER) {
        hSession = WinHttpOpen(wua, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                               WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
        if (hSession) {
            DWORD protocols = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            WinHttpSetOption(hSession, WINHTTP_OPTION_SECURE_PROTOCOLS, &protocols, sizeof(protocols));
        }
    }
    free(wua);
    if (!hSession) return RMTDESK_ERR_PLATFORM;

    WinHttpSetTimeouts(hSession, 10000, 10000, 15000, 30000);
    DWORD redirect = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
    WinHttpSetOption(hSession, WINHTTP_OPTION_REDIRECT_POLICY, &redirect, sizeof(redirect));

    HINTERNET hConnect = WinHttpConnect(hSession, host, uc.nPort, 0);
    if (!hConnect) {
        WinHttpCloseHandle(hSession);
        return RMTDESK_ERR_PLATFORM;
    }

    DWORD flags = (uc.nScheme == INTERNET_SCHEME_HTTPS) ? WINHTTP_FLAG_SECURE : 0;
    HINTERNET hRequest = WinHttpOpenRequest(
        hConnect,
        L"GET",
        path[0] ? path : L"/",
        NULL,
        WINHTTP_NO_REFERER,
        WINHTTP_DEFAULT_ACCEPT_TYPES,
        flags
    );
    if (!hRequest) {
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return RMTDESK_ERR_PLATFORM;
    }

    WinHttpAddRequestHeaders(
        hRequest,
        L"Accept: application/vnd.github+json, application/octet-stream, */*\r\n",
        (DWORD)-1,
        WINHTTP_ADDREQ_FLAG_ADD
    );

    if (!WinHttpSendRequest(hRequest, WINHTTP_NO_ADDITIONAL_HEADERS, 0, WINHTTP_NO_REQUEST_DATA, 0, 0, 0) ||
        !WinHttpReceiveResponse(hRequest, NULL)) {
        WinHttpCloseHandle(hRequest);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return RMTDESK_ERR_PLATFORM;
    }

    DWORD status = 0;
    DWORD status_sz = sizeof(status);
    WinHttpQueryHeaders(
        hRequest,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_HEADER_NAME_BY_INDEX,
        &status,
        &status_sz,
        WINHTTP_NO_HEADER_INDEX
    );
    if (status < 200 || status >= 300) {
        WinHttpCloseHandle(hRequest);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return (status == 404) ? RMTDESK_ERR_NO_FRAME : RMTDESK_ERR_PLATFORM;
    }

    if (out_content_length) {
        wchar_t cl_buf[64];
        DWORD cl_sz = sizeof(cl_buf);
        if (WinHttpQueryHeaders(
                hRequest,
                WINHTTP_QUERY_CONTENT_LENGTH,
                WINHTTP_HEADER_NAME_BY_INDEX,
                cl_buf,
                &cl_sz,
                WINHTTP_NO_HEADER_INDEX)) {
            *out_content_length = _wcstoui64(cl_buf, NULL, 10);
        } else {
            *out_content_length = 0;
        }
    }

    *out_session = hSession;
    *out_connect = hConnect;
    *out_request = hRequest;
    return RMTDESK_OK;
}

int32_t rmtdesk_http_get_utf8(
    const char* url_utf8,
    const char* user_agent_utf8,
    char** out_body,
    uint32_t* out_len
) {
    if (!url_utf8 || !out_body || !out_len) return RMTDESK_ERR_INVALID_ARG;
    *out_body = NULL;
    *out_len = 0;

    HINTERNET hSession = NULL, hConnect = NULL, hRequest = NULL;
    int rc = open_http_request(url_utf8, user_agent_utf8, &hSession, &hConnect, &hRequest, NULL);
    if (rc != RMTDESK_OK) return rc;

    size_t cap = 16384;
    size_t len = 0;
    char* buf = (char*)malloc(cap);
    if (!buf) {
        WinHttpCloseHandle(hRequest);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return RMTDESK_ERR_OOM;
    }

    for (;;) {
        DWORD avail = 0;
        if (!WinHttpQueryDataAvailable(hRequest, &avail) || avail == 0) break;
        if (len + avail + 1 > 4 * 1024 * 1024) {
            free(buf);
            WinHttpCloseHandle(hRequest);
            WinHttpCloseHandle(hConnect);
            WinHttpCloseHandle(hSession);
            return RMTDESK_ERR_PLATFORM;
        }
        if (len + avail + 1 > cap) {
            size_t new_cap = cap * 2;
            while (new_cap < len + avail + 1) new_cap *= 2;
            char* nb = (char*)realloc(buf, new_cap);
            if (!nb) {
                free(buf);
                WinHttpCloseHandle(hRequest);
                WinHttpCloseHandle(hConnect);
                WinHttpCloseHandle(hSession);
                return RMTDESK_ERR_OOM;
            }
            buf = nb;
            cap = new_cap;
        }
        DWORD read = 0;
        if (!WinHttpReadData(hRequest, buf + len, avail, &read) || read == 0) break;
        len += read;
    }

    buf[len] = '\0';
    WinHttpCloseHandle(hRequest);
    WinHttpCloseHandle(hConnect);
    WinHttpCloseHandle(hSession);

    *out_body = buf;
    *out_len = (uint32_t)len;
    return RMTDESK_OK;
}

int32_t rmtdesk_http_download_file(
    const char* url_utf8,
    const char* user_agent_utf8,
    const char* dest_path_utf8,
    RmtdeskDownloadProgressCb progress_cb,
    void* user_data
) {
    if (!url_utf8 || !dest_path_utf8) return RMTDESK_ERR_INVALID_ARG;
    wchar_t* wdest = utf8_to_wide_alloc(dest_path_utf8);
    if (!wdest) return RMTDESK_ERR_OOM;

    HINTERNET hSession = NULL, hConnect = NULL, hRequest = NULL;
    uint64_t total_bytes = 0;
    int rc = open_http_request(url_utf8, user_agent_utf8, &hSession, &hConnect, &hRequest, &total_bytes);
    if (rc != RMTDESK_OK) {
        free(wdest);
        return rc;
    }

    HANDLE hFile = CreateFileW(wdest, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    free(wdest);
    if (hFile == INVALID_HANDLE_VALUE) {
        WinHttpCloseHandle(hRequest);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return RMTDESK_ERR_PLATFORM;
    }

    uint8_t chunk[65536];
    uint64_t downloaded = 0;
    int write_ok = 1;
    for (;;) {
        DWORD read = 0;
        if (!WinHttpReadData(hRequest, chunk, sizeof(chunk), &read)) {
            write_ok = 0;
            break;
        }
        if (read == 0) break;
        DWORD written = 0;
        if (!WriteFile(hFile, chunk, read, &written, NULL) || written != read) {
            write_ok = 0;
            break;
        }
        downloaded += written;
        if (progress_cb) {
            progress_cb(downloaded, total_bytes, user_data);
        }
    }

    CloseHandle(hFile);
    WinHttpCloseHandle(hRequest);
    WinHttpCloseHandle(hConnect);
    WinHttpCloseHandle(hSession);

    return write_ok ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
}
