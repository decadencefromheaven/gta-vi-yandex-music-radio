/* phone-kit VISE plugin: starts the web host and carries its messages.
 *
 * The host (plugins\PhoneKit\phone-kit-host.exe) is started the first time a Luau script
 * emits `phone_kit.to_host`, inside a job object that kills it when the game exits. Each line
 * the host writes to stdout is emitted to Luau as `phone_kit.host` (a JSON object); each
 * `phone_kit.to_host` payload goes to the host's stdin as one line. While an app is open
 * (the runtime said {"t":"open"}), key presses go to the host as {"t":"key",...} so text
 * fields can be typed into. The host's stderr goes to phone_kit_host.log beside vise.log.
 *
 * MIT OR Apache-2.0. Built against the VISE SDK (ABI 1.6, needs 1.4: events and keys). */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>

#include <vise.h>

#define HOST_EXE L"PhoneKit\\phone-kit-host.exe"
#define LINE_MAX_BYTES VISE_EVENT_MAX_PAYLOAD_BYTES

static struct {
    const vise_host_api_v1 *host;
    vise_handle_t to_host_sub;
    vise_handle_t key_sub;
    int have_keys;
    wchar_t plugins_dir[MAX_PATH]; /* ...\letilav0.vise\plugins */
    wchar_t vise_dir[MAX_PATH];    /* ...\letilav0.vise */
    CRITICAL_SECTION lock;         /* guards the fields below */
    HANDLE job;
    HANDLE process;
    HANDLE stdin_write;
    HANDLE reader;
    int start_failed;
    volatile LONG app_open;
} s;

static vise_str_view_t view(const char *text, size_t len)
{
    vise_str_view_t v = {text, len};
    return v;
}

static void say(vise_log_level_t level, const char *fmt, ...)
{
    char buf[512];
    va_list ap;
    int n;
    if (!s.host || !s.host->log)
        return;
    va_start(ap, fmt);
    n = vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    if (n < 0)
        return;
    s.host->log(s.host->ctx, level, view(buf, strlen(buf)));
}

/* Folder of this DLL, and the folder above it (VISE's own). */
static int find_dirs(void)
{
    HMODULE self = NULL;
    wchar_t *slash;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            (LPCWSTR)(void *)&find_dirs, &self))
        return 0;
    if (!GetModuleFileNameW(self, s.plugins_dir, MAX_PATH) || GetLastError() == ERROR_INSUFFICIENT_BUFFER)
        return 0;
    slash = wcsrchr(s.plugins_dir, L'\\');
    if (!slash)
        return 0;
    *slash = 0;
    wcscpy_s(s.vise_dir, MAX_PATH, s.plugins_dir);
    slash = wcsrchr(s.vise_dir, L'\\');
    if (!slash)
        return 0;
    *slash = 0;
    return 1;
}

/* Reads the host's stdout and hands each line to Luau (from this thread: emit_event queues it). */
static DWORD WINAPI reader_main(void *pipe)
{
    static char line[LINE_MAX_BYTES + 1];
    size_t len = 0;
    int too_long = 0;
    char buf[4096];
    DWORD got;
    while (ReadFile((HANDLE)pipe, buf, sizeof buf, &got, NULL) && got > 0) {
        for (DWORD i = 0; i < got; i++) {
            char c = buf[i];
            if (c == '\n') {
                if (len > 0 && line[len - 1] == '\r')
                    len--;
                if (too_long)
                    say(VISE_LOG_WARN, "[phone-kit] dropped a host message over %u bytes", (unsigned)LINE_MAX_BYTES);
                else if (len > 0)
                    s.host->emit_event(s.host->ctx, view("phone_kit.host", 14), view(line, len),
                                       VISE_EVENT_EMIT_DEFERRED);
                len = 0;
                too_long = 0;
            } else if (len < LINE_MAX_BYTES) {
                line[len++] = c;
            } else {
                too_long = 1;
            }
        }
    }
    CloseHandle((HANDLE)pipe);
    say(VISE_LOG_INFO, "[phone-kit] host closed its output");
    s.host->emit_event(s.host->ctx, view("phone_kit.host", 14), view("{\"t\":\"gone\"}", 12), VISE_EVENT_EMIT_DEFERRED);
    return 0;
}

static int host_running(void)
{
    return s.process && WaitForSingleObject(s.process, 0) == WAIT_TIMEOUT;
}

static void close_host_handles(void)
{
    if (s.stdin_write) { CloseHandle(s.stdin_write); s.stdin_write = NULL; }
    if (s.process) { CloseHandle(s.process); s.process = NULL; }
    if (s.reader) { CloseHandle(s.reader); s.reader = NULL; }
}

