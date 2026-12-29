#!/usr/bin/env python3
import re
import sys
from pathlib import Path

RUNTIME = Path(__file__).resolve().parent.parent / "crates/dg-cgen/runtime/dg_rt.h"
OWNED = re.compile(r"\b(_Thread_local|__thread|DG_EXEC_OWN)\b")
GUARDED_BY_MAIN = "chỉ hàm đã qua dg_main_only đọc và ghi"
SHARED = {
    "atomic": "dg_live_allocs dg_hash_k0 dg_hash_k1 dg_hash_ready dg_exec_last dg_stop_hit dg_stop_on dg_int_on dg_int_hit "
              "dg_groups dg_group_die panicking once seq dg_term dg_park_last dg_net_owners",
    "dg_rmx": "dg_rmx dg_job_cv dg_job_end dg_main_in dg_job_head dg_job_tail dg_jobs_busy dg_jobs_queued dg_job_threads dg_seat_last "
              "dg_job_idle dg_job_limit dg_execs dg_execs_stuck",
    "mutex riêng": "dg_rc_waits_m dg_rc_waits dg_sqlite_m dg_sqlite_slots dg_sqlite_n dg_dns_mx dg_dns_head dg_dns_tail "
                   "dg_dns_threads dg_py_mx dg_pya dg_py_entry tried loaded "
                   "dg_tls_mx dg_tls_loaded dg_tlsa",
    "ghi một lần trước khi thread khác đọc": "dg_afd_ioctl dg_nt_set_file dg_group_old dg_group_once "
                                             "dg_group_quiet dg_exit_hook ksp",
    GUARDED_BY_MAIN: "dg_stop_ws dg_nstop dg_capstop dg_int_key on hooked",
    "chỉ bản kiểm thử": "dg_alloc_left",
}


def declared(line):
    m = re.match(r"\s*static\s+(.*)", re.sub(r"/\*.*?\*/|//.*", "", line))
    if not m or OWNED.search(line):
        return []
    head = re.sub(r"\[.*?\]", "", re.split(r"[;={]", m.group(1), maxsplit=1)[0])
    pointer = re.match(r"[^()]*\(\s*(?:WINAPI\s*)?\*\s*(const\s+)?(\w+)", head)
    if pointer:
        return [] if pointer.group(1) else [pointer.group(2)]
    if "(" in head or not re.search(r"[;=]", m.group(1)):
        return []
    if re.search(r"\bconst\b", head.rsplit("*", 1)[-1]):
        return []
    return [re.findall(r"\w+", part)[-1] for part in head.split(",")]


def unexplained(source):
    known = {name for names in SHARED.values() for name in names.split()}
    found = [(n, name) for n, line in enumerate(source.splitlines(), 1) for name in declared(line)]
    return [(n, name) for n, name in found if name not in known], known - {name for _, name in found}


def self_test():
    cases = {
        "static int64_t dg_a, *dg_b;": ["dg_a", "dg_b"],
        "    static bool on;": ["on"],
        "static dg_x* dg_tab[N];": ["dg_tab"],
        "static uint64_t* dg_pages[(A + 1) / B];": ["dg_pages"],
        "static const char* dg_text;": ["dg_text"],
        "static void (*dg_hook)(void);": ["dg_hook"],
        "static const uint8_t dg_k[4] = { 1 };": [],
        "static const char* const dg_names[] = { 0 };": [],
        "static _Thread_local int dg_t;": [],
        "static DG_EXEC_OWN int dg_t;": [],
        "static int dg_f(int a) { return a; }": [],
        "static inline void dg_f(void);": [],
    }
    return [line for line, names in cases.items() if declared(line) != names]


def unready_glue(folder):
    return [f.name for f in sorted(folder.glob("dg_mbedtls*.c"))
            if f.name != "dg_mbedtls_ready.c" and "psa_crypto_init" in f.read_text(encoding="utf-8")]


def main():
    wrong = self_test()
    unready = unready_glue(RUNTIME.parent)
    new, gone = unexplained(RUNTIME.read_text(encoding="utf-8"))
    for line in wrong:
        print(f"FAIL self test: {line}")
    for n, name in new:
        print(f"{RUNTIME.name}:{n}: `{name}` là biến toàn cục ghi được mà chưa khai vì sao nhiều thread dùng được: đánh dấu "
              f"DG_EXEC_OWN hoặc _Thread_local, hoặc thêm vào SHARED kèm khóa bảo vệ nó")
    for name in sorted(gone):
        print(f"SHARED còn khai `{name}` nhưng runtime không còn biến này")
    for name in unready:
        print(f"{name}: gọi `dgm_ready` thay cho `psa_crypto_init`, vì các bảng dùng chung của mbedTLS phải được lập đúng một lần trước")
    return 1 if wrong or new or gone or unready else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main())
