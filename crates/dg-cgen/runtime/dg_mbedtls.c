#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include "mbedtls/error.h"
#include "mbedtls/pk.h"
#include "mbedtls/psa_util.h"
#include "mbedtls/ssl.h"
#include "mbedtls/x509_crl.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"
#include "mbedtls/pem.h"
#include "dg_crl.h"

typedef struct { mbedtls_ssl_config conf, web; mbedtls_x509_crt cert, clients; mbedtls_x509_crl crls; mbedtls_pk_context key; } dgm_identity;
typedef struct { mbedtls_ssl_context ssl; mbedtls_ssl_config conf; mbedtls_x509_crt ca; mbedtls_x509_crl crls; int fd, failed; } dgm_conn;

static mbedtls_x509_crt dgm_roots;
static int dgm_has_roots;
static pthread_mutex_t dgm_roots_mx = PTHREAD_MUTEX_INITIALIZER;

int dgm_ready(void);

static char* dgm_text(const char* p, size_t n) {
    char* s = n < INT_MAX ? (char*)malloc(n + 1) : NULL;
    if (s) { memcpy(s, p, n); s[n] = 0; }
    return s;
}

static int dgm_parse(mbedtls_x509_crt* into, const char* pem, size_t n) {
    char* s = dgm_text(pem, n);
    if (!s) return 0;
    int rc = mbedtls_x509_crt_parse(into, (const unsigned char*)s, n + 1);
    free(s);
    return rc >= 0 && into->raw.p != NULL ? rc + 1 : 0;
}

static int dgm_find_roots(void) {
    if (dgm_has_roots) return 1;
    const char* chosen = getenv("SSL_CERT_FILE");
    const char* const known[] = { "/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem", "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem", "/etc/ssl/cert.pem", NULL };
    const char* const one[] = { chosen, NULL };
    mbedtls_x509_crt_init(&dgm_roots);
    for (const char* const* path = chosen && *chosen ? one : known; *path; path++) {
        FILE* f = fopen(*path, "rb");
        if (!f) continue;
        char* text = NULL;
        size_t len = 0, cap = 0, got = 1;
        while (got > 0 && len < ((size_t)64 << 20)) {
            if (cap - len < 65536) {
                char* more = (char*)realloc(text, cap = cap * 2 + 65536);
                if (!more) break;
                text = more;
            }
            got = fread(text + len, 1, 65536, f);
            len += got;
        }
        int clean = got == 0 && !ferror(f);
        fclose(f);
        dgm_has_roots = clean && dgm_parse(&dgm_roots, text, len) > 0;
        free(text);
        if (dgm_has_roots) return 1;
    }
    mbedtls_x509_crt_free(&dgm_roots);
    return 0;
}

static int dgm_load_roots(void) {
    pthread_mutex_lock(&dgm_roots_mx);
    int found = dgm_find_roots();
    pthread_mutex_unlock(&dgm_roots_mx);
    return found;
}

static int dgm_send(void* ctx, const unsigned char* p, size_t n) {
    for (;;) {
        ssize_t w = send(((dgm_conn*)ctx)->fd, p, n > INT_MAX ? INT_MAX : n, MSG_NOSIGNAL);
        if (w >= 0) return (int)w;
        if (errno == EINTR) continue;
        return errno == EAGAIN || errno == EWOULDBLOCK ? MBEDTLS_ERR_SSL_WANT_WRITE : MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    }
}

static int dgm_recv(void* ctx, unsigned char* p, size_t n) {
    for (;;) {
        ssize_t r = recv(((dgm_conn*)ctx)->fd, p, n > INT_MAX ? INT_MAX : n, 0);
        if (r >= 0) return (int)r;
        if (errno == EINTR) continue;
        return errno == EAGAIN || errno == EWOULDBLOCK ? MBEDTLS_ERR_SSL_WANT_READ : MBEDTLS_ERR_SSL_CONN_EOF;
    }
}

static int dgm_defaults(mbedtls_ssl_config* conf, int endpoint) {
    if (mbedtls_ssl_config_defaults(conf, endpoint, MBEDTLS_SSL_TRANSPORT_STREAM, MBEDTLS_SSL_PRESET_DEFAULT) != 0) return 0;
    mbedtls_ssl_conf_min_tls_version(conf, MBEDTLS_SSL_VERSION_TLS1_2);
    mbedtls_ssl_conf_rng(conf, mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE);
    return 1;
}

