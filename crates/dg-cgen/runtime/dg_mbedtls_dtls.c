#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "mbedtls/ecp.h"
#include "mbedtls/entropy.h"
#include "mbedtls/error.h"
#include "mbedtls/pk.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/psa_util.h"
#include "mbedtls/sha256.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

#define DGD_MTU 1200
#define DGD_MAX_WAITING ((size_t)1 << 20)

typedef struct {
    mbedtls_ssl_context ssl;
    mbedtls_ssl_config conf;
    mbedtls_x509_crt cert;
    mbedtls_pk_context key;
    unsigned char mine[32], peer[32], media_keys[60];
    const unsigned char* in;
    size_t in_len;
    unsigned char* out;
    size_t out_len, out_cap, out_at;
    int64_t now, soon, late;
    int started, done, failed, closed, has_media_keys;
} dgd_conn;

#ifdef _WIN32
unsigned char __stdcall SystemFunction036(void* into, unsigned long n);
int mbedtls_hardware_poll(void* data, unsigned char* out, size_t len, size_t* got) {
    (void)data;
    *got = 0;
    if (len > ULONG_MAX || !SystemFunction036(out, (unsigned long)len)) return MBEDTLS_ERR_ENTROPY_SOURCE_FAILED;
    *got = len;
    return 0;
}
#endif

static int dgd_ready(void) {
    static int state;
    if (!state) state = psa_crypto_init() == PSA_SUCCESS ? 1 : -1;
    return state > 0;
}

static int dgd_send(void* ctx, const unsigned char* p, size_t n) {
    dgd_conn* c = (dgd_conn*)ctx;
    if (n > 65535) return MBEDTLS_ERR_SSL_BAD_INPUT_DATA;
    if (c->out_at > 0 && c->out_at == c->out_len) c->out_at = c->out_len = 0;
    if (c->out_len - c->out_at > DGD_MAX_WAITING) return MBEDTLS_ERR_SSL_WANT_WRITE;
    size_t need = c->out_len + n + 2;
    if (need > c->out_cap) {
        size_t cap = need * 2;
        unsigned char* more = (unsigned char*)realloc(c->out, cap);
        if (!more) return MBEDTLS_ERR_SSL_ALLOC_FAILED;
        c->out = more;
        c->out_cap = cap;
    }
    c->out[c->out_len] = (unsigned char)(n >> 8);
    c->out[c->out_len + 1] = (unsigned char)n;
    memcpy(c->out + c->out_len + 2, p, n);
    c->out_len = need;
    return (int)n;
}

static int dgd_recv(void* ctx, unsigned char* p, size_t n) {
    dgd_conn* c = (dgd_conn*)ctx;
    if (!c->in) return MBEDTLS_ERR_SSL_WANT_READ;
    size_t k = c->in_len < n ? c->in_len : n;
    memcpy(p, c->in, k);
    c->in = NULL;
    return (int)k;
}

static void dgd_set_timer(void* ctx, uint32_t soon, uint32_t late) {
    dgd_conn* c = (dgd_conn*)ctx;
    c->soon = late ? c->now + soon : 0;
    c->late = late ? c->now + late : 0;
}

static int dgd_get_timer(void* ctx) {
    dgd_conn* c = (dgd_conn*)ctx;
    return c->late == 0 ? -1 : c->now >= c->late ? 2 : c->now >= c->soon ? 1 : 0;
}

static int dgd_verify(void* ctx, mbedtls_x509_crt* crt, int depth, uint32_t* flags) {
    dgd_conn* c = (dgd_conn*)ctx;
    unsigned char got[32];
    if (depth > 0) { *flags = 0; return 0; }
    if (mbedtls_sha256(crt->raw.p, crt->raw.len, got, 0) != 0) return MBEDTLS_ERR_X509_FATAL_ERROR;
    *flags = memcmp(got, c->peer, 32) == 0 ? 0 : MBEDTLS_X509_BADCERT_OTHER;
    return 0;
}

static void dgd_keep_media_keys(void* ctx, mbedtls_ssl_key_export_type type, const unsigned char* secret, size_t n,
                                const unsigned char client[32], const unsigned char server[32], mbedtls_tls_prf_types prf) {
    dgd_conn* c = (dgd_conn*)ctx;
    unsigned char both[64];
    if (type != MBEDTLS_SSL_KEY_EXPORT_TLS12_MASTER_SECRET) return;
    memcpy(both, client, 32);
    memcpy(both + 32, server, 32);
    c->has_media_keys = mbedtls_ssl_tls_prf(prf, secret, n, "EXTRACTOR-dtls_srtp", both, sizeof both, c->media_keys, sizeof c->media_keys) == 0;
}