/* Starts the host; call with s.lock held. */
static int start_host(void)
{
    wchar_t exe[MAX_PATH], cmd[3 * MAX_PATH + 64], logpath[MAX_PATH];
    SECURITY_ATTRIBUTES inherit = {sizeof inherit, NULL, TRUE};
    HANDLE in_read = NULL, in_write = NULL, out_read = NULL, out_write = NULL, err = INVALID_HANDLE_VALUE;
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits;

    if (host_running())
        return 1;
    close_host_handles();
    if (s.start_failed)
        return 0;

    swprintf(exe, MAX_PATH, L"%ls\\%ls", s.plugins_dir, HOST_EXE);
    if (GetFileAttributesW(exe) == INVALID_FILE_ATTRIBUTES) {
        say(VISE_LOG_ERROR, "[phone-kit] the web host is missing: plugins\\%ls", HOST_EXE);
        s.start_failed = 1;
        return 0;
    }
    swprintf(cmd, sizeof cmd / sizeof cmd[0], L"\"%ls\" --vise \"%ls\" --pid %lu", exe, s.vise_dir,
             (unsigned long)GetCurrentProcessId());
    swprintf(logpath, MAX_PATH, L"%ls\\phone_kit_host.log", s.vise_dir);

    if (!CreatePipe(&in_read, &in_write, &inherit, 0) || !CreatePipe(&out_read, &out_write, &inherit, 0))
        goto fail;
    SetHandleInformation(in_write, HANDLE_FLAG_INHERIT, 0);
    SetHandleInformation(out_read, HANDLE_FLAG_INHERIT, 0);
    err = CreateFileW(logpath, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_DELETE, &inherit, CREATE_ALWAYS,
                      FILE_ATTRIBUTE_NORMAL, NULL);

    if (!s.job) {
        s.job = CreateJobObjectW(NULL, NULL);
        if (!s.job)
            goto fail;
        ZeroMemory(&limits, sizeof limits);
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(s.job, JobObjectExtendedLimitInformation, &limits, sizeof limits);
    }

    ZeroMemory(&si, sizeof si);
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = in_read;
    si.hStdOutput = out_write;
    si.hStdError = err != INVALID_HANDLE_VALUE ? err : out_write;
    if (!CreateProcessW(exe, cmd, NULL, NULL, TRUE, CREATE_NO_WINDOW | CREATE_SUSPENDED, NULL, s.plugins_dir, &si, &pi))
        goto fail;
    if (!AssignProcessToJobObject(s.job, pi.hProcess))
        say(VISE_LOG_WARN, "[phone-kit] could not tie the host to the game (error %lu); it watches the game itself",
            GetLastError());
    ResumeThread(pi.hThread);
    CloseHandle(pi.hThread);
    CloseHandle(in_read);
    CloseHandle(out_write);
    if (err != INVALID_HANDLE_VALUE)
        CloseHandle(err);

    s.process = pi.hProcess;
    s.stdin_write = in_write;
    s.reader = CreateThread(NULL, 0, reader_main, out_read, 0, NULL);
    if (!s.reader) {
        CloseHandle(out_read);
        TerminateProcess(s.process, 1);
        close_host_handles();
        s.start_failed = 1;
        return 0;
    }
    say(VISE_LOG_INFO, "[phone-kit] web host started (pid %lu)", (unsigned long)pi.dwProcessId);
    return 1;

fail:
    say(VISE_LOG_ERROR, "[phone-kit] could not start the web host (error %lu)", GetLastError());
    if (in_read) CloseHandle(in_read);
    if (in_write) CloseHandle(in_write);
    if (out_read) CloseHandle(out_read);
    if (out_write) CloseHandle(out_write);
    if (err != INVALID_HANDLE_VALUE) CloseHandle(err);
    s.start_failed = 1;
    return 0;
}

static void send_line(const char *data, size_t len)
{
    DWORD put;
    EnterCriticalSection(&s.lock);
    if (start_host() && s.stdin_write) {
        if (!WriteFile(s.stdin_write, data, (DWORD)len, &put, NULL) || !WriteFile(s.stdin_write, "\n", 1, &put, NULL))
            say(VISE_LOG_WARN, "[phone-kit] could not write to the web host (error %lu)", GetLastError());
    }
    LeaveCriticalSection(&s.lock);
}

static int has(vise_str_view_t text, const char *needle)
{
    size_t n = strlen(needle);
    for (size_t i = 0; i + n <= text.len; i++)
        if (memcmp(text.data + i, needle, n) == 0)
            return 1;
    return 0;
}