static int dgm_status(dgm_conn* c, int rc) {
    if (rc == MBEDTLS_ERR_SSL_WANT_READ) return -10;
    if (rc == MBEDTLS_ERR_SSL_WANT_WRITE) return -11;
    if (rc == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) return -13;
    if (rc == MBEDTLS_ERR_SSL_CONN_EOF || rc == 0) return -3;
    c->failed = rc;
    return -6;
}

void dgm_free(void* s) {
    dgm_conn* c = (dgm_conn*)s;
    mbedtls_ssl_free(&c->ssl);
    mbedtls_ssl_config_free(&c->conf);
    mbedtls_x509_crt_free(&c->ca);
    mbedtls_x509_crl_free(&c->crls);
    free(c);
}

static dgm_conn* dgm_new(int fd) {
    dgm_conn* c = (dgm_conn*)calloc(1, sizeof *c);
    if (!c) return NULL;
    c->fd = fd;
    mbedtls_ssl_init(&c->ssl);
    mbedtls_ssl_config_init(&c->conf);
    mbedtls_x509_crt_init(&c->ca);
    mbedtls_x509_crl_init(&c->crls);
    mbedtls_ssl_set_bio(&c->ssl, c, dgm_send, dgm_recv, NULL);
    return c;
}

static const char* dgm_web_names[] = { "h2", "http/1.1", NULL };

int dgm_http2(void* s) {
    const char* name = mbedtls_ssl_get_alpn_protocol(&((dgm_conn*)s)->ssl);
    return name && strcmp(name, "h2") == 0;
}

static int dgm_list(mbedtls_x509_crl* into, unsigned char* der, size_t n) {
    dg_der value;
    const unsigned char* critical = NULL;
    dg_der_extension((dg_der){ der, der + n }, DG_CRL_EXTENSIONS, DG_ISSUING_POINT, &value, &critical);
    size_t at = critical ? (size_t)(critical - der) : 0;
    unsigned char was = der[at];
    if (critical) der[at] = 0;
    if (mbedtls_x509_crl_parse_der(into, der, n) != 0) return 0;
    while (into->next) into = into->next;
    into->raw.p[at] = was;
    return 1;
}

static int dgm_lists(mbedtls_x509_crl* into, const char* pem, size_t n) {
    char* s = dgm_text(pem, n);
    if (!s) return 0;
    size_t at = 0, used = 0, len = 0;
    int ok = 1, count = 0;
    while (ok && at < n) {
        mbedtls_pem_context one;
        mbedtls_pem_init(&one);
        ok = mbedtls_pem_read_buffer(&one, "-----BEGIN X509 CRL-----", "-----END X509 CRL-----", (const unsigned char*)s + at, NULL, 0, &used) == 0;
        if (ok) {
            unsigned char* der = (unsigned char*)mbedtls_pem_get_buffer(&one, &len);
            ok = len > 0 && dgm_list(into, der, len);
        }
        mbedtls_pem_free(&one);
        at += used;
        count++;
    }
    free(s);
    return ok && count > 0;
}

static int dgm_needs_list(void* crls, mbedtls_x509_crt* crt, int depth, uint32_t* flags) {
    if (depth > 0 && crt->issuer_raw.len == crt->subject_raw.len && memcmp(crt->issuer_raw.p, crt->subject_raw.p, crt->issuer_raw.len) == 0) return 0;
    for (const mbedtls_x509_crl* crl = (const mbedtls_x509_crl*)crls; crl; crl = crl->next) {
        if (crl->version != 0 && crl->issuer_raw.len == crt->issuer_raw.len && memcmp(crl->issuer_raw.p, crt->issuer_raw.p, crt->issuer_raw.len) == 0 &&
            dg_crl_covers(crt->raw.p, crt->raw.len, crl->raw.p, crl->raw.len)) return 0;
    }
    *flags |= MBEDTLS_X509_BADCRL_NOT_TRUSTED;
    return 0;
}

