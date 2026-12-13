#ifndef NEARLANE_IPC_H
#define NEARLANE_IPC_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Free any UTF-8 string returned by `nearlane_ipc_*` functions.
 */
void nearlane_ipc_free_string(char *ptr);

/**
 * Return the platform default IPC endpoint path (Unix socket or Windows named pipe).
 * Caller must free with `nearlane_ipc_free_string`.
 */
char *nearlane_ipc_default_endpoint(void);

/**
 * Execute one synchronous RPC against `nearlaned` using the unified binary framed IPC codec.
 *
 * @param endpoint_path  Optional endpoint override; pass NULL or "" for default.
 * @param request_json   UTF-8 JSON representing `IpcRequest` (e.g. `{"method":"Status"}`).
 * @return Newly allocated UTF-8 JSON representing `IpcResponse`. Free with `nearlane_ipc_free_string`.
 */
char *nearlane_ipc_call_json(const char *endpoint_path, const char *request_json);

#ifdef __cplusplus
}
#endif

#endif /* NEARLANE_IPC_H */
