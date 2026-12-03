#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <CFNetwork/CFNetwork.h>
#import <Security/Security.h>
#include <sys/file.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>
#include "rmtdesk_hal.h"

void rmtdesk_init_dpi_awareness(void) {
    /* macOS Retina HiDPI is handled natively by Cocoa/Metal */
}

void* rmtdesk_single_instance_acquire(const char* mutex_name) {
    if (!mutex_name || !mutex_name[0]) return NULL;
    char path[256];
    snprintf(path, sizeof(path), "/tmp/rmtdesk_%s.lock", mutex_name);
    for (char* p = path + 12; *p; p++) {
        if (*p == '\\' || *p == '/') *p = '_';
    }
    int fd = open(path, O_CREAT | O_RDWR, 0600);
    if (fd < 0) return NULL;
    if (flock(fd, LOCK_EX | LOCK_NB) != 0) {
        close(fd);
        return NULL;
    }
    int* box = (int*)malloc(sizeof(int));
    if (!box) { close(fd); return NULL; }
    *box = fd;
    return box;
}

void rmtdesk_single_instance_release(void* handle) {
    if (!handle) return;
    int fd = *(int*)handle;
    flock(fd, LOCK_UN);
    close(fd);
    free(handle);
}

int32_t rmtdesk_activate_existing_window(const char* title_substring) {
    (void)title_substring;
    return 0;
}

int32_t rmtdesk_window_set_visible(const char* title_substring, int32_t visible) {
    (void)title_substring;
    (void)visible;
    return 0;
}

int32_t rmtdesk_window_post_close(const char* title_substring) {
    (void)title_substring;
    return 0;
}

int32_t rmtdesk_open_url(const char* url_utf8) {
    if (!url_utf8 || !url_utf8[0]) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSURL* url = [NSURL URLWithString:[NSString stringWithUTF8String:url_utf8]];
        return (url && [[NSWorkspace sharedWorkspace] openURL:url]) ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
    }
}

