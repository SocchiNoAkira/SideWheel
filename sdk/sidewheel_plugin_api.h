/* SideWheel native plugin ABI, apiVersion = 1 (C / Rust cdylib). */

#ifndef SIDEWHEEL_PLUGIN_API_H
#define SIDEWHEEL_PLUGIN_API_H

#include <stddef.h>
#include <stdint.h>

#define SIDEWHEEL_PLUGIN_API_VERSION 1

typedef struct SwHostApi {
    uint32_t struct_size;   /* sizeof(SwHostApi) */
    uint32_t api_version;   /* SIDEWHEEL_PLUGIN_API_VERSION */
    int32_t (*set_clipboard_text)(const uint16_t *utf16_null_terminated);
    void (*log)(int32_t level, const uint16_t *utf16_null_terminated);
} SwHostApi;

/* Return the ABI version implemented by this plugin. */
uint32_t sw_plugin_api_version(void);

/* Execute one action declared in plugin.json.
 * action_id / params_json / error_buf are UTF-16 null-terminated strings.
 * Return 1 on success, 0 on failure (fill error_buf on failure).
 * Called on a worker thread; keep executions short and stateless where possible.
 * The host loads the DLL on demand and unloads it after the call.
 */
int32_t sw_plugin_execute(
    const uint16_t *action_id,
    const uint16_t *params_json,
    const SwHostApi *host,
    uint16_t *error_buf,
    size_t error_buf_len);

#endif /* SIDEWHEEL_PLUGIN_API_H */
