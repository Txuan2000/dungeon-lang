"use strict";
// Dungeon JS runtime (embedded by dg-jsgen). Mirrors crates/dg-cgen/runtime/dg_rt.h.
// Representation: i64/u64 = BigInt, other ints/char/floats = Number, str = JS string (byte indices
// are computed on demand), struct = Array of fields, enum = [tag, ...payload], list = Array,
// dict = Map, Ref = {o, k} (value at o[k]), closure = JS function.

// ---------------------------------------------------------------- output / panic
const OUT = [];
let outLen = 0;
function flush() {
  if (OUT.length) {
    const s = OUT.join("");
    OUT.length = 0;
    outLen = 0;
    process.stdout.write(s);
  }
}
function wout(s) {
  OUT.push(s);
  outLen += s.length;
  if (outLen > 65536) flush();
}
// Source locations ("file:line:col") are static strings passed (last argument `L`) only to the code that can panic.
// `curLoc` is set just before the few extern runtime calls whose deep panics take no `L` (random, stdin).
let curLoc = "";
const PANIC = { panic: true };
// Set by a panic / `os.exit`: async tasks still suspended (siblings in the group of the panicking child)
// check it after every `await` (`Cancelled`) and return, so they run no further code.
let ABORT = false;
// Backtrace (same text as the C runtime's `dg_bt_fmt`): every function pushes its name and the call site its caller
// stored in `btSite` (consumed, so a function entered from the runtime has none) and pops at each return.
const BTF = [], BTS = [];
let BT_N = 0, btSite = "";
function bt_in(name) {
  BTF[BT_N & 63] = name;
  BTS[BT_N++ & 63] = btSite;
  btSite = "";
}
const bt_loc = (loc) => (loc ? " (" + loc.replace(/:[0-9]+$/, "") + ")" : "");
// a run of identical frames (recursion) is one line plus a repeat count; only the last 64 frames are kept
function bt_text(L) {
  const d = BT_N, lo = d > 64 ? d - 64 : 0, fn = (i) => BTF[i & 63], site = (i) => BTS[i & 63];
  let s = "", j = d - 1, used = 0, lines = 0;
  while (j >= lo && lines < 20) {
    const loc = j === d - 1 ? L : site(j + 1);
    let k = j;
    if (j !== d - 1) while (k - 1 >= lo && fn(k - 1) === fn(j) && site(k) === loc) k--;
    s += (j === d - 1 ? "  trong " : "  gọi từ ") + fn(j) + bt_loc(loc) + "\n";
    lines++;
    if (j > k) {
      s += "  … lặp lại thêm " + (j - k) + " lần\n";
      lines++;
    }
    used += j - k + 1;
    j = k - 1;
  }
  return d > used ? s + "  … " + (d - used) + " khung nữa\n" : s;
}
function panic(msg, L = curLoc) {
  flush();
  process.stderr.write("panic: " + msg + "\n" + (L ? "  tại " + L + "\n" : "") + bt_text(L));
  process.exitCode = 101;
  ABORT = true;
  throw PANIC;
}
const ovf = (L) => panic("tràn số nguyên", L);
const div0 = (L) => panic("chia cho 0", L);
const castFail = (L) => panic("chuyển kiểu không vừa", L);
function pidx(i, n, L) {
  panic("chỉ số ngoài phạm vi: " + i + " (độ dài " + n + ")", L);
}
function pbound(i, L) {
  panic("chỉ số không nằm ở ranh giới ký tự: " + i, L);
}
function mkcell(v) {
  const c = { o: null, k: "v", v };
  c.o = c;
  return c;
}
function idx(i, n, L) {
  if (typeof i === "bigint") {
    if (i < 0n || i >= BigInt(n)) pidx(i, n, L);
    return Number(i);
  }
  if (i < 0 || i >= n) pidx(i, n, L);
  return i;
}

// ---------------------------------------------------------------- integers
function mkNum(bits, signed) {
  const lo = signed ? -(2 ** (bits - 1)) : 0;
  const hi = signed ? 2 ** (bits - 1) - 1 : 2 ** bits - 1;
  const wrap =
    bits === 32
      ? signed ? (x) => x | 0 : (x) => x >>> 0
      : bits === 16
        ? signed ? (x) => (x << 16) >> 16 : (x) => x & 65535
        : signed ? (x) => (x << 24) >> 24 : (x) => x & 255;
  const chk = (r, L) => {
    if (r < lo || r > hi) ovf(L);
    return r;
  };
  const neg = (a, L) => chk(0 - a, L);
  return {
    add: (a, b, L) => chk(a + b, L),
    sub: (a, b, L) => chk(a - b, L),
    mul: (a, b, L) => chk(a * b, L) + 0,
    wadd: (a, b) => wrap(a + b),
    wsub: (a, b) => wrap(a - b),
    wmul: bits === 32
      ? signed ? (a, b) => Math.imul(a, b) : (a, b) => Math.imul(a, b) >>> 0
      : (a, b) => wrap(a * b),
    div: (a, b, L) => {
      if (b === 0) div0(L);
      if (signed && a === lo && b === -1) ovf(L);
      return Math.trunc(a / b) + 0;
    },
    mod: (a, b, L) => {
      if (b === 0) div0(L);
      if (signed && a === lo && b === -1) ovf(L);
      return (a % b) + 0;
    },
    neg,
    abs: (a, L) => (signed && a < 0 ? neg(a, L) : a),
    shl: (a, b, L) => {
      if (b < 0 || b >= bits) ovf(L);
      return wrap(a << b);
    },
    shr: (a, b, L) => {
      if (b < 0 || b >= bits) ovf(L);
      return signed ? a >> b : a >>> b;
    },
    and: (a, b) => wrap(a & b),
    or: (a, b) => wrap(a | b),
    xor: (a, b) => wrap(a ^ b),
  };
}
function mkBig(signed) {
  const lo = signed ? -(1n << 63n) : 0n;
  const hi = signed ? (1n << 63n) - 1n : (1n << 64n) - 1n;
  const wrap = signed ? (x) => BigInt.asIntN(64, x) : (x) => BigInt.asUintN(64, x);
  const chk = (r, L) => {
    if (r < lo || r > hi) ovf(L);
    return r;
  };
  const neg = (a, L) => chk(-a, L);
  return {
    add: (a, b, L) => chk(a + b, L),
    sub: (a, b, L) => chk(a - b, L),
    mul: (a, b, L) => chk(a * b, L),
    wadd: (a, b) => wrap(a + b),
    wsub: (a, b) => wrap(a - b),
    wmul: (a, b) => wrap(a * b),
    div: (a, b, L) => {
      if (b === 0n) div0(L);
      if (signed && a === lo && b === -1n) ovf(L);
      return a / b;
    },
    mod: (a, b, L) => {
      if (b === 0n) div0(L);
      if (signed && a === lo && b === -1n) ovf(L);
      return a % b;
    },
    neg,
    abs: (a, L) => (signed && a < 0n ? neg(a, L) : a),
    shl: (a, b, L) => {
      if (b < 0n || b >= 64n) ovf(L);
      return wrap(a << b);
    },
    shr: (a, b, L) => {
      if (b < 0n || b >= 64n) ovf(L);
      return a >> b;
    },
    and: (a, b) => a & b,
    or: (a, b) => a | b,
    xor: (a, b) => a ^ b,
  };
}
const i8 = mkNum(8, true), i16 = mkNum(16, true), i32 = mkNum(32, true), i64 = mkBig(true);
const u8 = mkNum(8, false), u16 = mkNum(16, false), u32 = mkNum(32, false), u64 = mkBig(false);