static void VISE_CALL on_to_host(void *user, vise_str_view_t name, vise_str_view_t payload)
{
    (void)user;
    (void)name;
    if (payload.len == 0 || payload.data[0] != '{')
        return;
    if (has(payload, "\"t\":\"open\""))
        InterlockedExchange(&s.app_open, 1);
    else if (has(payload, "\"t\":\"close\""))
        InterlockedExchange(&s.app_open, 0);
    else if (has(payload, "\"t\":\"retry\""))
        s.start_failed = 0;
    send_line(payload.data, payload.len);
}

/* Key presses while an app is open, as the character they type (US layout fallback via ToUnicode). */
static void VISE_CALL on_key(void *user, uint32_t vk, int32_t down, uint32_t mods)
{
    char msg[128];
    BYTE state[256] = {0};
    WCHAR wide[4] = {0};
    char ch[16] = {0};
    int n;
    (void)user;
    if (!down || !InterlockedCompareExchange(&s.app_open, 1, 1))
        return;
    if (mods & VISE_KEY_MOD_SHIFT)
        state[VK_SHIFT] = 0x80;
    if (GetKeyState(VK_CAPITAL) & 1)
        state[VK_CAPITAL] = 1;
    n = ToUnicode(vk, MapVirtualKeyW(vk, MAPVK_VK_TO_VSC), state, wide, 3, 0);
    if (n == 1 && wide[0] >= 0x20 && wide[0] != '"' && wide[0] != '\\')
        WideCharToMultiByte(CP_UTF8, 0, wide, 1, ch, sizeof ch - 1, NULL, NULL);
    else if (n == 1 && (wide[0] == '"' || wide[0] == '\\'))
        snprintf(ch, sizeof ch, "\\%c", (char)wide[0]);
    snprintf(msg, sizeof msg, "{\"t\":\"key\",\"vk\":%u,\"ch\":\"%s\",\"mods\":%u}", vk, ch, mods);
    /* Keys can arrive on the window thread: queue them like the host's own lines. */
    send_line(msg, strlen(msg));
}

VISE_PLUGIN_ENTRY(const vise_host_api_v1 *host, vise_plugin_info_v1 *info)
{
    int32_t keys = 0;
    vise_status_t st;
    if (!vise_host_compatible(host))
        return VISE_ERR_ABI_MISMATCH;
    if (!info || host->abi_minor < 4 || !host->subscribe_event || !host->emit_event)
        return VISE_ERR_ABI_MISMATCH;
    if (s.host)
        return VISE_ERR_ALREADY_REGISTERED;
    s.host = host;
    InitializeCriticalSection(&s.lock);
    if (!find_dirs()) {
        say(VISE_LOG_ERROR, "[phone-kit] cannot find its own folder");
        s.host = NULL;
        DeleteCriticalSection(&s.lock);
        return VISE_ERR_INVALID_ARG;
    }
    st = host->subscribe_event(host->ctx, view("phone_kit.to_host", 17), on_to_host, NULL, &s.to_host_sub);
    if (st != VISE_OK) {
        s.host = NULL;
        DeleteCriticalSection(&s.lock);
        return st;
    }
    if (host->query_capability && host->query_capability(host->ctx, view("keyboard", 8), &keys) == VISE_OK && keys &&
        host->register_key && host->register_key(host->ctx, on_key, NULL, &s.key_sub) == VISE_OK)
        s.have_keys = 1;

    *info = (vise_plugin_info_v1){
        sizeof(*info), VISE_ABI_MAJOR, VISE_ABI_MINOR,
        view("phone-kit", 9), view("0.3.0", 5), view("dazacode", 8)
    };
    say(VISE_LOG_INFO, "[phone-kit] plugin ready (keyboard %s); the web host starts with the first app",
        s.have_keys ? "on" : "off");
    return VISE_OK;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1 *host)
{
    if (!s.host || host != s.host)
        return;
    host->unsubscribe_event(host->ctx, s.to_host_sub);
    if (s.have_keys)
        host->unregister_key(host->ctx, s.key_sub);
    EnterCriticalSection(&s.lock);
    if (s.stdin_write) {
        DWORD put;
        WriteFile(s.stdin_write, "{\"t\":\"quit\"}\n", 13, &put, NULL);
    }
    if (s.process && WaitForSingleObject(s.process, 1500) == WAIT_TIMEOUT)
        TerminateProcess(s.process, 0);
    close_host_handles();
    if (s.job) { CloseHandle(s.job); s.job = NULL; }
    LeaveCriticalSection(&s.lock);
    say(VISE_LOG_INFO, "[phone-kit] stopped");
    s.host = NULL;
}
