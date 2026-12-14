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

MobileNodeHandle *nearlane_mobile_start_with_dirs(
    const char *data_dir,
    const char *receive_dir,
    const char *device_name,
    bool enable_mdns
);

void nearlane_mobile_stop(MobileNodeHandle *handle);

char *nearlane_mobile_status_json(const MobileNodeHandle *handle);

bool nearlane_mobile_set_visibility(
    const MobileNodeHandle *handle,
    const char *mode
);

bool nearlane_mobile_guest_respond(
    const MobileNodeHandle *handle,
    const char *offer_id,
    bool accept,
    bool block_peer
);

char *nearlane_mobile_pair_open(const MobileNodeHandle *handle);

char *nearlane_mobile_pair_join(
    const MobileNodeHandle *handle,
    const char *qr_uri,
    const char *override_addr
);

char *nearlane_mobile_pair_request(
    const MobileNodeHandle *handle,
    const char *target_addr
);

char *nearlane_mobile_fleet_revoke(
    const MobileNodeHandle *handle,
    const char *spki_hex
);

char *nearlane_mobile_send_files(
    const MobileNodeHandle *handle,
    const char *target_addr,
    const char *fleet_spki_hex,
    const char *paths_json
);

char *nearlane_mobile_send_text(
    const MobileNodeHandle *handle,
    const char *target_addr,
    const char *fleet_spki_hex,
    const char *text,
    bool is_clipboard
);

void nearlane_mobile_dismiss_text(
    const MobileNodeHandle *handle,
    const char *transfer_id_hex
);

void nearlane_mobile_dismiss_transfer(
    const MobileNodeHandle *handle,
    const char *transfer_id_hex
);

void nearlane_mobile_free_string(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* NEARLANE_FFI_H */