// checked casts: `lo`/`hi` are Numbers (cast_n) or BigInts (cast_b)
function cast_n(v, lo, hi, L) {
  if (v < lo || v > hi) castFail(L);
  return v;
}
function cast_b(v, lo, hi, L) {
  if (v < lo || v > hi) castFail(L);
  return v;
}
function f2i_s(v, lo, hi, big, L) {
  if (!(v < hi && (v >= lo || v > lo - 1.0))) castFail(L);
  const t = Math.trunc(v);
  return big ? BigInt(t) : t + 0;
}
function f2i_u(v, hi, big, L) {
  if (!(v > -1.0 && v < hi)) castFail(L);
  const t = Math.trunc(v);
  return big ? BigInt(t) : t + 0;
}
// i64/u64 -> f32 with one rounding (round-to-nearest-even straight from the integer, as C does; Math.fround(Number(v))
// would round twice). Above 53 bits fold the dropped bits into a sticky bit: 53 >= 24 + 2, so the second rounding is exact.
function i2f32(v) {
  const neg = v < 0n;
  let m = neg ? -v : v;
  const len = m.toString(2).length;
  let r;
  if (len > 53) {
    const s = BigInt(len - 53);
    m = (m >> s) | ((m & ((1n << s) - 1n)) !== 0n ? 1n : 0n);
    r = Math.fround(Number(m) * 2 ** Number(s));
  } else {
    r = Math.fround(Number(m));
  }
  return neg ? -r : r;
}
function to_char(v, L) {
  if (v < 0 || v > 0x10ffff || (v >= 0xd800 && v <= 0xdfff)) castFail(L);
  return Number(v);
}

// ---------------------------------------------------------------- str (UTF-8 byte indices over JS strings)
let scS = "", scA = true;
function ascii(s) {
  if (s === scS) return scA;
  scS = s;
  return (scA = !/[^\x00-\x7f]/.test(s));
}
function blen(s) {
  if (ascii(s)) return s.length;
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c < 0xdc00) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}
// UTF-16 offset of byte offset b (0 <= b <= blen), or -1 if b is not a char boundary.
function b2u(s, b) {
  if (ascii(s)) return b;
  let n = 0, i = 0;
  while (i < s.length && n < b) {
    const c = s.charCodeAt(i);
    if (c < 0x80) { n += 1; i++; }
    else if (c < 0x800) { n += 2; i++; }
    else if (c >= 0xd800 && c < 0xdc00) { n += 4; i += 2; }
    else { n += 3; i++; }
  }
  return n === b ? i : -1;
}
function s_at(s, i, L) {
  const n = blen(s);
  if (i < 0n || i >= BigInt(n)) pidx(i, n, L);
  const u = b2u(s, Number(i));
  if (u < 0) pbound(i, L);
  return s.codePointAt(u);
}
function s_slice(s, a, b, L) {
  const n = BigInt(blen(s));
  if (a < 0n || a > n) pidx(a, n, L);
  if (b < a || b > n) pidx(b, n, L);
  const ua = b2u(s, Number(a));
  if (ua < 0) pbound(a, L);
  const ub = b2u(s, Number(b));
  if (ub < 0) pbound(b, L);
  return s.substring(ua, ub);
}
// UTF-16 code unit order differs from code point order only for surrogates vs U+E000..U+FFFF.
const cpOrd = (c) => (c >= 0xd800 ? (c >= 0xe000 ? c - 0x800 : c + 0x2000) : c);
function s_cmp(a, b) {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const x = a.charCodeAt(i), y = b.charCodeAt(i);
    if (x !== y) return cpOrd(x) < cpOrd(y) ? -1 : 1;
  }
  return a.length < b.length ? -1 : a.length > b.length ? 1 : 0;
}
function is_space(c) {
  return (c >= 0x09 && c <= 0x0d) || c === 0x20 || c === 0x85 || c === 0xa0 || c === 0x1680 ||
    (c >= 0x2000 && c <= 0x200a) || c === 0x2028 || c === 0x2029 || c === 0x202f ||
    c === 0x205f || c === 0x3000;
}
const is_digit = (c) => c >= 48 && c <= 57;
const ALPHA = [
  [0xaa, 0xaa], [0xb5, 0xb5], [0xba, 0xba], [0xc0, 0xd6], [0xd8, 0xf6], [0xf8, 0x2c1],
  [0x2c6, 0x2d1], [0x370, 0x374], [0x376, 0x377], [0x37a, 0x37d], [0x386, 0x386],
  [0x388, 0x3ff], [0x400, 0x481], [0x48a, 0x52f], [0x531, 0x556], [0x561, 0x587],
  [0x5d0, 0x5ea], [0x620, 0x64a], [0x671, 0x6d3], [0x904, 0x939], [0xe01, 0xe30],
  [0x10a0, 0x10ff], [0x1100, 0x11ff], [0x1e00, 0x1fbc], [0x2c00, 0x2ce4],
  [0x3041, 0x3096], [0x30a1, 0x30fa], [0x3400, 0x4dbf], [0x4e00, 0x9fff],
  [0xac00, 0xd7a3], [0xf900, 0xfaff], [0xff21, 0xff3a], [0xff41, 0xff5a],
];
function is_alpha(c) {
  if (c < 0x80) return (c | 0x20) >= 97 && (c | 0x20) <= 122;
  for (const r of ALPHA) if (c >= r[0] && c <= r[1]) return true;
  return false;
}
function s_trim(s) {
  let a = 0, b = s.length;
  while (a < b) {
    const c = s.codePointAt(a);
    if (!is_space(c)) break;
    a += c > 0xffff ? 2 : 1;
  }
  while (b > a) {
    let st = b - 1;
    if (st > a && (s.charCodeAt(st) & 0xfc00) === 0xdc00) st--;
    if (!is_space(s.codePointAt(st))) break;
    b = st;
  }
  return s.substring(a, b);
}
function s_parse_int(s) {
  if (!/^[+-]?[0-9]+$/.test(s)) return [1];
  const v = BigInt(s[0] === "+" ? s.slice(1) : s);
  return v < -(1n << 63n) || v > (1n << 63n) - 1n ? [1] : [0, v];
}
function s_lines(s) {
  const r = [];
  let start = 0;
  while (start < s.length) {
    let e = s.indexOf("\n", start);
    if (e < 0) e = s.length;
    r.push(s.substring(start, e > start && s.charCodeAt(e - 1) === 13 ? e - 1 : e));
    start = e + 1;
  }
  return r;
}
const s_split = (s, sep) => (sep.length === 0 ? [s] : s.split(sep));
const s_chars = (s) => Array.from(s, (c) => c.codePointAt(0));
function array_to_str(a) {
  let len = 0;
  while (len < a.length && a[len] !== 0) len++;
  let r = "";
  for (let i = 0; i < len;) {
    const b = a[i];
    const k = b < 0x80 ? 1 : (b & 0xe0) === 0xc0 ? 2 : (b & 0xf0) === 0xe0 ? 3 : (b & 0xf8) === 0xf0 ? 4 : 0;
    let c = -1;
    if (k && i + k <= len) {
      c = k === 1 ? b : b & (0x7f >> k);
      const min = [0, 0, 0x80, 0x800, 0x10000][k];
      for (let j = 1; j < k; j++) {
        if ((a[i + j] & 0xc0) !== 0x80) { c = -1; break; }
        c = (c << 6) | (a[i + j] & 0x3f);
      }
      if (c >= 0 && (c < min || c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff))) c = -1;
    }
    if (c >= 0) { r += String.fromCodePoint(c); i += k; }
    else { r += "�"; i++; }
  }
  return r;
}

