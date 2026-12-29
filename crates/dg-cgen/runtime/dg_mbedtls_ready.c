#include "mbedtls/aes.h"
#include "mbedtls/cipher.h"
#include "mbedtls/ecp.h"
#include "mbedtls/ssl.h"
#include "psa/crypto.h"

int dgm_ready(void);

static void fill_shared_tables(void) {
    static const unsigned char key[16];
    mbedtls_aes_context aes;
    mbedtls_aes_init(&aes);
    mbedtls_aes_setkey_enc(&aes, key, 128);
    mbedtls_aes_free(&aes);
    mbedtls_cipher_list();
    mbedtls_ecp_grp_id_list();
    mbedtls_ssl_list_ciphersuites();
}

#ifdef _WIN32
static int fill_once(void) {
    static int filled;
    if (!filled) fill_shared_tables();
    return filled = 1;
}
#else
#include <pthread.h>
static int fill_once(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    return pthread_once(&once, fill_shared_tables) == 0;
}
#endif

int dgm_ready(void) { return fill_once() && psa_crypto_init() == PSA_SUCCESS; }