void* dgm_client(int fd, const char* host, const char* ca, size_t ca_len, const char* crls, size_t crls_len, void* own, int web, const char** why) {
    *why = "không khởi tạo được bộ mã hóa TLS";
    if (!dgm_ready()) return NULL;
    dgm_conn* c = dgm_new(fd);
    if (!c) return NULL;
    if (ca && dgm_parse(&c->ca, ca, ca_len) != 1) *why = "không đọc được chứng chỉ CA (PEM)";
    else if (!ca && !dgm_load_roots()) *why = "không nạp được kho chứng chỉ gốc của hệ thống";
    else if (crls_len > 0 && !dgm_lists(&c->crls, crls, crls_len)) *why = "không đọc được danh sách thu hồi (PEM, X509 CRL)";
    else if (dgm_defaults(&c->conf, MBEDTLS_SSL_IS_CLIENT)) {
        mbedtls_ssl_conf_authmode(&c->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
        mbedtls_ssl_conf_ca_chain(&c->conf, ca ? &c->ca : &dgm_roots, crls_len > 0 ? &c->crls : NULL);
        if (crls_len > 0) mbedtls_ssl_conf_verify(&c->conf, dgm_needs_list, &c->crls);
        dgm_identity* mine = (dgm_identity*)own;
        if (mine && mbedtls_ssl_conf_own_cert(&c->conf, &mine->cert, &mine->key) != 0) *why = "không dùng được chứng chỉ máy khách";
        else if (web && mbedtls_ssl_conf_alpn_protocols(&c->conf, dgm_web_names) != 0) *why = "không đặt được ALPN";
        else if (mbedtls_ssl_set_hostname(&c->ssl, host) == 0 && mbedtls_ssl_setup(&c->ssl, &c->conf) == 0) return c;
    }
    dgm_free(c);
    return NULL;
}

void dgm_config_free(void* config) {
    dgm_identity* s = (dgm_identity*)config;
    mbedtls_ssl_config_free(&s->web);
    mbedtls_x509_crt_free(&s->cert);
    mbedtls_x509_crt_free(&s->clients);
    mbedtls_x509_crl_free(&s->crls);
    mbedtls_pk_free(&s->key);
    free(s);
}

void* dgm_config(const char* cert, size_t cert_len, const char* key, size_t key_len, const char* clients, size_t clients_len, const char** why) {
    *why = "không khởi tạo được bộ mã hóa TLS";
    if (!dgm_ready()) return NULL;
    dgm_identity* s = (dgm_identity*)calloc(1, sizeof *s);
    if (!s) return NULL;
    mbedtls_ssl_config_init(&s->conf);
    mbedtls_x509_crt_init(&s->cert);
    mbedtls_x509_crt_init(&s->clients);
    mbedtls_x509_crl_init(&s->crls);
    mbedtls_pk_init(&s->key);
    char* pem = dgm_text(key, key_len);
    int certs = dgm_parse(&s->cert, cert, cert_len);
    int keyed = pem && mbedtls_pk_parse_key(&s->key, (const unsigned char*)pem, key_len + 1, NULL, 0, mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE) == 0;
    if (pem) mbedtls_platform_zeroize(pem, key_len);
    free(pem);
    if (certs != 1) *why = "không đọc được chứng chỉ máy chủ (PEM)";
    else if (!keyed) *why = "không đọc được khóa riêng (PEM, không mật khẩu)";
    else if (mbedtls_pk_check_pair(&s->cert.pk, &s->key, mbedtls_psa_get_random, MBEDTLS_PSA_RANDOM_STATE) != 0) *why = "khóa riêng không khớp chứng chỉ";
    else if (clients_len && dgm_parse(&s->clients, clients, clients_len) != 1) *why = "không đọc được chứng chỉ CA của máy khách (PEM)";
    else if (dgm_defaults(&s->conf, MBEDTLS_SSL_IS_SERVER) && mbedtls_ssl_conf_own_cert(&s->conf, &s->cert, &s->key) == 0) {
        if (clients_len) {
            mbedtls_ssl_conf_authmode(&s->conf, MBEDTLS_SSL_VERIFY_REQUIRED);
            mbedtls_ssl_conf_ca_chain(&s->conf, &s->clients, NULL);
        }
        s->web = s->conf;
        if (mbedtls_ssl_conf_alpn_protocols(&s->web, dgm_web_names) == 0) return s;
    }
    mbedtls_ssl_config_free(&s->conf);
    mbedtls_x509_crt_free(&s->cert);
    mbedtls_x509_crt_free(&s->clients);
    mbedtls_pk_free(&s->key);
    free(s);
    return NULL;
}

int dgm_revoke(void* config, const char* crls, size_t len) {
    dgm_identity* s = (dgm_identity*)config;
    mbedtls_x509_crl fresh;
    mbedtls_x509_crl_init(&fresh);
    if (!dgm_lists(&fresh, crls, len)) {
        mbedtls_x509_crl_free(&fresh);
        return 0;
    }
    mbedtls_x509_crl_free(&s->crls);
    s->crls = fresh;
    mbedtls_ssl_config* both[] = { &s->conf, &s->web };
    for (int i = 0; i < 2; i++) {
        mbedtls_ssl_conf_ca_chain(both[i], &s->clients, &s->crls);
        mbedtls_ssl_conf_verify(both[i], dgm_needs_list, &s->crls);
    }
    return 1;
}

void* dgm_server(void* config, int fd, int web) {
    dgm_conn* c = dgm_new(fd);
    dgm_identity* own = (dgm_identity*)config;
    if (c && mbedtls_ssl_setup(&c->ssl, web ? &own->web : &own->conf) == 0) return c;
    if (c) dgm_free(c);
    return NULL;
}

int dgm_handshake(void* s) {
    dgm_conn* c = (dgm_conn*)s;
    if (c->failed) return -6;
    int rc = mbedtls_ssl_handshake(&c->ssl);
    return rc == 0 ? 1 : dgm_status(c, rc);
}

int dgm_read(void* s, void* p, int n) {
    dgm_conn* c = (dgm_conn*)s;
    if (c->failed) return -6;
    int rc;
    do rc = mbedtls_ssl_read(&c->ssl, (unsigned char*)p, (size_t)n); while (rc == MBEDTLS_ERR_SSL_RECEIVED_NEW_SESSION_TICKET);
    return rc > 0 ? rc : dgm_status(c, rc);
}

int dgm_write(void* s, const void* p, int n) {
    dgm_conn* c = (dgm_conn*)s;
    if (c->failed) return -6;
    int rc = mbedtls_ssl_write(&c->ssl, (const unsigned char*)p, (size_t)n);
    return rc > 0 ? rc : dgm_status(c, rc);
}

size_t dgm_peer(void* s, const unsigned char** der) {
    const mbedtls_x509_crt* cert = mbedtls_ssl_get_peer_cert(&((dgm_conn*)s)->ssl);
    *der = cert ? cert->raw.p : NULL;
    return cert ? cert->raw.len : 0;
}

size_t dgm_sent(void* s, size_t which, const unsigned char** der) {
    const mbedtls_x509_crt* cert = mbedtls_ssl_get_peer_cert(&((dgm_conn*)s)->ssl);
    while (cert && which-- > 0) cert = cert->next;
    *der = cert ? cert->raw.p : NULL;
    return cert ? cert->raw.len : 0;
}

void dgm_close_notify(void* s) {
    dgm_conn* c = (dgm_conn*)s;
    if (!c->failed) mbedtls_ssl_close_notify(&c->ssl);
}

void dgm_error(void* s, char* b, size_t cap) {
    dgm_conn* c = (dgm_conn*)s;
    uint32_t v = mbedtls_ssl_get_verify_result(&c->ssl);
    if (v == 0 || v == 0xFFFFFFFFu) {
        char d[160];
        mbedtls_strerror(c->failed, d, sizeof d);
        snprintf(b, cap, "%s (-0x%04X)", d, (unsigned)-c->failed);
        return;
    }
    const char* t = v & MBEDTLS_X509_BADCERT_CN_MISMATCH ? "tên máy chủ không khớp chứng chỉ"
        : v & MBEDTLS_X509_BADCERT_EXPIRED ? "chứng chỉ máy chủ đã hết hạn"
        : v & MBEDTLS_X509_BADCERT_FUTURE ? "chứng chỉ máy chủ chưa tới ngày dùng"
        : v & MBEDTLS_X509_BADCERT_NOT_TRUSTED ? "chứng chỉ máy chủ không được tin cậy: CA lạ"
        : "chứng chỉ máy chủ không hợp lệ";
    snprintf(b, cap, "%s (0x%X)", t, (unsigned)v);
}