int32_t rmtdesk_launch_msi_installer(const char* msi_path_utf8) {
    (void)msi_path_utf8;
    return RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_autostart_get(void) {
    return 0;
}

int32_t rmtdesk_autostart_set(int32_t enable) {
    (void)enable;
    return RMTDESK_OK;
}

int32_t rmtdesk_set_prevent_sleep(int32_t enable) {
    (void)enable;
    return RMTDESK_OK;
}

RmtdeskTray* rmtdesk_tray_create(
    const uint8_t* icon_rgba,
    uint32_t icon_size,
    const char* tooltip_utf8,
    RmtdeskTrayCallback cb,
    void* user_data
) {
    (void)icon_rgba;
    (void)icon_size;
    (void)tooltip_utf8;
    (void)cb;
    (void)user_data;
    return NULL;
}

void rmtdesk_tray_set_tooltip(RmtdeskTray* tray, const char* tooltip_utf8) {
    (void)tray;
    (void)tooltip_utf8;
}

void rmtdesk_tray_set_menu_labels(RmtdeskTray* tray, const char* open, const char* copy_id, const char* quit) {
    (void)tray;
    (void)open;
    (void)copy_id;
    (void)quit;
}

void rmtdesk_tray_destroy(RmtdeskTray* tray) {
    (void)tray;
}

int32_t rmtdesk_system_http_proxy(const char* url_utf8, char** out_proxy) {
    if (!url_utf8 || !out_proxy) return RMTDESK_ERR_INVALID_ARG;
    *out_proxy = NULL;
    @autoreleasepool {
        NSURL* url = [NSURL URLWithString:[NSString stringWithUTF8String:url_utf8]];
        if (!url) return RMTDESK_ERR_INVALID_ARG;
        NSDictionary* settings = CFBridgingRelease(CFNetworkCopySystemProxySettings());
        if (!settings) return RMTDESK_OK;
        NSArray* proxies = CFBridgingRelease(CFNetworkCopyProxiesForURL(
            (__bridge CFURLRef)url, (__bridge CFDictionaryRef)settings));
        NSDictionary* proxy = proxies.firstObject;
        NSString* type = proxy[(__bridge NSString*)kCFProxyTypeKey];
        if (!type || [type isEqualToString:(__bridge NSString*)kCFProxyTypeNone]) {
            return RMTDESK_OK;
        }
        if (![type isEqualToString:(__bridge NSString*)kCFProxyTypeHTTP] &&
            ![type isEqualToString:(__bridge NSString*)kCFProxyTypeHTTPS]) {
            return RMTDESK_ERR_PLATFORM;
        }
        NSString* host = proxy[(__bridge NSString*)kCFProxyHostNameKey];
        NSNumber* port = proxy[(__bridge NSString*)kCFProxyPortNumberKey];
        if (host.length == 0 || !port) return RMTDESK_ERR_PLATFORM;
        if ([host containsString:@":"] && ![host hasPrefix:@"["]) {
            host = [NSString stringWithFormat:@"[%@]", host];
        }
        NSString* address = [NSString stringWithFormat:@"%@:%@", host, port];
        *out_proxy = strdup(address.UTF8String);
        return *out_proxy ? RMTDESK_OK : RMTDESK_ERR_OOM;
    }
}

int32_t rmtdesk_http_get_utf8(
    const char* url_utf8,
    const char* user_agent_utf8,
    int32_t use_system_proxy,
    char** out_body,
    uint32_t* out_len
) {
    (void)url_utf8;
    (void)user_agent_utf8;
    (void)use_system_proxy;
    (void)out_body;
    (void)out_len;
    return RMTDESK_ERR_PLATFORM;
}

int32_t rmtdesk_http_download_file(
    const char* url_utf8,
    const char* user_agent_utf8,
    int32_t use_system_proxy,
    const char* dest_path_utf8,
    RmtdeskDownloadProgressCb progress_cb,
    void* user_data
) {
    (void)url_utf8;
    (void)user_agent_utf8;
    (void)use_system_proxy;
    (void)dest_path_utf8;
    (void)progress_cb;
    (void)user_data;
    return RMTDESK_ERR_PLATFORM;
}

void rmtdesk_show_error_dialog(const char* title_utf8, const char* message_utf8) {
    @autoreleasepool {
        NSAlert* alert = [[NSAlert alloc] init];
        alert.messageText = title_utf8 ? [NSString stringWithUTF8String:title_utf8] : @"RMTDesk";
        alert.informativeText = message_utf8 ? [NSString stringWithUTF8String:message_utf8] : @"Unexpected error";
        [alert runModal];
    }
}

int32_t rmtdesk_pick_file_utf8(char* out_path, uint32_t cap) {
    if (!out_path || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSOpenPanel* panel = [NSOpenPanel openPanel];
        panel.canChooseFiles = YES;
        panel.canChooseDirectories = NO;
        panel.allowsMultipleSelection = NO;
        if ([panel runModal] != NSModalResponseOK || !panel.URL) return RMTDESK_ERR_NO_FRAME;
        const char* p = [panel.URL.path UTF8String];
        if (!p || strlen(p) + 1 > cap) return RMTDESK_ERR_PLATFORM;
        strcpy(out_path, p);
        return RMTDESK_OK;
    }
}

int32_t rmtdesk_pick_folder_utf8(const char* initial_path, char* out_path, uint32_t cap) {
    if (!out_path || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSOpenPanel* panel = [NSOpenPanel openPanel];
        panel.canChooseFiles = NO;
        panel.canChooseDirectories = YES;
        panel.allowsMultipleSelection = NO;
        NSString* initial = initial_path ? [NSString stringWithUTF8String:initial_path] : nil;
        if (initial.length) panel.directoryURL = [NSURL fileURLWithPath:initial isDirectory:YES];
        if ([panel runModal] != NSModalResponseOK || !panel.URL) return RMTDESK_ERR_NO_FRAME;
        const char* path = panel.URL.path.UTF8String;
        if (!path || strlen(path) >= cap) return RMTDESK_ERR_PLATFORM;
        strcpy(out_path, path);
        return RMTDESK_OK;
    }
}

int32_t rmtdesk_open_folder(const char* path_utf8) {
    if (!path_utf8) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSString* path = [NSString stringWithUTF8String:path_utf8];
        if (!path.length) return RMTDESK_ERR_INVALID_ARG;
        NSURL* url = [NSURL fileURLWithPath:path isDirectory:YES];
        return [[NSWorkspace sharedWorkspace] openURL:url] ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
    }
}

/* On macOS, protect device identity secret via Keychain-backed wrapping or fallback */
int32_t rmtdesk_secret_protect(const uint8_t* plain, uint32_t plain_len, uint8_t** out_cipher, uint32_t* out_len) {
    if (!plain || plain_len == 0 || !out_cipher || !out_len) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSData* data = [NSData dataWithBytes:plain length:plain_len];
        NSDictionary* query = @{
            (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
            (__bridge id)kSecAttrService: @"com.rmtdesk.identity",
            (__bridge id)kSecAttrAccount: @"device-ed25519"
        };
        SecItemDelete((__bridge CFDictionaryRef)query);
        NSMutableDictionary* item = [query mutableCopy];
        item[(__bridge id)kSecValueData] = data;
        OSStatus status = SecItemAdd((__bridge CFDictionaryRef)item, NULL);
        if (status == errSecSuccess) {
            static const char marker[] = "KEYCHAIN_V1";
            uint32_t len = (uint32_t)(sizeof(marker) - 1);
            uint8_t* copy = (uint8_t*)malloc(len);
            if (!copy) return RMTDESK_ERR_OOM;
            memcpy(copy, marker, len);
            *out_cipher = copy;
            *out_len = len;
            return RMTDESK_OK;
        }
    }
    /* Fallback to direct byte copy when running headless without Keychain access */
    uint8_t* copy = (uint8_t*)malloc(plain_len);
    if (!copy) return RMTDESK_ERR_OOM;
    memcpy(copy, plain, plain_len);
    *out_cipher = copy;
    *out_len = plain_len;
    return RMTDESK_OK;
}

