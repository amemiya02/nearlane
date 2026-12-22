#ifndef NEARLANE_FFI_H
#define NEARLANE_FFI_H

/// Starts the engine of this process, unless it is running. `config` is JSON:
/// {"data_dir", "receive_dir", "device_name"}. Returns {"ok": null} or {"error": {"code", "detail"}}.
char *nearlane_start(const char *config);

/// Handles one request and returns the reply, both JSON. Blocks, for up to half a minute with "wait".
char *nearlane_call(const char *request);

/// Stops the engine and returns once everything is stored.
void nearlane_stop(void);

/// Frees what the functions above return.
void nearlane_free_string(char *string);

#endif
