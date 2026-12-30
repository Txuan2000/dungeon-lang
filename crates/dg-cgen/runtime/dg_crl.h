#if defined(_WIN32) || defined(MBEDTLS_USER_CONFIG_FILE)
typedef struct { const unsigned char *at, *end; } dg_der;
static int dg_der_next(dg_der* in, dg_der* body) {
    const unsigned char* p = in->at;
    if (in->end - p < 2) return -1;
    int tag = *p++;
    unsigned long long size = *p++;
    if (size >= 128) {
        int digits = (int)size - 128;
        if (digits < 1 || digits > 4 || digits > in->end - p) return -1;
        for (size = 0; digits > 0; digits--) size = size << 8 | *p++;
    }
    if (size > (unsigned long long)(in->end - p)) return -1;
    body->at = p;
    body->end = in->at = p + size;
    return tag;
}
static int dg_der_same(dg_der a, dg_der b) {
    if (a.end - a.at != b.end - b.at) return 0;
    while (a.at < a.end) if (*a.at++ != *b.at++) return 0;
    return 1;
}
enum { DG_CERT_EXTENSIONS = 0xA3, DG_CRL_EXTENSIONS = 0xA0, DG_BASIC_CONSTRAINTS = 19, DG_ISSUING_POINT = 28, DG_CRL_POINTS = 31 };
static int dg_der_extension(dg_der from, int where, int which, dg_der* value, const unsigned char** critical) {
    dg_der whole, tbs, field, list, one, part;
    if (dg_der_next(&from, &whole) != 0x30 || dg_der_next(&whole, &tbs) != 0x30) return 0;
    for (int tag; (tag = dg_der_next(&tbs, &field)) >= 0;) {
        if (tag != where) continue;
        if (dg_der_next(&field, &list) != 0x30) return 0;
        while (dg_der_next(&list, &one) == 0x30) {
            if (dg_der_next(&one, &part) != 0x06) return 0;
            if (part.end - part.at != 3 || part.at[0] != 0x55 || part.at[1] != 0x1D || part.at[2] != which) continue;
            tag = dg_der_next(&one, &part);
            if (tag == 0x01) {
                if (critical && part.end - part.at == 1) *critical = part.at;
                tag = dg_der_next(&one, &part);
            }
            *value = part;
            return tag == 0x04;
        }
        return 0;
    }
    return 0;
}
static int dg_der_is_ca(dg_der cert) {
    dg_der value, fields, ca;
    return dg_der_extension(cert, DG_CERT_EXTENSIONS, DG_BASIC_CONSTRAINTS, &value, 0) && dg_der_next(&value, &fields) == 0x30 &&
        dg_der_next(&fields, &ca) == 0x01 && ca.end - ca.at == 1 && *ca.at != 0;
}
static int dg_der_share_name(dg_der a, dg_der b) {
    dg_der x, y;
    for (int tag; (tag = dg_der_next(&a, &x)) >= 0;)
        for (dg_der rest = b; rest.at < rest.end;) {
            int other = dg_der_next(&rest, &y);
            if (other < 0) break;
            if (other == tag && dg_der_same(x, y)) return 1;
        }
    return 0;
}
static int dg_der_names_point(dg_der cert, dg_der names) {
    dg_der value, points, point, place, full;
    if (!dg_der_extension(cert, DG_CERT_EXTENSIONS, DG_CRL_POINTS, &value, 0) || dg_der_next(&value, &points) != 0x30) return 0;
    while (dg_der_next(&points, &point) == 0x30)
        if (dg_der_next(&point, &place) == 0xA0 && point.at == point.end && dg_der_next(&place, &full) == 0xA0 && dg_der_share_name(names, full)) return 1;
    return 0;
}
static int dg_crl_covers(const unsigned char* cert_der, unsigned long long cert_len, const unsigned char* crl_der, unsigned long long crl_len) {
    dg_der cert = { cert_der, cert_der + cert_len }, crl = { crl_der, crl_der + crl_len }, value, limits, limit, names;
    if (!dg_der_extension(crl, DG_CRL_EXTENSIONS, DG_ISSUING_POINT, &value, 0)) return 1;
    if (dg_der_next(&value, &limits) != 0x30) return 0;
    while (limits.at < limits.end) {
        int tag = dg_der_next(&limits, &limit);
        int set = tag >= 0x80 && limit.end - limit.at == 1 && *limit.at != 0;
        if (tag == 0xA0) {
            if (dg_der_next(&limit, &names) != 0xA0 || !dg_der_names_point(cert, names)) return 0;
        } else if (tag == 0x81) {
            if (set && dg_der_is_ca(cert)) return 0;
        } else if (tag == 0x82) {
            if (set && !dg_der_is_ca(cert)) return 0;
        } else if ((tag != 0x84 && tag != 0x85) || set) return 0;
    }
    return 1;
}
#endif