int32_t rmtdesk_secret_unprotect(const uint8_t* cipher, uint32_t cipher_len, uint8_t** out_plain, uint32_t* out_len) {
    if (!cipher || cipher_len == 0 || !out_plain || !out_len) return RMTDESK_ERR_INVALID_ARG;
    if (cipher_len == 11 && memcmp(cipher, "KEYCHAIN_V1", 11) == 0) {
        @autoreleasepool {
            NSDictionary* query = @{
                (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
                (__bridge id)kSecAttrService: @"com.rmtdesk.identity",
                (__bridge id)kSecAttrAccount: @"device-ed25519",
                (__bridge id)kSecReturnData: @YES,
                (__bridge id)kSecMatchLimit: (__bridge id)kSecMatchLimitOne
            };
            CFTypeRef result = NULL;
            if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &result) == errSecSuccess && result) {
                NSData* data = (__bridge_transfer NSData*)result;
                uint8_t* copy = (uint8_t*)malloc(data.length);
                if (!copy) return RMTDESK_ERR_OOM;
                memcpy(copy, data.bytes, data.length);
                *out_plain = copy;
                *out_len = (uint32_t)data.length;
                return RMTDESK_OK;
            }
            return RMTDESK_ERR_PLATFORM;
        }
    }
    uint8_t* copy = (uint8_t*)malloc(cipher_len);
    if (!copy) return RMTDESK_ERR_OOM;
    memcpy(copy, cipher, cipher_len);
    *out_plain = copy;
    *out_len = cipher_len;
    return RMTDESK_OK;
}

void rmtdesk_free(void* ptr) {
    free(ptr);
}

uint32_t rmtdesk_clipboard_sequence(void) {
    @autoreleasepool {
        return (uint32_t)[[NSPasteboard generalPasteboard] changeCount];
    }
}

int32_t rmtdesk_clipboard_set_utf8(const char* utf8_text) {
    if (!utf8_text) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSString* str = [NSString stringWithUTF8String:utf8_text];
        if (!str) return RMTDESK_ERR_INVALID_ARG;
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:str forType:NSPasteboardTypeString] ? RMTDESK_OK : RMTDESK_ERR_PLATFORM;
    }
}

int32_t rmtdesk_clipboard_get_utf8(char** out_utf8) {
    if (!out_utf8) return RMTDESK_ERR_INVALID_ARG;
    *out_utf8 = NULL;
    @autoreleasepool {
        NSPasteboard* pb = [NSPasteboard generalPasteboard];
        NSString* str = [pb stringForType:NSPasteboardTypeString];
        if (!str) return RMTDESK_ERR_NO_FRAME;
        const char* utf8 = [str UTF8String];
        if (!utf8) return RMTDESK_ERR_PLATFORM;
        *out_utf8 = strdup(utf8);
        return *out_utf8 ? RMTDESK_OK : RMTDESK_ERR_OOM;
    }
}

int32_t rmtdesk_get_computer_name_utf8(char* buf, uint32_t cap) {
    if (!buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    if (gethostname(buf, cap) != 0) return RMTDESK_ERR_PLATFORM;
    buf[cap - 1] = '\0';
    return RMTDESK_OK;
}

int32_t rmtdesk_get_local_appdata_utf8(char* buf, uint32_t cap) {
    if (!buf || cap == 0) return RMTDESK_ERR_INVALID_ARG;
    @autoreleasepool {
        NSArray<NSString*>* dirs = NSSearchPathForDirectoriesInDomains(NSApplicationSupportDirectory, NSUserDomainMask, YES);
        if (dirs.count == 0) return RMTDESK_ERR_PLATFORM;
        const char* p = [dirs[0] UTF8String];
        if (!p || strlen(p) + 1 > cap) return RMTDESK_ERR_PLATFORM;
        strcpy(buf, p);
        return RMTDESK_OK;
    }
}
