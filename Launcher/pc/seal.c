// SPDX-License-Identifier: GPL-2.0-or-later
#include "seal.h"
#include <string.h>

// The parts of Mbed TLS that this needs, and no others. They are set here, so there is no file with them to include.
#define MBEDTLS_CONFIG_FILE <stdint.h>
#define MBEDTLS_CHACHA20_C
#define MBEDTLS_POLY1305_C
#define MBEDTLS_CHACHAPOLY_C
#define MBEDTLS_SHA256_C
#define MBEDTLS_MD_C
#define MBEDTLS_HKDF_C
#include "../../Externals/mbedtls/library/platform_util.c"
#include "../../Externals/mbedtls/library/chacha20.c"
#include "../../Externals/mbedtls/library/poly1305.c"
#include "../../Externals/mbedtls/library/chachapoly.c"
#include "../../Externals/mbedtls/library/sha256.c"
#include "../../Externals/mbedtls/library/md.c"
#include "../../Externals/mbedtls/library/hkdf.c"

int seal_keys(Seal *s, unsigned seat, const uint8_t halves[2][KEY_SIZE], const char *link) {
    uint8_t keys[2][KEY_SIZE]; // For what the host sends, and for what the guest sends.
    if (mbedtls_hkdf(mbedtls_md_info_from_type(MBEDTLS_MD_SHA256), NULL, 0, (const uint8_t *)halves, 2 * KEY_SIZE,
                     (const uint8_t *)link, strlen(link), (uint8_t *)keys, sizeof(keys)))
        return 0;
    memset(s, 0, sizeof(*s));
    memcpy(s->ours, keys[seat], KEY_SIZE);
    memcpy(s->theirs, keys[1 - seat], KEY_SIZE);
    return 1;
}

// A sealed packet is its number, the packet encrypted, and the tag. The number is the nonce too: the cipher must never
// get the same one twice with one key.
enum { NUMBER = 8, TAG = SEAL_SIZE - NUMBER, NONCE = 12 };

unsigned seal(Seal *s, const void *packet, unsigned size, uint8_t *sealed) {
    uint8_t nonce[NONCE] = {0};
    ++s->sent;
    memcpy(nonce + NONCE - NUMBER, &s->sent, NUMBER);
    memcpy(sealed, &s->sent, NUMBER);
    mbedtls_chachapoly_context cipher;
    mbedtls_chachapoly_init(&cipher);
    int failed = mbedtls_chachapoly_setkey(&cipher, s->ours) ||
                 mbedtls_chachapoly_encrypt_and_tag(&cipher, size, nonce, NULL, 0, packet, sealed + NUMBER,
                                                    sealed + NUMBER + size);
    mbedtls_chachapoly_free(&cipher);
    return failed ? 0 : size + SEAL_SIZE;
}

unsigned unseal(Seal *s, const uint8_t *sealed, unsigned size, void *packet) {
    if (size <= SEAL_SIZE)
        return 0;
    size -= SEAL_SIZE;
    uint8_t nonce[NONCE] = {0};
    uint64_t number;
    memcpy(&number, sealed, NUMBER);
    memcpy(nonce + NONCE - NUMBER, sealed, NUMBER);
    uint64_t *taken = &s->taken[number % SEAL_WINDOW];
    if (number + SEAL_WINDOW <= s->newest || *taken == number)
        return 0;
    mbedtls_chachapoly_context cipher;
    mbedtls_chachapoly_init(&cipher);
    int failed = mbedtls_chachapoly_setkey(&cipher, s->theirs) ||
                 mbedtls_chachapoly_auth_decrypt(&cipher, size, nonce, NULL, 0, sealed + NUMBER + size,
                                                 sealed + NUMBER, packet);
    mbedtls_chachapoly_free(&cipher);
    if (failed)
        return 0;
    // Only now, or anyone could use up the numbers of packets that are still to come.
    *taken = number;
    if (number > s->newest)
        s->newest = number;
    return size;
}
