#define MBEDTLS_USER_CONFIG_FILE
#include "proof.h"

static dg_der any_bytes(int64_t max) {
    int64_t n = any_i64();
    ASSUME(n >= 0 && n <= max);
    unsigned char* p = (unsigned char*)dg_alloc((size_t)n + 1);
    return (dg_der){ p + 1, p + 1 + n };
}

#define LAST_BYTES(name, most) \
    unsigned char name##_room[most]; \
    int64_t name##_size = any_i64(); \
    ASSUME(name##_size >= 0 && name##_size <= most); \
    dg_der name = { name##_room + most - name##_size, name##_room + most }

static void forget(dg_der all) { dg_free((void*)(all.at - 1)); }

void proof_crl_item_stays_inside_u5(void) {
    dg_der all = any_bytes(INT64_C(1) << 40), in = all, body;
    int tag = dg_der_next(&in, &body);
    if (tag < 0) {
        PROVE(in.at == all.at && in.end == all.end, "a broken item moves nothing");
    } else {
        PROVE(tag <= 255 && in.end == all.end && body.end == in.at, "the next item starts where this one ends");
        PROVE(body.at - all.at >= 2 && body.end - body.at >= 0 && all.end - body.end >= 0, "the content is inside");
    }
    forget(all);
}

void proof_crl_same_u9(void) {
    dg_der a = any_bytes(8), b = any_bytes(8);
    bool same = dg_der_same(a, b);
    int64_t i = any_i64();
    ASSUME(i >= 0 && i < a.end - a.at);
    PROVE(!same || (a.end - a.at == b.end - b.at && a.at[i] == b.at[i]), "equal means every byte is equal");
    forget(a); forget(b);
}

void proof_crl_extension_u5(void) {
    LAST_BYTES(all, 20);
    ASSUME(all_size >= 6);
    int where = any_bool() ? DG_CERT_EXTENSIONS : DG_CRL_EXTENSIONS;
    ASSUME(all.at[0] == 0x30 && all.at[2] == 0x30 && all.at[4] == where);
    ASSUME(all.at[1] < 128 && all.at[3] < 128 && all.at[5] < 128);
    dg_der value;
    const unsigned char* critical = NULL;
    if (dg_der_extension(all, where, DG_ISSUING_POINT, &value, &critical)) {
        PROVE(value.at - all.at > 0 && all.end - value.end >= 0 && value.end - value.at >= 0, "the value is inside");
        PROVE(!critical || (critical - all.at > 0 && value.at - critical > 0), "the flag comes before the value");
    }
}

void proof_crl_share_name_u7(void) {
    LAST_BYTES(a, 6);
    LAST_BYTES(b, 6);
    (void)dg_der_share_name(a, b);
}