// ---------------------------------------------------------------- lists / dicts
function l_pop(l) {
  return l.length > 0 ? [0, l.pop()] : [1];
}
function l_rem(l, i, L) {
  return l.splice(idx(i, l.length, L), 1)[0];
}
function l_ins(l, i, x, L) {
  if (i < 0n || i > BigInt(l.length)) pidx(i, l.length, L);
  l.splice(Number(i), 0, x);
}
function l_range(n, a, b, L) {
  if (a < 0n || a > BigInt(n)) pidx(a, n, L);
  if (b < a || b > BigInt(n)) pidx(b, n, L);
}
function d_at(m, k, fk, L) {
  if (!m.has(k)) panic("khóa không tồn tại: " + fk(k), L);
  return m.get(k);
}
function d_ref(m, k, fk, L) {
  if (!m.has(k)) panic("khóa không tồn tại: " + fk(k), L);
  return { o: { get v() { return m.get(k); }, set v(x) { m.set(k, x); } }, k: "v" };
}
function rc_new(x) {
  return { v: x, b: false };
}
function rc_busy(c, a, L) {
  if (c.b) panic((a ? "Arc" : "Rc") + " đang được cập nhật", L);
}
function rc_get(c, cl, a, L) {
  rc_busy(c, a, L);
  return cl(c.v);
}
function rc_replace(c, x, a, L) {
  rc_busy(c, a, L);
  const old = c.v;
  c.v = x;
  return old;
}
function rc_set(c, x, a, L) {
  rc_busy(c, a, L);
  c.v = x;
}
function rc_begin(c, a, L) {
  rc_busy(c, a, L);
  c.b = true;
  return { o: c, k: "v" };
}
function rc_end(c) {
  c.b = false;
}
function d_get(m, k, cl) {
  return m.has(k) ? [0, cl(m.get(k))] : [1];
}
function d_remove(m, k) {
  if (!m.has(k)) return [1];
  const v = m.get(k);
  m.delete(k);
  return [0, v];
}

// ---------------------------------------------------------------- formatting
function esc(c, q) {
  if (c === q || c === 92) return "\\" + String.fromCodePoint(c);
  if (c === 10) return "\\n";
  if (c === 9) return "\\t";
  if (c === 13) return "\\r";
  if (c === 0) return "\\0";
  return String.fromCodePoint(c);
}
const fmt_char = (c) => "'" + esc(c, 39) + "'";
function fmt_str(s) {
  let r = '"';
  for (const ch of s) r += esc(ch.codePointAt(0), 34);
  return r + '"';
}
// C `%.{p}g` for the first precision p in [p0, p1] that round-trips, then normalized like dg_rt.h.
function fmt_float(v, p0, p1, rt) {
  if (v !== v) return "nan";
  if (v === Infinity) return "inf";
  if (v === -Infinity) return "-inf";
  if (v === 0) return Object.is(v, -0) ? "-0.0" : "0.0";
  let p = p0, s;
  for (;; p++) {
    s = v.toExponential(p - 1);
    if (p >= p1 || rt(parseFloat(s)) === v) break;
  }
  const m = /^(-?)(\d)(?:\.(\d+))?e([+-]\d+)$/.exec(s);
  const sign = m[1];
  const digits = (m[2] + (m[3] || "")).replace(/0+$/, "") || "0";
  const exp = parseInt(m[4], 10);
  if (exp < -4 || exp >= p) {
    const mant = digits[0] + (digits.length > 1 ? "." + digits.slice(1) : "");
    return sign + mant + "e" + (exp < 0 ? "-" : "+") + String(Math.abs(exp)).padStart(2, "0");
  }
  if (exp >= 0) {
    const ip = digits.padEnd(exp + 1, "0").slice(0, exp + 1);
    const fp = digits.slice(exp + 1);
    return sign + ip + (fp ? "." + fp : ".0");
  }
  return sign + "0." + "0".repeat(-exp - 1) + digits;
}
const ff64 = (v) => fmt_float(v, 15, 17, (x) => x);
const ff32 = (v) => fmt_float(v, 6, 9, Math.fround);
// C `%.{prec}f` (exact, ties to even), precision capped at 400.
const DV = new DataView(new ArrayBuffer(8));
function fmt_fixed(v, prec) {
  if (prec > 400) prec = 400;
  if (v !== v) return "nan";
  if (v === Infinity) return "inf";
  if (v === -Infinity) return "-inf";
  const neg = v < 0 || Object.is(v, -0);
  if (neg) v = -v;
  DV.setFloat64(0, v);
  const hi = DV.getUint32(0), lo = DV.getUint32(4);
  const e = (hi >>> 20) & 0x7ff;
  let m = (BigInt(hi & 0xfffff) << 32n) | BigInt(lo);
  let ex;
  if (e === 0) ex = -1074;
  else { m |= 1n << 52n; ex = e - 1075; }
  const P = 10n ** BigInt(prec);
  let N;
  if (ex >= 0) N = (m << BigInt(ex)) * P;
  else {
    const sh = BigInt(-ex), num = m * P;
    const q = num >> sh, r = num & ((1n << sh) - 1n), half = 1n << (sh - 1n);
    N = r > half || (r === half && (q & 1n) === 1n) ? q + 1n : q;
  }
  let s = N.toString();
  if (prec > 0) {
    s = s.padStart(prec + 1, "0");
    s = s.slice(0, -prec) + "." + s.slice(-prec);
  }
  return (neg ? "-" : "") + s;
}
// align: 0 left, 1 right, 2 center (extra fill to the right)
function pad(t, fill, align, zero, width) {
  let chars = 0;
  for (const _ of t) chars++;
  const p = width > chars ? width - chars : 0;
  if (zero) {
    const sg = t[0] === "-" || t[0] === "+" ? 1 : 0;
    return t.slice(0, sg) + "0".repeat(p) + t.slice(sg);
  }
  const left = align === 0 ? 0 : align === 1 ? p : Math.floor(p / 2);
  const f = String.fromCodePoint(fill);
  return f.repeat(left) + t + f.repeat(p - left);
}
const fmt_list = (l, f) => "[" + l.map((x) => f(x)).join(", ") + "]";
const fmt_dict = (m, fk, fv) => {
  const r = [];
  for (const [k, v] of m) r.push(fk(k) + ": " + fv(v));
  return "{" + r.join(", ") + "}";
};
function l_extend(xs, other, cl) {
  const n = other.length;
  for (let i = 0; i < n; i++) xs.push(cl(other[i]));
}
function l_slice(l, a, b, L) {
  l_range(l.length, a, b, L);
  return l.slice(Number(a), Number(b));
}

