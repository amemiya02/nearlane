#ifndef NEARLANE_FFI_H
#define NEARLANE_FFI_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct MobileNodeHandle MobileNodeHandle;

MobileNodeHandle *nearlane_mobile_start(
    const char *data_dir,
    const char *device_name,
    bool enable_mdns
);

void nearlane_mobile_stop(MobileNodeHandle *handle);

char *nearlane_mobile_status_json(const MobileNodeHandle *handle);

char *nearlane_mobile_pair_open(const MobileNodeHandle *handle);

char *nearlane_mobile_send_files(
    const MobileNodeHandle *handle,
    const char *target_addr,
    const char *fleet_spki_hex,
    const char *paths_json
);

void nearlane_mobile_free_string(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* NEARLANE_FFI_H */
