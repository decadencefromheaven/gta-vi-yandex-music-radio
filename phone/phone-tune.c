#include <windows.h>
#include <string.h>
#include <vise.h>

static vise_handle_t tick_handle;
static vise_handle_t event_handle;
static const vise_host_api_v1 *api;

/* Known wearable sets from VISE's 1.0.2.1 wardrobe catalog, itself derived
 * from ACDevkit/Kerosene (MIT). Both protagonists and colour variants. */
static const uint32_t headphones[] = {
    0x2B6BA4B2, 0x4389A18C, 0x70E4AFA7, 0xE2A45FC7, 0x3EC3CB62,
    0x946EC35D, 0x1C9106FD, 0x8F1038A0, 0x5D49550B, 0xF9FDC1D7,
    0x4FC76D69, 0x672D68D3, 0xDE6DE310, 0xFD5152D1, 0x397E1933,
    0xC645E4BB, 0xAC1F7E74, 0xB45840E0, 0x58A3096F, 0x6CE98009,
    0xD0B5479F, 0xEB352E99, 0x6AD3ADD0, 0x9BDFDDF5, 0xA4D436FA
};

/* The radio emitter can exist even when the character has no headphones.
 * Check the actual player ped and equipped components before tuning. */
static int receiver(void) {
    vise_native_ctx_v1 ped = {sizeof(ped)};
    if (api->invoke_native(api->ctx, UINT64_C(0x6471F11FF69D8A77), &ped) != VISE_OK ||
        ped.return_count < 2 || !(ped.returns[0] || ped.returns[1])) return -1;

    vise_native_ctx_v1 car = {sizeof(car), 5};
    car.args[0] = ped.returns[0];
    car.args[1] = ped.returns[1];
    if (api->invoke_native(api->ctx, UINT64_C(0xE2DA35F466854298), &car) != VISE_OK || !car.return_count) return -1;
    if (car.returns[0]) return 1;

    for (size_t i = 0; i < sizeof(headphones) / sizeof(headphones[0]); ++i) {
        vise_native_ctx_v1 component = {sizeof(component), 3};
        component.args[0] = ped.returns[0];
        component.args[1] = ped.returns[1];
        component.args[2] = headphones[i];
        if (api->invoke_native(api->ctx, UINT64_C(0xB9548C32BD16DC09), &component) != VISE_OK || !component.return_count) return -1;
        if (component.returns[0]) return 2;
    }
    return 0;
}

static vise_str_view_t view(const char *text) {
    vise_str_view_t result = {text, strlen(text)};
    return result;
}

static int has(vise_str_view_t text, const char *needle) {
    size_t n = strlen(needle);
    for (size_t i = 0; i + n <= text.len; ++i)
        if (memcmp(text.data + i, needle, n) == 0) return 1;
    return 0;
}

static void capture_input(int active) {
    HMODULE radio = GetModuleHandleW(L"yandex-radio.dll");
    if (!radio) return;
    typedef void (WINAPI *capture_fn)(int);
    capture_fn capture = (capture_fn)GetProcAddress(radio, "ym_phone_capture");
    if (capture) capture(active);
}

static void VISE_CALL on_phone_event(void *user, vise_str_view_t name, vise_str_view_t payload) {
    (void)user;
    (void)name;
    if (has(payload, "\"t\":\"open\"")) capture_input(1);
    else if (has(payload, "\"t\":\"close\"")) capture_input(0);
}

static void VISE_CALL on_tick(void *user, double dt_seconds) {
    (void)user;
    (void)dt_seconds;
    HMODULE radio = GetModuleHandleW(L"yandex-radio.dll");
    if (!radio) return;
    typedef int (WINAPI *pending_fn)(void);
    typedef void (WINAPI *tune_fn)(int);
    pending_fn pending = (pending_fn)GetProcAddress(radio, "ym_phone_tune_pending");
    tune_fn tune = (tune_fn)GetProcAddress(radio, "ym_phone_tune_checked_tick");
    if (pending && tune && pending()) tune(receiver());
}

VISE_PLUGIN_ENTRY(const vise_host_api_v1 *host, vise_plugin_info_v1 *info) {
    if (!vise_host_compatible(host)) return VISE_ERR_ABI_MISMATCH;
    if (!info || !host->register_tick || !host->unregister_tick || !host->invoke_native || !host->subscribe_event || !host->unsubscribe_event) return VISE_ERR_INVALID_ARG;
    api = host;
    vise_status_t status = host->register_tick(host->ctx, on_tick, NULL, &tick_handle);
    if (status != VISE_OK) return status;
    status = host->subscribe_event(host->ctx, view("phone_kit.to_host"), on_phone_event, NULL, &event_handle);
    if (status != VISE_OK) { host->unregister_tick(host->ctx, tick_handle); return status; }
    *info = (vise_plugin_info_v1){sizeof(*info), VISE_ABI_MAJOR, VISE_ABI_MINOR,
        view("Yandex Music phone tune"), view("0.2.2-test"), view("decadencefromheaven")};
    return VISE_OK;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1 *host) {
    capture_input(0);
    if (vise_handle_valid(event_handle)) host->unsubscribe_event(host->ctx, event_handle);
    if (vise_handle_valid(tick_handle)) host->unregister_tick(host->ctx, tick_handle);
}