// ---------------------------------------------------------------- std externs (Node fs / crypto)
// Same semantics as the C runtime symbols of the same name (dg_rt.h); `inout` params are `{o, k}`.
const U64 = (1n << 64n) - 1n;
// Uniform u64 in [0, span] by rejection sampling over `next` (DG_UNIFORM).
function uniform(next, span) {
  if (span === U64) return next();
  const m = span + 1n, lim = U64 - ((U64 % m) + 1n) % m;
  let r;
  do r = next(); while (r > lim);
  return r % m;
}
const osU64 = () => BigInt.asUintN(64, require("crypto").randomBytes(8).readBigUInt64LE());
function x_dg_random_secure_int(lo, hi) {
  if (lo > hi) panic("secure_int: lo > hi");
  return BigInt.asIntN(64, lo + uniform(osU64, BigInt.asUintN(64, hi - lo)));
}
function splitmix(st) {
  st.o[st.k] = BigInt.asIntN(64, st.o[st.k] + 0x9e3779b97f4a7c15n);
  let z = BigInt.asUintN(64, st.o[st.k]);
  z = BigInt.asUintN(64, (z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n);
  z = BigInt.asUintN(64, (z ^ (z >> 27n)) * 0x94d049bb133111ebn);
  return z ^ (z >> 31n);
}
function x_dg_rng_int(st, lo, hi) {
  if (lo > hi) panic("next_int: lo > hi");
  return BigInt.asIntN(64, lo + uniform(() => splitmix(st), BigInt.asUintN(64, hi - lo)));
}
function x_dg_rng_float(st) {
  return Number(splitmix(st) >> 11n) * (1 / 9007199254740992);
}
function x_dg_crypto_constant_time_eq(a, b) {
  const x = Buffer.from(a, "utf8"), y = Buffer.from(b, "utf8");
  const n = Math.max(x.length, y.length);
  let diff = x.length ^ y.length;
  for (let i = 0; i < n; i++) diff |= (i < x.length ? x[i] : 0) ^ (i < y.length ? y[i] : 0);
  return diff === 0;
}
// ---- str/list/math builtins (std/prelude.dg `__str_*`, std/math.dg; mirror dg_rt.h) ----
function x_dg_sx_find(s, needle, from) {
  const a = Buffer.from(s, "utf8"), b = Buffer.from(needle, "utf8");
  let f = Number(from < 0n ? 0n : from);
  if (f + b.length > a.length) return -1n;
  return BigInt(a.indexOf(b, f));
}
function uc_case(c, up) {
  const r = (lo, hi) => c >= lo && c <= hi;
  const pair = () => r(0x100, 0x137) && c !== 0x130 && c !== 0x131 || r(0x14A, 0x177) || r(0x460, 0x481) || r(0x48A, 0x4BF);
  const odd = () => r(0x139, 0x148) || r(0x179, 0x17E);
  if (up) {
    if (r(0x61, 0x7A) || r(0xE0, 0xFE) && c !== 0xF7 || r(0x3B1, 0x3C9) && c !== 0x3C2 || r(0x430, 0x44F)) return c - 32;
    if (c === 0xFF) return 0x178;
    if (c === 0x3C2) return 0x3A3;
    if (r(0x450, 0x45F)) return c - 80;
    if (pair()) return c & ~1;
    if (odd()) return c & 1 ? c : c - 1;
  } else {
    if (r(0x41, 0x5A) || r(0xC0, 0xDE) && c !== 0xD7 || r(0x391, 0x3A9) && c !== 0x3A2 || r(0x410, 0x42F)) return c + 32;
    if (c === 0x178) return 0xFF;
    if (r(0x400, 0x40F)) return c + 80;
    if (pair()) return c | 1;
    if (odd()) return c & 1 ? c + 1 : c;
  }
  return c;
}
function x_dg_str_case(s, up, out) {
  let r = "";
  for (const ch of s) r += String.fromCodePoint(uc_case(ch.codePointAt(0), up));
  out.o[out.k] = r;
}
function x_dg_str_parse_float(s, out) {
  if (!/^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(s)) return false;
  out.o[out.k] = Number(s);
  return true;
}
const x_dg_math_sin = Math.sin, x_dg_math_cos = Math.cos, x_dg_math_tan = Math.tan;
const x_dg_math_atan2 = Math.atan2, x_dg_math_exp = Math.exp, x_dg_math_ln = Math.log;
const x_dg_math_log10 = Math.log10, x_dg_math_pow = Math.pow, x_dg_math_floor = Math.floor;
const x_dg_math_ceil = Math.ceil;
function x_dg_math_round(x) { return x < 0 ? -Math.round(-x) : Math.round(x); }
// ---- end str/list/math builtins ----
// strerror() text of the C runtime on Linux/glibc, for the Node error codes that `fopen(path, "rb")` can produce.
const STRERROR = {
  EACCES: "Permission denied", EPERM: "Operation not permitted", ENOTDIR: "Not a directory",
  ELOOP: "Too many levels of symbolic links", ENAMETOOLONG: "File name too long",
  EMFILE: "Too many open files", ENFILE: "Too many open files in system", ENOMEM: "Cannot allocate memory",
  EINVAL: "Invalid argument", ERR_INVALID_ARG_VALUE: "Invalid argument", EIO: "Input/output error",
  ENXIO: "No such device or address", ENODEV: "No such device", EBUSY: "Device or resource busy",
  EROFS: "Read-only file system", ETXTBSY: "Text file busy", EOVERFLOW: "Value too large for defined data type",
};
function x_dg_fs_read_file(path, out, err) {
  const fail = (code, msg) => { err.o[err.k] = msg; return code; };
  let data;
  try {
    data = require("fs").readFileSync(path);
  } catch (e) {
    if (e.code === "ENOENT") return fail(1n, path);
    // fopen succeeds on a directory on Linux and the later fread fails: the C runtime says "lỗi đọc file"
    if (e.code === "EISDIR") return fail(2n, path + ": lỗi đọc file");
    return fail(2n, path + ": " + (STRERROR[e.code] || "Input/output error"));
  }
  try {
    out.o[out.k] = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(data);
  } catch (e) {
    return fail(2n, path + ": không phải UTF-8 hợp lệ");
  }
  return 0n;
}
function x_dg_random_fill(buf, n) {
  buf.o[buf.k] = n > 0n ? Array.from(require("crypto").randomBytes(Number(n))) : [];
}
// Runaway recursion: Node throws RangeError; report it like the native runtime (a panic: message, exit 101).
function stack_crash(e) {
  if (!(e instanceof RangeError && /call stack/i.test(e.message))) return false;
  flush();
  process.stderr.write("panic: tràn ngăn xếp (đệ quy quá sâu)\n");
  process.exitCode = 101;
  return true;
}

// ---------------------------------------------------------------- std.io/os/fs/path/time externs
// Same semantics as the C runtime symbols (dg_rt.h section "std.io/os/fs/path/time").
const FS_VI = {
  EACCES: "không có quyền truy cập", EPERM: "không có quyền truy cập", EEXIST: "đã tồn tại",
  ENOTDIR: "không phải thư mục", EISDIR: "là một thư mục", ENOTEMPTY: "thư mục không rỗng",
  EINVAL: "đường dẫn không hợp lệ", ERR_INVALID_ARG_VALUE: "đường dẫn không hợp lệ", ENOSPC: "hết chỗ trống trên đĩa",
  EROFS: "hệ thống file chỉ đọc", EBUSY: "đang được sử dụng", EXDEV: "không thể di chuyển sang ổ đĩa khác",
};
function fs_fail(err, path, e) {
  if (e.code === "ENOENT") { err.o[err.k] = path; return 1n; }
  err.o[err.k] = path + ": " + (FS_VI[e.code] || STRERROR[e.code] || "Input/output error");
  return 2n;
}
const fsm = () => require("fs");
function x_dg_fs_write_text(path, text, append, err) {
  try {
    fsm().writeFileSync(path, text, { flag: append ? "a" : "w" });
  } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_fs_write_bytes(path, data, append, err) {
  try {
    fsm().writeFileSync(path, Uint8Array.from(data.o[data.k]), { flag: append ? "a" : "w" });
  } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_fs_is_link(path) {
  try { return fsm().lstatSync(path).isSymbolicLink() ? 1n : 0n; } catch (e) { return 0n; }
}
function x_dg_fs_remove_all(path, err) {
  try { fsm().rmSync(path.replace(/(?<=[^\/\\])[\/\\]+$/, ""), { recursive: true }); } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_fs_exists(path) {
  try { fsm().statSync(path); return 1n; } catch (e) { return 0n; }
}
function x_dg_fs_is_dir(path) {
  try { return fsm().statSync(path).isDirectory() ? 1n : 0n; } catch (e) { return 0n; }
}
function x_dg_fs_stat(path, size, modified, err) {
  try {
    const st = fsm().statSync(path);
    if (st.isDirectory()) return fs_fail(err, path, { code: "EISDIR" });
    size.o[size.k] = BigInt(st.size);
    modified.o[modified.k] = BigInt(Math.floor(st.mtimeMs / 1000)) * 1000n;
    return 0n;
  } catch (e) { return fs_fail(err, path, e); }
}
function x_dg_fs_read_bytes(path, out, err) {
  try { out.o[out.k] = Array.from(fsm().readFileSync(path)); } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_bin_text(buf, out) {
  try {
    out.o[out.k] = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(Uint8Array.from(buf.o[buf.k]));
    return 1n;
  } catch (e) { return 0n; }
}
function x_dg_bin_set(buf, s) {
  buf.o[buf.k] = Array.from(Buffer.from(s, "utf8"));
}
function x_dg_fs_list_dir(path, out, err) {
  let names;
  try { names = fsm().readdirSync(path); } catch (e) { return fs_fail(err, path, e); }
  names.sort((a, b) => Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")));
  out.o[out.k] = names;
  return 0n;
}
function x_dg_fs_create_dir_all(path, err) {
  try {
    fsm().mkdirSync(path, { recursive: true });
  } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_fs_remove(path, err) {
  try {
    const fs = fsm();
    if (fs.lstatSync(path).isDirectory()) fs.rmdirSync(path); else fs.unlinkSync(path);
  } catch (e) { return fs_fail(err, path, e); }
  return 0n;
}
function x_dg_fs_rename(from, to, err) {
  try { fsm().renameSync(from, to); } catch (e) { return fs_fail(err, from, e); }
  return 0n;
}
let STDIN = null, STDIN_POS = 0;
function stdin_buf() {
  if (STDIN === null) {
    try { STDIN = fsm().readFileSync(0); } catch (e) { STDIN = Buffer.alloc(0); }
  }
  return STDIN;
}
function stdin_text(b) {
  try { return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(b); }
  catch (e) { return panic("stdin không phải UTF-8 hợp lệ"); }
}
function x_dg_io_read_line(out) {
  const b = stdin_buf();
  if (STDIN_POS >= b.length) return 0n;
  let nl = b.indexOf(10, STDIN_POS);
  let end = nl < 0 ? b.length : nl;
  const next = nl < 0 ? b.length : nl + 1;
  if (nl >= 0 && end > STDIN_POS && b[end - 1] === 13) end--;
  out.o[out.k] = stdin_text(b.subarray(STDIN_POS, end));
  STDIN_POS = next;
  return 1n;
}
function x_dg_io_read_all(out) {
  const b = stdin_buf();
  out.o[out.k] = stdin_text(b.subarray(STDIN_POS));
  STDIN_POS = b.length;
}
function x_dg_io_write(s) { wout(s); }
function x_dg_io_flush() { flush(); }
function x_dg_io_eprint(s) {
  flush();
  process.stderr.write(s + "\n");
}
function x_dg_os_args(out) { out.o[out.k] = process.argv.slice(2); }
function x_dg_os_env(name, out) {
  if (name === "" || name.includes("=") || name.includes("\0")) return 0n;
  const v = process.env[name];
  if (v === undefined) return 0n;
  out.o[out.k] = v;
  return 1n;
}
// Like a panic without the message: the generated main catches PANIC, flushes and leaves with process.exitCode.
function x_dg_os_exit(code) {
  flush();
  process.exitCode = Number(BigInt.asIntN(32, code));
  ABORT = true;
  throw PANIC;
}
function x_dg_os_name(out) {
  out.o[out.k] = { win32: "windows", linux: "linux", darwin: "macos" }[process.platform] || "unknown";
}
function x_dg_os_arch(out) {
  out.o[out.k] = { x64: "x86_64", arm64: "aarch64", riscv64: "riscv64" }[process.arch] || "unknown";
}
const STOP = { wait: null, end: () => {} };
function x_dg_os_stop_wait() {
  if (STOP.wait) return STOP.wait;
  STOP.wait = new Promise((res) => {
    const keep = setInterval(() => {}, 0x7fffffff);
    const signals = process.platform === "win32" ? ["SIGINT", "SIGBREAK", "SIGHUP"] : ["SIGINT", "SIGTERM"];
    const hit = () => { STOP.end(); res(0n); };
    STOP.end = () => {
      clearInterval(keep);
      for (const s of signals) process.removeListener(s, hit);
    };
    for (const s of signals) process.on(s, hit);
  });
  return STOP.wait;
}
function x_dg_os_exe_path(out) { out.o[out.k] = process.argv[1] ? require("path").resolve(process.argv[1]) : ""; }
// std.process: no shell (`shell: false`), stdin empty, output captured; see dg_proc_run in dg_rt.h.
function x_dg_proc_run(cmd, packed, timeout, cwd, env, input, code, out, err, msg) {
  const fail = (rc, why) => { msg.o[msg.k] = why === undefined ? cmd : cmd + ": " + why; return rc; };
  if (cmd === "" || cmd.includes("\0")) return fail(4n, "tên lệnh rỗng hoặc không hợp lệ");
  if (process.platform === "win32" && /\.(bat|cmd)$|[. ]$/i.test(cmd)) {
    return fail(4n, "không chạy .bat/.cmd (sẽ qua cmd.exe); gọi trực tiếp chương trình .exe");
  }
  if ((packed !== "" && !packed.endsWith("\0")) || (env !== "" && !env.endsWith("\0"))) return fail(4n, "tham số thiếu NUL kết thúc"); // S1: raw entry point
  let args = packed.split("\0").slice(0, -1);
  if (cwd !== "" && !require("fs").statSync(cwd, { throwIfNoEntry: false })?.isDirectory()) return fail(4n, "thư mục làm việc không tồn tại");
  if (cwd !== "" && /[\/\\]/.test(cmd)) cmd = require("path").resolve(cmd);
  const vars = { ...process.env };
  for (const e of env.split("\0").slice(0, -1)) {
    const at = e.indexOf("="), name = e.slice(0, at);
    if (process.platform === "win32") for (const k of Object.keys(vars)) if (k.toLowerCase() === name.toLowerCase()) delete vars[k];
    vars[name] = e.slice(at + 1);
  }
  flush();
  // a program running itself (os.exe_path() is the .js file): re-run it with this node
  const self = process.argv[1] && require("path").resolve(process.argv[1]);
  if (self && cmd === self) { args = [self, ...args]; cmd = process.execPath; }
  else if (process.platform === "win32") {
    // libuv would search the current directory before PATH; resolve like dg_proc_find instead
    const fs = require("fs"), path = require("path");
    const ext = /\.(exe|com)$/i.test(cmd) ? "" : ".exe";
    const dirs = /[\/\\:]/.test(cmd) ? [""] : (process.env.PATH || "").split(";").filter((d) => d && d[0] !== '"');
    const hit = dirs.map((d) => (d ? path.join(d, cmd + ext) : cmd + ext)).find((f) => {
      try { return fs.statSync(f).isFile(); } catch { return false; }
    });
    if (!hit) return fail(1n);
    cmd = hit;
  }
  const r = require("child_process").spawnSync(cmd, args, {
    shell: false, stdio: [input === "" ? "ignore" : "pipe", "pipe", "pipe"], input: input === "" ? undefined : input, cwd: cwd || undefined, env: vars, maxBuffer: Infinity, windowsHide: true,
    killSignal: "SIGKILL", timeout: timeout < 0n ? undefined : Math.max(Number(timeout), 1),
  });
  if (r.error && !((r.error.code === "EPIPE" || r.error.code === "EOF") && r.status !== null)) {
    const c = r.error.code;
    if (c === "ETIMEDOUT") return 3n;
    if (c === "ENOENT" || c === "ENOTDIR") return fail(1n);
    if (c === "EACCES" || c === "EPERM") return fail(2n, "không có quyền thực thi");
    return fail(4n, String(r.error.message));
  }
  const sig = r.signal ? require("os").constants.signals[r.signal] : 0;
  code.o[code.k] = BigInt(r.status === null ? 128 + (sig || 0) : r.status);
  out.o[out.k] = r.stdout.toString("utf8");
  err.o[err.k] = r.stderr.toString("utf8");
  return 0n;
}
function x_dg_time_now_ms() { return process.hrtime.bigint() / 1000000n; }
function x_dg_time_unix_ms() { return BigInt(Date.now()); }
function x_dg_time_sleep_ms(n) {
  if (n <= 0n) return;
  flush();
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Number(n));
}

// ---------------------------------------------------------------- std.task (async/await, 5.5)
// A future is a JS Promise (`async function` results), a task group a plain object collecting the
// promises of its children. Panics are rejections carrying PANIC, so a child's panic reaches the
// awaiter of the group (see the `unhandledRejection` handler of the generated main for detached tasks).
function task_sleep(ms) {
  return new Promise((res) => setTimeout(res, ms <= 0n ? 0 : Number(ms)));
}
function group_add(g, p) {
  g.ps.push(p);
  return p;
}
async function task_group(body) {
  const g = { ps: [] };
  const r = body(g);
  await Promise.all(g.ps);
  return r;
}

// ---------------------------------------------------------------- std.net (TCP over Node, 5.5)
// Same contract as the C runtime (dg_net_* in dg_rt.h): every operation either completes now or
// returns 10 ("not ready") and the Dungeon loop awaits `x_dg_net_wait`, a Promise resolved on the next
// state change of the socket. Node sockets are event driven, so each one buffers its received bytes here.
// A listener is a raw `tcp_wrap` handle: it is the only way to bind synchronously (`net.listen` returns at once).
const NET = { next: 1, h: new Map(), names: new Map(), cfgs: [], TCP: null };
function net_code(e) {
  const c = e && e.code;
  if (c === "ECONNREFUSED") return 1n;
  if (c === "EADDRINUSE") return 2n;
  if (c === "ECONNRESET" || c === "EPIPE" || c === "ECONNABORTED" || c === "ENOTCONN") return 3n;
  if (c === "ETIMEDOUT") return 4n;
  return 5n;
}
function net_fail(e, msg) {
  const k = net_code(e);
  const c = e && e.code;
  if (k === 5n) msg.o[msg.k] = c === "ENOTFOUND" || c === "EAI_AGAIN" ? "không phân giải được địa chỉ" : String((e && e.message) || e);
  return k;
}
function net_poke(o) {
  const ws = o.ws;
  o.ws = [];
  for (const r of ws) r.res(0n);
}
function net_parse(addr, msg) {
  const i = addr.lastIndexOf(":");
  if (i < 0) { msg.o[msg.k] = "địa chỉ phải có dạng host:cổng"; return null; }
  let host = addr.slice(0, i);
  if (host.length >= 2 && host[0] === "[" && host[host.length - 1] === "]") host = host.slice(1, -1);
  const port = Number(addr.slice(i + 1));
  if (!/^[0-9]+$/.test(addr.slice(i + 1)) || port > 65535) { msg.o[msg.k] = "không phân giải được địa chỉ"; return null; }
  return { host, port };
}
function net_stream(sock, connecting) {
  const o = { kind: "s", sock, bufs: [], size: 0, eof: false, err: null, connecting, closed: false, ws: [] };
  sock.on("data", (b) => {
    o.bufs.push(b);
    o.size += b.length;
    if (o.size > 1 << 20) sock.pause(); // backpressure: resumed by x_dg_net_read
    net_poke(o);
  });
  sock.on("end", () => { o.eof = true; net_poke(o); });
  sock.on("close", () => { o.eof = true; o.closing = true; net_poke(o); });
  sock.on("error", (e) => { o.err = e; o.connecting = false; net_poke(o); });
  sock.on("connect", () => { o.connecting = false; net_poke(o); });
  return o;
}
function x_dg_net_listen(addr, fd, msg) {
  const a = net_parse(addr, msg);
  if (!a) return 5n;
  let host = a.host === "" ? "0.0.0.0" : a.host === "localhost" ? "127.0.0.1" : a.host;
  const v6 = require("net").isIP(host) === 6;
  if (!v6 && require("net").isIP(host) !== 4) { msg.o[msg.k] = "không phân giải được địa chỉ (JS chỉ nhận địa chỉ IP)"; return 5n; }
  if (!NET.TCP) NET.TCP = process.binding("tcp_wrap");
  const h = new NET.TCP.TCP(NET.TCP.constants.SERVER);
  let rc = v6 ? h.bind6(host, a.port, 0) : h.bind(host, a.port);
  if (rc === 0) rc = h.listen(511);
  if (rc !== 0) {
    h.close();
    const name = require("util").getSystemErrorName(rc);
    return net_fail({ code: name, message: name }, msg);
  }
  const o = { kind: "l", h, q: [], closed: false, ws: [] };
  h.onconnection = (err, ch) => {
    if (err || !ch) return;
    const s = net_stream(new (require("net").Socket)({ handle: ch, readable: true, writable: true, allowHalfOpen: true }), false);
    o.q.push(s);
    net_poke(o);
  };
  const id = NET.next++;
  NET.h.set(id, o);
  fd.o[fd.k] = BigInt(id);
  return 0n;
}
function x_dg_net_local_addr(fd, out) {
  const o = NET.h.get(Number(fd));
  if (!o) return;
  let r;
  if (o.kind !== "s") { r = {}; o.h.getsockname(r); }
  else r = { address: o.sock.localAddress, family: o.sock.localFamily, port: o.sock.localPort };
  out.o[out.k] = r.family === "IPv6" ? "[" + r.address + "]:" + r.port : r.address + ":" + r.port;
}
function x_dg_net_accept(fd, out, msg) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "l" || o.closed) return 3n;
  const s = o.q.shift();
  if (!s) return 10n;
  const id = NET.next++;
  NET.h.set(id, s);
  out.o[out.k] = BigInt(id);
  return 0n;
}
function x_dg_net_deadline(ms) {
  const now = x_dg_time_now_ms(), max = 9223372036854775807n;
  return ms <= 0n ? now : ms > max - now ? max : now + ms;
}
function x_dg_net_resolve(addr, id, msg) {
  const a = net_parse(addr, msg);
  if (!a) return 5n;
  const i = NET.next++;
  NET.names.set(i, a);
  id.o[id.k] = BigInt(i);
  return 0n;
}
function x_dg_net_resolve_wait(id, at) {
  return Promise.resolve(0n);
}
function x_dg_net_resolve_free(id) {
  NET.names.delete(Number(id));
}
function x_dg_net_connect(name, fd, msg) {
  const a = NET.names.get(Number(name));
  if (!a) return 12n;
  NET.names.delete(Number(name));
  const sock = require("net").createConnection({ host: a.host === "" ? "127.0.0.1" : a.host, port: a.port, allowHalfOpen: true, autoSelectFamily: true });
  sock.setNoDelay(true);
  const o = net_stream(sock, true);
  const id = NET.next++;
  NET.h.set(id, o);
  fd.o[fd.k] = BigInt(id);
  return 10n;
}
function x_dg_net_connect_done(fd, msg) {
  const o = NET.h.get(Number(fd));
  if (!o) return 3n;
  return o.err ? net_fail(o.err, msg) : 0n;
}
function x_dg_net_read(fd, max, out, msg) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "s") return 3n;
  if (o.size === 0) {
    if (o.err) return net_fail(o.err, msg);
    if (o.eof) { out.o[out.k] = ""; return 0n; }
    return 10n;
  }
  if (o.size < 4 && !o.eof && !o.err && max >= 4n) { // a lone incomplete character is held back until its tail arrives
    const b = Buffer.concat(o.bufs);
    const need = b[0] >= 0xf0 ? 4 : b[0] >= 0xe0 ? 3 : b[0] >= 0xc0 ? 2 : 1;
    if (need > b.length && b.subarray(1).every((c) => (c & 0xc0) === 0x80)) { o.hold = o.size; return 10n; }
  }
  o.hold = 0;
  const m = Number(max < 1n ? 1n : max > 65536n ? 65536n : max);
  const all = o.bufs.length === 1 ? o.bufs[0] : Buffer.concat(o.bufs);
  let n = Math.min(m, all.length), k = n;
  for (let j = 1; j <= 3 && j <= n; j++) { // whole characters only (see dg_net_read)
    const b = all[n - j];
    if ((b & 0xc0) === 0x80) continue;
    const need = b >= 0xf0 ? 4 : b >= 0xe0 ? 3 : b >= 0xc0 ? 2 : 1;
    if (need > j && n - j > 0) k = n - j;
    break;
  }
  out.o[out.k] = all.subarray(0, k).toString("utf8");
  o.bufs = k < all.length ? [all.subarray(k)] : [];
  o.size = all.length - k;
  if (o.size <= 1 << 20 && o.sock.isPaused()) o.sock.resume();
  return 0n;
}
function x_dg_net_read_bytes(fd, max, out, msg) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "s") return 3n;
  if (o.size === 0) {
    if (o.err) return net_fail(o.err, msg);
    if (o.eof) { out.o[out.k] = []; return 0n; }
    return 10n;
  }
  const all = o.bufs.length === 1 ? o.bufs[0] : Buffer.concat(o.bufs);
  const k = Math.min(Number(max < 1n ? 1n : max > 65536n ? 65536n : max), all.length);
  out.o[out.k] = Array.from(all.subarray(0, k));
  o.bufs = k < all.length ? [all.subarray(k)] : [];
  o.size = all.length - k;
  o.hold = 0;
  if (o.size <= 1 << 20 && o.sock.isPaused()) o.sock.resume();
  return 0n;
}
function x_dg_net_write_bytes(fd, data, off, n, msg) {
  return net_write(fd, Buffer.from(data.o[data.k]), off, n, msg);
}
function net_ip(host, any) {
  const h = host === "" ? any : host === "localhost" ? "127.0.0.1" : host;
  return { h, v: require("net").isIP(h) };
}
function net_sys(rc, msg) {
  const name = require("util").getSystemErrorName(rc);
  return net_fail({ code: name, message: name }, msg);
}
function x_dg_net_udp_bind(addr, fd, msg) {
  const a = net_parse(addr, msg);
  if (!a) return 5n;
  const ip = net_ip(a.host, "0.0.0.0");
  if (ip.v === 0) { msg.o[msg.k] = "không phân giải được địa chỉ (JS chỉ nhận địa chỉ IP)"; return 5n; }
  const W = process.binding("udp_wrap");
  const h = new W.UDP();
  const rc = ip.v === 6 ? h.bind6(ip.h, a.port, 0) : h.bind(ip.h, a.port, 0);
  if (rc !== 0) { h.close(); return net_sys(rc, msg); }
  const o = { kind: "u", h, W, v: ip.v, q: [], closed: false, ws: [] };
  h.onmessage = (n, _h, buf, from) => {
    if (n < 0 || !from || o.q.length >= 1024) return;
    o.q.push({ b: buf || Buffer.alloc(0), a: ip.v === 6 ? "[" + from.address + "]:" + from.port : from.address + ":" + from.port });
    net_poke(o);
  };
  h.recvStart();
  const id = NET.next++;
  NET.h.set(id, o);
  fd.o[fd.k] = BigInt(id);
  return 0n;
}
function x_dg_net_udp_recv(fd, max, out, sender, msg) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "u") return 3n;
  const d = o.q.shift();
  if (!d) return 10n;
  if (BigInt(d.b.length) > max) { msg.o[msg.k] = "gói UDP lớn hơn giới hạn `max`"; return 5n; }
  out.o[out.k] = Array.from(d.b);
  sender.o[sender.k] = d.a;
  return 0n;
}
function x_dg_net_udp_send(fd, id, data, msg) {
  const o = NET.h.get(Number(fd)), a = NET.names.get(Number(id));
  if (!o || o.kind !== "u") return 3n;
  const b = Buffer.from(data.o[data.k]);
  if (b.length > 65507) { msg.o[msg.k] = "gói UDP dài hơn 65507 byte"; return 5n; }
  const ip = a ? net_ip(a.host, "127.0.0.1") : { v: 0 };
  if (ip.v !== o.v) { msg.o[msg.k] = "không phân giải được địa chỉ"; return 5n; }
  const req = new o.W.SendWrap();
  const rc = o.v === 6 ? o.h.send6(req, [b], 1, a.port, ip.h, false) : o.h.send(req, [b], 1, a.port, ip.h, false);
  return rc < 0 ? net_sys(rc, msg) : 0n;
}
function x_dg_net_write(fd, data, off, n, msg) {
  return net_write(fd, Buffer.from(data, "utf8"), off, n, msg);
}
function net_write(fd, all, off, n, msg) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "s" || o.closed) return 3n;
  if (o.err) return net_fail(o.err, msg);
  if (off < 0n || off > BigInt(all.length)) { msg.o[msg.k] = "độ lệch ghi ngoài bộ đệm"; return 5n; } // S1: raw entry point
  const b = all.subarray(Number(off));
  o.sock.write(b); // shortcut: Node buffers without limit; the C runtime blocks the task instead
  n.o[n.k] = BigInt(b.length);
  return 0n;
}
function net_end(o) {
  if (o.closed) return;
  o.closed = true;
  if (o.kind !== "s") { o.h.close(); } else { o.sock.end(() => o.sock.destroy()); o.sock.resume(); }
  net_poke(o);
}
function x_dg_net_abort(fd) {
  const o = NET.h.get(Number(fd));
  if (o && !o.closed) o.sock.destroy();
}
function x_dg_net_finish(fd) {
  const o = NET.h.get(Number(fd));
  if (o && !o.closed) o.sock.end();
}
function x_dg_net_close(fd) {
  const o = NET.h.get(Number(fd));
  if (!o) return;
  NET.h.delete(Number(fd));
  net_end(o);
}
function x_dg_net_wait(fd, ev, at) {
  const o = NET.h.get(Number(fd));
  const ready = !o || o.closed ||
    (o.kind === "l" ? o.q.length > 0 : o.kind === "u" ? ev === 1n || o.q.length > 0 : ev === 1n ? !o.connecting : o.size > (o.hold || 0) || o.eof || o.err !== null);
  if (ready) return Promise.resolve(0n);
  if (at === 9223372036854775807n) return new Promise((res) => o.ws.push({ res }));
  return new Promise((res) => {
    const w = { res: (v) => { clearTimeout(w.timer); res(v); } };
    const tick = () => {
      const left = Number(at - x_dg_time_now_ms());
      if (left > 0) { w.timer = setTimeout(tick, Math.min(left, 0x7fffffff)); return; }
      o.ws = o.ws.filter((x) => x !== w);
      res(1n);
    };
    o.ws.push(w);
    w.timer = setTimeout(tick, Math.max(0, Math.min(Number(at - x_dg_time_now_ms()), 0x7fffffff)));
  });
}
// TLS client (std.net `tls_connect*`): Node's `tls` wraps the already connected TCP socket. Same 0 / 10 contract;
// handshake errors (untrusted CA, wrong host name, ...) surface as code 6 with Node's reason.
function tls_fail(e, msg) {
  const k = net_code(e);
  if (k !== 5n) return k;
  msg.o[msg.k] = String((e && e.message) || e);
  return 6n;
}
function net_tls(fd, msg, make, ready) {
  const o = NET.h.get(Number(fd));
  if (!o || o.kind !== "s" || o.closed) { msg.o[msg.k] = "luồng TLS đã đóng"; return 6n; }
  if (o.tls) { msg.o[msg.k] = "kết nối này đã dùng TLS"; return 6n; }
  const raw = o.sock;
  for (const e of ["data", "end", "close", "error", "connect"]) raw.removeAllListeners(e);
  raw.pause();
  if (o.size > 0) raw.unshift(Buffer.concat(o.bufs));
  let t;
  try {
    t = make(raw);
  } catch (e) {
    msg.o[msg.k] = String((e && e.message) || e);
    return 6n;
  }
  const n = net_stream(t, true);
  n.tls = true;
  t.removeAllListeners("connect"); // only `ready` ends the handshake
  t.on(ready, () => { n.connecting = false; net_poke(n); });
  NET.h.set(Number(fd), n);
  return 0n;
}
function x_dg_tls_start(fd, name, ca, use_ca, msg) {
  const opts = { servername: name, minVersion: "TLSv1.2", rejectUnauthorized: true };
  if (use_ca !== 0n) opts.ca = ca; // shortcut: an unparsable PEM is reported by Node's handshake error
  return net_tls(fd, msg, (socket) => require("tls").connect({ ...opts, socket }), "secureConnect");
}
function x_dg_tls_config(cert, key, id, msg) {
  try {
    const c = require("crypto");
    const x = new c.X509Certificate(cert);
    let k;
    try { k = c.createPrivateKey(key); } catch { msg.o[msg.k] = "không đọc được khóa riêng (PEM, không mật khẩu)"; return 6n; }
    if (!x.checkPrivateKey(k)) { msg.o[msg.k] = "khóa riêng không khớp chứng chỉ"; return 6n; }
    NET.cfgs.push(require("tls").createSecureContext({ cert, key, minVersion: "TLSv1.2" }));
    id.o[id.k] = BigInt(NET.cfgs.length - 1);
    return 0n;
  } catch (e) {
    msg.o[msg.k] = "không đọc được chứng chỉ máy chủ (PEM)";
    return 6n;
  }
}
function x_dg_tls_accept(fd, id, msg) {
  const secureContext = NET.cfgs[Number(id)];
  if (!secureContext) { msg.o[msg.k] = "cấu hình TLS không hợp lệ"; return 6n; }
  return net_tls(fd, msg, (raw) => new (require("tls").TLSSocket)(raw, { isServer: true, secureContext }), "secure");
}
function x_dg_tls_handshake(fd, msg) {
  const o = NET.h.get(Number(fd));
  if (!o) return 3n;
  if (o.err) return tls_fail(o.err, msg);
  if (o.connecting) return o.eof ? 3n : 10n;
  return 0n;
}
function x_dg_tls_read(fd, max, out, msg) {
  return x_dg_net_read(fd, max, out, msg);
}
function x_dg_tls_read_bytes(fd, max, out, msg) {
  return x_dg_net_read_bytes(fd, max, out, msg);
}
function x_dg_tls_write_bytes(fd, data, off, n, msg) {
  return x_dg_net_write_bytes(fd, data, off, n, msg);
}
function x_dg_tls_write(fd, data, off, n, msg) {
  return x_dg_net_write(fd, data, off, n, msg);
}
function x_dg_tls_flush(fd, msg) {
  return 0n; // Node buffers and flushes by itself (and before `end`)
}
function x_dg_tls_close(fd) {
  x_dg_net_close(fd);
}
// at the end of main: close whatever the program left open so Node can exit (written data is flushed first)
function net_shutdown() {
  STOP.end();
  for (const o of NET.h.values()) net_end(o);
  NET.h.clear();
}