static int dgd_make_cert(dgd_conn* c) {
    unsigned char der[1024], serial[16];
    mbedtls_x509write_cert w;
    mbedtls_x509write_crt_init(&w);
    int rc = mbedtls_pk_setup(&c->key, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY));
    if (rc == 0) rc = mbedtls_ecp_gen_key(MBEDTLS_ECP_DP_SECP256R1, mbedtls_pk_ec(c->key), mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE);
    if (rc == 0) rc = mbedtls_psa_get_random(MBEDTLS_PSA_RANDOM_STATE, serial, sizeof serial);
    if (rc == 0) serial[0] = (unsigned char)((serial[0] & 0x7f) | 0x40);
    mbedtls_x509write_crt_set_version(&w, MBEDTLS_X509_CRT_VERSION_3);
    mbedtls_x509write_crt_set_md_alg(&w, MBEDTLS_MD_SHA256);
    mbedtls_x509write_crt_set_subject_key(&w, &c->key);
    mbedtls_x509write_crt_set_issuer_key(&w, &c->key);
    if (rc == 0) rc = mbedtls_x509write_crt_set_serial_raw(&w, serial, sizeof serial);
    if (rc == 0) rc = mbedtls_x509write_crt_set_subject_name(&w, "CN=WebRTC");
    if (rc == 0) rc = mbedtls_x509write_crt_set_issuer_name(&w, "CN=WebRTC");
    if (rc == 0) rc = mbedtls_x509write_crt_set_validity(&w, "20200101000000", "20491231235959");
    int n = rc == 0 ? mbedtls_x509write_crt_der(&w, der, sizeof der, mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE) : -1;
    mbedtls_x509write_crt_free(&w);
    if (n <= 0 || mbedtls_x509_crt_parse_der(&c->cert, der + sizeof der - n, (size_t)n) != 0) return 0;
    return mbedtls_sha256(c->cert.raw.p, c->cert.raw.len, c->mine, 0) == 0;
}

void dgd_free(void* s) {
    dgd_conn* c = (dgd_conn*)s;
    mbedtls_ssl_free(&c->ssl);
    mbedtls_ssl_config_free(&c->conf);
    mbedtls_x509_crt_free(&c->cert);
    mbedtls_pk_free(&c->key);
    free(c->out);
    mbedtls_platform_zeroize(c->media_keys, sizeof c->media_keys);
    free(c);
}

void* dgd_new(void) {
    if (!dgd_ready()) return NULL;
    dgd_conn* c = (dgd_conn*)calloc(1, sizeof *c);
    if (!c) return NULL;
    mbedtls_ssl_init(&c->ssl);
    mbedtls_ssl_config_init(&c->conf);
    mbedtls_x509_crt_init(&c->cert);
    mbedtls_pk_init(&c->key);
    if (dgd_make_cert(c)) return c;
    dgd_free(c);
    return NULL;
}

const unsigned char* dgd_fingerprint(void* s) { return ((dgd_conn*)s)->mine; }

int dgd_start(void* s, int client, int media, const unsigned char* peer) {
    static const mbedtls_ssl_srtp_profile profiles[] = {MBEDTLS_TLS_SRTP_AES128_CM_HMAC_SHA1_80, MBEDTLS_TLS_SRTP_UNSET};
    dgd_conn* c = (dgd_conn*)s;
    if (c->started) return 0;
    c->started = 1;
    memcpy(c->peer, peer, 32);
    mbedtls_ssl_config* f = &c->conf;
    if (mbedtls_ssl_config_defaults(f, client ? MBEDTLS_SSL_IS_CLIENT : MBEDTLS_SSL_IS_SERVER, MBEDTLS_SSL_TRANSPORT_DATAGRAM, MBEDTLS_SSL_PRESET_DEFAULT) != 0) return 0;
    mbedtls_ssl_conf_min_tls_version(f, MBEDTLS_SSL_VERSION_TLS1_2);
    mbedtls_ssl_conf_max_tls_version(f, MBEDTLS_SSL_VERSION_TLS1_2);
    mbedtls_ssl_conf_rng(f, mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE);
    mbedtls_ssl_conf_authmode(f, MBEDTLS_SSL_VERIFY_REQUIRED);
    mbedtls_ssl_conf_ca_chain(f, &c->cert, NULL);
    mbedtls_ssl_conf_cert_req_ca_list(f, MBEDTLS_SSL_CERT_REQ_CA_LIST_DISABLED);
    mbedtls_ssl_conf_verify(f, dgd_verify, c);
    if (media && mbedtls_ssl_conf_dtls_srtp_protection_profiles(f, profiles) != 0) return 0;
    if (mbedtls_ssl_conf_own_cert(f, &c->cert, &c->key) != 0 || mbedtls_ssl_setup(&c->ssl, f) != 0) return 0;
    if (client && mbedtls_ssl_set_hostname(&c->ssl, NULL) != 0) return 0;
    if (media) mbedtls_ssl_set_export_keys_cb(&c->ssl, dgd_keep_media_keys, c);
    mbedtls_ssl_set_mtu(&c->ssl, DGD_MTU);
    mbedtls_ssl_set_bio(&c->ssl, c, dgd_send, dgd_recv, NULL);
    mbedtls_ssl_set_timer_cb(&c->ssl, c, dgd_set_timer, dgd_get_timer);
    return 1;
}

static int dgd_status(dgd_conn* c, int rc) {
    if (rc == MBEDTLS_ERR_SSL_WANT_READ || rc == MBEDTLS_ERR_SSL_WANT_WRITE || rc == MBEDTLS_ERR_SSL_TIMEOUT) return 10;
    if (rc == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) { c->closed = 1; return 1; }
    c->failed = rc;
    return 6;
}

int dgd_handshake(void* s, const unsigned char* in, size_t n, int64_t now) {
    dgd_conn* c = (dgd_conn*)s;
    if (!c->started || c->failed) return 6;
    if (c->done) return 0;
    c->now = now;
    c->in = n ? in : NULL;
    c->in_len = n;
    int rc = mbedtls_ssl_handshake(&c->ssl);
    c->in = NULL;
    if (rc != 0) return dgd_status(c, rc);
    c->done = 1;
    return 0;
}

int dgd_media_keys(void* s, unsigned char out[60]) {
    dgd_conn* c = (dgd_conn*)s;
    mbedtls_dtls_srtp_info info;
    if (!c->done || c->failed || !c->has_media_keys) return 0;
    mbedtls_ssl_get_dtls_srtp_negotiation_result(&c->ssl, &info);
    if (info.MBEDTLS_PRIVATE(chosen_dtls_srtp_profile) != MBEDTLS_TLS_SRTP_AES128_CM_HMAC_SHA1_80) return 0;
    memcpy(out, c->media_keys, sizeof c->media_keys);
    return 1;
}

int dgd_read(void* s, const unsigned char* in, size_t n, int64_t now, unsigned char* p, size_t cap, size_t* got) {
    dgd_conn* c = (dgd_conn*)s;
    *got = 0;
    if (!c->done || c->failed) return 6;
    if (c->closed) return 1;
    c->now = now;
    c->in = n ? in : NULL;
    c->in_len = n;
    int rc = mbedtls_ssl_read(&c->ssl, p, cap);
    c->in = NULL;
    if (rc < 0) return dgd_status(c, rc);
    *got = (size_t)rc;
    return 0;
}

int dgd_more(void* s) {
    dgd_conn* c = (dgd_conn*)s;
    return c->done && !c->failed && mbedtls_ssl_check_pending(&c->ssl) != 0;
}

int dgd_write(void* s, const unsigned char* p, size_t n, int64_t now) {
    dgd_conn* c = (dgd_conn*)s;
    if (!c->done || c->failed) return 6;
    if (c->closed) return 1;
    int most = mbedtls_ssl_get_max_out_record_payload(&c->ssl);
    if (n == 0 || most < 0 || n > (size_t)most) return 4;
    if (c->out_len - c->out_at > DGD_MAX_WAITING) return 10;
    c->now = now;
    int rc = mbedtls_ssl_write(&c->ssl, p, n);
    return rc == (int)n ? 0 : rc >= 0 ? 6 : dgd_status(c, rc);
}

const unsigned char* dgd_take(void* s, size_t* n) {
    dgd_conn* c = (dgd_conn*)s;
    if (c->out_at == c->out_len) return NULL;
    const unsigned char* p = c->out + c->out_at;
    *n = (size_t)p[0] << 8 | p[1];
    c->out_at += *n + 2;
    return p + 2;
}

int64_t dgd_timer(void* s) { return ((dgd_conn*)s)->late; }

void dgd_bye(void* s) {
    dgd_conn* c = (dgd_conn*)s;
    if (c->done && !c->failed && !c->closed) mbedtls_ssl_close_notify(&c->ssl);
    c->closed = 1;
}

void dgd_error(void* s, char* b, size_t cap) {
    dgd_conn* c = (dgd_conn*)s;
    if (c->failed == MBEDTLS_ERR_X509_CERT_VERIFY_FAILED) { snprintf(b, cap, "chứng chỉ của bên kia không khớp fingerprint"); return; }
    if (!c->failed) { snprintf(b, cap, "kết nối chưa bắt đầu hoặc chưa bắt tay xong"); return; }
    char d[160];
    mbedtls_strerror(c->failed, d, sizeof d);
    snprintf(b, cap, "%s (-0x%04X)", d, (unsigned)-c->failed);
}
